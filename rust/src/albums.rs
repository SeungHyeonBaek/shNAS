//! Albums: photos and videos of one space put together by hand. An album points at rows of the photo
//! library; it never moves or copies a file, and deleting one leaves its photos alone.
//!
//! An album in the home folder is its owner's. In shared and team folders everybody who may open the
//! folder sees it, everybody who may write there fills it, and who made it (or an administrator)
//! renames or deletes it.

use crate::{
    auth::{self, SessionUser},
    config::Config,
    db, media,
};
use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

const MOST_ALBUMS: i64 = 1000;
const MOST_AT_ONCE: usize = 2000;

pub enum Change<'a> {
    Create { scope: &'a str, name: &'a str },
    Edit { id: &'a str, name: Option<&'a str>, add: Vec<&'a str>, remove: Vec<&'a str> },
    Delete { id: &'a str },
}

/// The space of an album this person may see. An album of somebody's home does not exist for others.
fn scope_of(conn: &Connection, user: &SessionUser, id: &str) -> Result<(String, String)> {
    let found: Option<(String, String)> = conn
        .query_row("SELECT scope,owner_id FROM albums WHERE id=?", params![id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    match found {
        Some((scope, owner)) if !user.guest && (scope != "home" || owner == user.id) => Ok((scope, owner)),
        _ => bail!("not-found"),
    }
}

/// Which album to show, checked against the space that is open.
pub fn require_in(conn: &Connection, user: &SessionUser, scope: &str, id: &str) -> Result<()> {
    if scope_of(conn, user, id)?.0 != scope {
        bail!("not-found")
    }
    Ok(())
}

pub fn list(config: &Config, user: &SessionUser, scope: &str) -> Result<Vec<Value>> {
    media::require(config)?;
    if user.guest {
        bail!("forbidden")
    }
    auth::scope_root(config, user, scope)?;
    Ok(db::open_readonly(&config.db)?
        .prepare("SELECT a.id,a.name,(SELECT count(DISTINCT m.path) FROM album_photos p JOIN media_assets m ON m.id=p.asset_id WHERE p.album_id=a.id AND m.scope=a.scope),a.owner_id=?1 FROM albums a WHERE a.scope=?2 AND (a.scope<>'home' OR a.owner_id=?1) ORDER BY a.updated DESC,a.id")?
        .query_map(params![user.id, scope], |r| {
            Ok(json!({"id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,"count":r.get::<_,i64>(2)?,"mine":r.get::<_,bool>(3)? || user.role=="admin"}))
        })?
        .collect::<rusqlite::Result<_>>()?)
}

fn valid_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        bail!("invalid-album-name")
    }
    Ok(name)
}

/// Make, change or delete an album. Returns its id.
pub fn change(config: &Config, user: &SessionUser, what: Change<'_>) -> Result<String> {
    media::require(config)?;
    if user.guest {
        bail!("forbidden")
    }
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let now = auth::now();
    let id = match what {
        Change::Create { scope, name } => {
            auth::scope_root_checked(&tx, config, user, scope, true)?;
            let name = valid_name(name)?;
            let count: i64 =
                tx.query_row("SELECT count(*) FROM albums WHERE owner_id=?", params![user.id], |r| r.get(0))?;
            if count >= MOST_ALBUMS {
                bail!("too-many-albums")
            }
            let id = uuid::Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO albums(id,owner_id,scope,name,created,updated) VALUES(?,?,?,?,?,?)",
                params![id, user.id, scope, name, now, now],
            )?;
            id
        }
        Change::Edit { id, name, add, remove } => {
            let (scope, owner) = scope_of(&tx, user, id)?;
            auth::scope_root_checked(&tx, config, user, &scope, true)?;
            if add.len() + remove.len() > MOST_AT_ONCE {
                bail!("too-many-photos")
            }
            if let Some(name) = name {
                if owner != user.id && user.role != "admin" {
                    bail!("forbidden")
                }
                tx.execute("UPDATE albums SET name=? WHERE id=?", params![valid_name(name)?, id])?;
            }
            let own = if scope == "home" { user.id.as_str() } else { "" };
            for path in add {
                // Two people may have a row for one shared file; one of them is enough.
                let photo: Option<String> = tx
                    .query_row(
                        "SELECT id FROM media_assets WHERE scope=? AND path=? AND ? IN ('',owner_id) ORDER BY id LIMIT 1",
                        params![scope, path, own],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(photo) = photo else { bail!("not-found") };
                tx.execute(
                    "INSERT OR IGNORE INTO album_photos(album_id,asset_id,added) VALUES(?,?,?)",
                    params![id, photo, now],
                )?;
            }
            for path in remove {
                tx.execute("DELETE FROM album_photos WHERE album_id=? AND asset_id IN (SELECT id FROM media_assets WHERE scope=? AND path=?)",params![id,scope,path])?;
            }
            tx.execute("UPDATE albums SET updated=? WHERE id=?", params![now, id])?;
            id.to_owned()
        }
        Change::Delete { id } => {
            let (scope, owner) = scope_of(&tx, user, id)?;
            auth::scope_root_checked(&tx, config, user, &scope, true)?;
            if owner != user.id && user.role != "admin" {
                bail!("forbidden")
            }
            tx.execute("DELETE FROM albums WHERE id=?", params![id])?;
            id.to_owned()
        }
    };
    tx.commit()?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::photo_library::tests::{ANN, BOB, Nas, photo};

    #[test]
    fn an_album_holds_photos_and_never_touches_the_files() {
        let mut nas = Nas::new();
        let picture = photo("2020:05:17 08:30:00", Some("+09:00"));
        for name in ["a", "b", "c"] {
            nas.file(&format!("homes/{ANN}/{name}.jpg"), &picture);
        }
        nas.settle();
        let (config, ann, bob) =
            (&nas.config, media::load_user(&nas.config, ANN).unwrap(), media::load_user(&nas.config, BOB).unwrap());
        let edit = |user, id, name, add: &[&'static str], remove: &[&'static str]| {
            change(config, user, Change::Edit { id, name, add: add.to_vec(), remove: remove.to_vec() })
        };
        let shown = |id: &str| {
            let rows = media::gallery(
                config,
                &ann,
                "home",
                "",
                50,
                "",
                None,
                crate::photo_library::Only { album: id, ..Default::default() },
            )
            .unwrap()
            .0;
            let mut paths = rows.iter().map(|row| row["path"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
            paths.sort();
            paths
        };
        let id = change(config, &ann, Change::Create { scope: "home", name: " Trip " }).unwrap();
        edit(&ann, &id, None, &["a.jpg", "b.jpg", "a.jpg"], &[]).unwrap();
        assert_eq!(shown(&id), ["a.jpg", "b.jpg"]);
        assert_eq!(list(config, &ann, "home").unwrap(), [json!({"id":id,"name":"Trip","count":2,"mine":true})]);
        // All or nothing: a photo that is not there adds none of the others.
        assert_eq!(edit(&ann, &id, None, &["c.jpg", "missing.jpg"], &[]).unwrap_err().to_string(), "not-found");
        assert_eq!(shown(&id), ["a.jpg", "b.jpg"]);
        edit(&ann, &id, Some("Sea"), &["c.jpg"], &["a.jpg"]).unwrap();
        assert_eq!(shown(&id), ["b.jpg", "c.jpg"]);
        for name in ["", "  ", "a\nb"] {
            assert_eq!(edit(&ann, &id, Some(name), &[], &[]).unwrap_err().to_string(), "invalid-album-name");
        }

        // Not even an administrator sees or changes what is in somebody's home.
        assert!(list(config, &bob, "home").unwrap().is_empty());
        for refused in [
            edit(&bob, &id, Some("x"), &[], &[]).map(|_| ()),
            change(config, &bob, Change::Delete { id: &id }).map(|_| ()),
            media::gallery(
                config,
                &bob,
                "home",
                "",
                50,
                "",
                None,
                crate::photo_library::Only { album: &id, ..Default::default() },
            )
            .map(|_| ()),
        ] {
            assert_eq!(refused.unwrap_err().to_string(), "not-found");
        }

        // A photo in the trash is not in the album, and is again when it comes back.
        let root = auth::scope_root(config, &ann, "home").unwrap();
        let trashed = crate::mutations::move_to_trash(config, &ann, "home", &root, &root.join("b.jpg")).unwrap();
        assert_eq!(shown(&id), ["c.jpg"]);
        let row = crate::mutations::owned_trash(config, &ann, "home", &trashed).unwrap();
        crate::mutations::restore_from_trash(config, &ann, "home", &root, &row).unwrap();
        assert_eq!(shown(&id), ["b.jpg", "c.jpg"]);

        change(config, &ann, Change::Delete { id: &id }).unwrap();
        assert!(list(config, &ann, "home").unwrap().is_empty());
        assert!(root.join("b.jpg").exists() && root.join("c.jpg").exists());
    }

    #[test]
    fn another_photo_under_an_old_name_is_not_in_the_album() {
        let mut nas = Nas::new();
        let picture = photo("2020:05:17 08:30:00", Some("+09:00"));
        let files = [format!("homes/{ANN}/a.jpg"), "shared/a.jpg".to_owned()];
        for file in &files {
            nas.file(file, &picture);
        }
        nas.settle();
        let ann = media::load_user(&nas.config, ANN).unwrap();
        let albums = ["home", "shared"].map(|scope| {
            let id = change(&nas.config, &ann, Change::Create { scope, name: "Trip" }).unwrap();
            change(&nas.config, &ann, Change::Edit { id: &id, name: None, add: vec!["a.jpg"], remove: vec![] })
                .unwrap();
            id
        });
        let count = |nas: &Nas, scope: &str, id: &str| {
            media::gallery(
                &nas.config,
                &ann,
                scope,
                "",
                50,
                "",
                None,
                crate::photo_library::Only { album: id, ..Default::default() },
            )
            .unwrap()
            .0
            .len()
        };
        assert_eq!((count(&nas, "home", &albums[0]), count(&nas, "shared", &albums[1])), (1, 1));
        let home = auth::scope_root(&nas.config, &ann, "home").unwrap();
        let shared = auth::scope_root(&nas.config, &ann, "shared").unwrap();
        let places = [("home", &home), ("shared", &shared)];
        let trashed = places.map(|(scope, root)| {
            crate::mutations::move_to_trash(&nas.config, &ann, scope, root, &root.join("a.jpg")).unwrap()
        });
        // While the first ones are in the trash, and after they are gone for good.
        for purge in [false, true] {
            if purge {
                for ((scope, root), id) in places.iter().zip(&trashed) {
                    let row = crate::mutations::owned_trash(&nas.config, &ann, scope, id).unwrap();
                    crate::mutations::purge_from_trash(&nas.config, &ann, scope, root, &row).unwrap();
                    std::fs::remove_file(root.join("a.jpg")).unwrap();
                }
                nas.settle();
            }
            for file in &files {
                nas.file(file, &picture);
            }
            nas.settle();
            assert_eq!(nas.rows().len(), 2);
            assert_eq!((count(&nas, "home", &albums[0]), count(&nas, "shared", &albums[1])), (0, 0), "{purge}");
        }
    }

    #[test]
    fn an_album_of_a_shared_folder_is_for_everybody_there() {
        let mut nas = Nas::new();
        nas.file("shared/x.jpg", &photo("2020:05:17 08:30:00", None));
        nas.settle();
        let config = &nas.config;
        let (ann, bob) = (media::load_user(config, ANN).unwrap(), media::load_user(config, BOB).unwrap());
        let id = change(config, &bob, Change::Create { scope: "shared", name: "Party" }).unwrap();
        change(config, &ann, Change::Edit { id: &id, name: None, add: vec!["x.jpg"], remove: vec![] }).unwrap();
        assert_eq!(list(config, &ann, "shared").unwrap(), [json!({"id":id,"name":"Party","count":1,"mine":false})]);
        assert!(list(config, &ann, "home").unwrap().is_empty());
        for refused in [
            change(config, &ann, Change::Edit { id: &id, name: Some("Mine"), add: vec![], remove: vec![] }),
            change(config, &ann, Change::Delete { id: &id }),
        ] {
            assert_eq!(refused.unwrap_err().to_string(), "forbidden");
        }
        // The album is asked for in another space than its own.
        assert!(
            media::gallery(
                config,
                &ann,
                "home",
                "",
                50,
                "",
                None,
                crate::photo_library::Only { album: &id, ..Default::default() }
            )
            .is_err()
        );
        let guest = SessionUser { guest: true, ..ann };
        assert!(list(config, &guest, "shared").is_err());
        assert!(change(config, &guest, Change::Create { scope: "shared", name: "x" }).is_err());
    }
}
