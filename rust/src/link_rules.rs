//! Who may hand out files to people without an account, and under which conditions. An administrator sets
//! the rules and sees every open link. The rule about who applies to links that exist as well: they stop
//! while it forbids them, and work again when it no longer does.
use crate::{
    auth::{self, SessionUser},
    config::Config,
    db, mutations, public_files,
};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

/// From the most open to the closed one. The words are what the database and the API say.
const WHO: [&str; 4] = ["everyone", "writers", "admins", "nobody"];
const DAYS_MAX: i64 = 3650;
const SHOWN_MAX: i64 = 500;

pub struct Rules {
    who: &'static str,
    password: bool,
    /// How long a link may live; 0 is without an end.
    days: i64,
}

pub fn read(conn: &Connection) -> Result<Rules> {
    let mut known = conn.prepare_cached("SELECT name,value FROM settings WHERE name LIKE 'links:%'")?;
    let known: HashMap<String, String> =
        known.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    let value = |name: &str| known.get(name).map_or("", String::as_str);
    // Before there were rules, everybody could. A rule that cannot be read is the strictest one.
    let who = match value("links:who") {
        "" => WHO[0],
        said => WHO.into_iter().find(|word| *word == said).unwrap_or("nobody"),
    };
    Ok(Rules { who, password: value("links:password") == "1", days: value("links:days").parse().unwrap_or(0) })
}

impl Rules {
    pub fn json(&self) -> Value {
        json!({"who":self.who,"password":self.password,"days":self.days})
    }
    /// Whether this person may have links to files of this space.
    pub fn permit(&self, config: &Config, user: &SessionUser, scope: &str) -> Result<()> {
        let may = match self.who {
            "everyone" => true,
            "writers" => mutations::require_scope_write(config, user, scope).is_ok(),
            "admins" => user.role == "admin",
            _ => false,
        };
        if may { Ok(()) } else { bail!("links-not-allowed") }
    }
    /// Whether a new link keeps the other rules.
    pub fn accept(&self, password: &str, expires: i64) -> Result<()> {
        if self.password && password.is_empty() {
            bail!("link-password-required")
        }
        // An hour more, for a clock that is wrong and for the day on which summer time ends.
        if self.days > 0 && (expires == 0 || expires > auth::now() + self.days * 86_400 + 3600) {
            bail!("link-expiry-required")
        }
        Ok(())
    }
}

pub fn save(conn: &Connection, body: &Value) -> Result<Rules> {
    let who = body["who"].as_str().filter(|who| WHO.contains(who)).context("invalid-link-rules")?;
    let password = body["password"].as_bool().context("invalid-link-rules")?;
    let days = body["days"].as_i64().filter(|days| (0..=DAYS_MAX).contains(days)).context("invalid-link-rules")?;
    for (name, value) in [("who", who), ("password", if password { "1" } else { "0" }), ("days", &days.to_string())] {
        conn.execute(
            "INSERT INTO settings(name,value) VALUES('links:'||?,?) ON CONFLICT(name) DO UPDATE SET value=excluded.value",
            params![name, value],
        )?;
    }
    read(conn)
}

/// The address of a link is its key. The administrator gets another name for it, which opens nothing.
fn handle(id: &str) -> String {
    hex::encode(&Sha256::digest(format!("shnas/link-handle/v1\0{id}"))[..16])
}

/// Every open link. Names of files the administrator may not see, in somebody's own folder or in a team
/// they are not part of, stay hidden here as well.
pub fn all(config: &Config, admin: &SessionUser) -> Result<Vec<Value>> {
    let conn = db::open_readonly(&config.db)?;
    let rules = read(&conn)?;
    let mut statement = conn.prepare("SELECT s.id,s.owner_id,s.scope,s.path,s.created,s.expires,s.password_verifier IS NOT NULL,s.upload_only,u.username,t.name FROM shares s JOIN users u ON u.id=s.owner_id LEFT JOIN team_folders t ON s.scope='team:'||t.id WHERE s.revoked=0 AND (s.expires=0 OR s.expires>?) ORDER BY s.created DESC,s.id LIMIT ?")?;
    let mut works: HashMap<(String, String), bool> = HashMap::new();
    let mut sees: HashMap<String, bool> = HashMap::new();
    let mut rows = statement.query(params![auth::now(), SHOWN_MAX])?;
    let mut links = Vec::new();
    while let Some(row) = rows.next()? {
        let (id, owner, scope): (String, String, String) = (row.get(0)?, row.get(1)?, row.get(2)?);
        let seen = *sees.entry(scope.clone()).or_insert_with(|| auth::scope_root(config, admin, &scope).is_ok())
            && (scope != "home" || owner == admin.id);
        let path = if seen { Some(row.get::<_, String>(3)?) } else { None };
        let works = *works.entry((owner.clone(), scope.clone())).or_insert_with(|| {
            public_files::principal(config, &owner, None).is_ok_and(|owner| {
                auth::scope_root(config, &owner, &scope).is_ok() && rules.permit(config, &owner, &scope).is_ok()
            })
        });
        let space = if scope.starts_with("team:") { "team" } else { scope.as_str() };
        links.push(json!({"handle":handle(&id),"owner":row.get::<_,String>(8)?,"space":space,"folder":row.get::<_,Option<String>>(9)?,"path":path,"created":row.get::<_,i64>(4)?,"expires":row.get::<_,i64>(5)?,"password":row.get::<_,bool>(6)?,"upload_only":row.get::<_,bool>(7)?,"works":works}));
    }
    Ok(links)
}

/// Ends the link with this handle. Returns whose it was.
pub fn end(conn: &Connection, wanted: &str) -> Result<String> {
    let mut statement = conn.prepare("SELECT id,owner_id FROM shares WHERE revoked=0")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        if handle(&id) == wanted {
            conn.execute("UPDATE shares SET revoked=1 WHERE id=?", params![id])?;
            return Ok(row.get(1)?);
        }
    }
    bail!("not-found")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        media,
        photo_library::tests::{ANN, BOB, Nas},
        shares,
    };

    #[test]
    fn rules_apply_to_new_links_and_to_those_that_exist() {
        let nas = Nas::new();
        let config = &nas.config;
        let conn = nas.db();
        // Ann may read the team folder. Bob is the administrator, but not part of the team.
        conn.execute("INSERT INTO team_folders(id,name,storage,created) VALUES('t1','Trip','trip',1)", []).unwrap();
        conn.execute("INSERT INTO folder_grants VALUES('t1','user',?,'read',1)", params![ANN]).unwrap();
        nas.file("teams/trip/plan.txt", b"plan");
        nas.file(&format!("homes/{ANN}/diary.txt"), b"diary");
        nas.file(&format!("homes/{BOB}/own.txt"), b"own");
        let (ann, bob) = (media::load_user(config, ANN).unwrap(), media::load_user(config, BOB).unwrap());
        let create = |user: &SessionUser, scope: &str, path: &str, more: Value| {
            let mut body = json!({"scope":scope,"path":path});
            body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            shares::create(config, user, &body).map(|made| made["id"].as_str().unwrap().to_owned())
        };
        let refused = |result: Result<String>| result.unwrap_err().to_string();
        let set = |who: &str, password: bool, days: i64| {
            save(&conn, &json!({"who":who,"password":password,"days":days})).unwrap();
        };
        assert_eq!(read(&conn).unwrap().who, "writers", "a new installation");
        conn.execute("DELETE FROM settings WHERE name LIKE 'links:%'", []).unwrap();
        // As it was before there were rules.
        let team = create(&ann, "team:t1", "plan.txt", json!({})).unwrap();
        create(&ann, "home", "diary.txt", json!({})).unwrap();
        let works = |space: &str| {
            let links = all(config, &bob).unwrap();
            links.iter().find(|link| link["space"] == space).unwrap()["works"].as_bool().unwrap()
        };
        let opens = |id: &str| {
            let grant = shares::authorize(config, id, "", false, "10.0.0.1", false).unwrap();
            shares::share_root(config, &grant).is_ok()
        };
        assert!(works("team") && works("home") && opens(&team));
        assert!(!json!(all(config, &bob).unwrap()).to_string().contains("plan.txt"));

        set("writers", false, 0);
        assert_eq!(refused(create(&ann, "team:t1", "plan.txt", json!({}))), "links-not-allowed");
        create(&ann, "home", "diary.txt", json!({})).unwrap();
        assert!(!works("team") && works("home") && !opens(&team));
        set("admins", false, 0);
        assert_eq!(refused(create(&ann, "home", "diary.txt", json!({}))), "links-not-allowed");
        create(&bob, "home", "own.txt", json!({})).unwrap();
        set("nobody", false, 0);
        assert_eq!(refused(create(&bob, "home", "own.txt", json!({}))), "links-not-allowed");
        set("everyone", true, 7);
        assert!(opens(&team), "it works again");

        let (day, now) = (86_400, auth::now());
        assert_eq!(refused(create(&ann, "home", "diary.txt", json!({"expires":now+day}))), "link-password-required");
        for expires in [0, now + 9 * day] {
            let more = json!({"password":"open sesame","expires":expires});
            assert_eq!(refused(create(&ann, "home", "diary.txt", more)), "link-expiry-required");
        }
        create(&ann, "home", "diary.txt", json!({"password":"open sesame","expires":now+7*day})).unwrap();
        for wrong in [
            json!({}),
            json!({"who":"all","password":true,"days":1}),
            json!({"who":"nobody","password":true,"days":-1}),
        ] {
            assert!(save(&conn, &wrong).is_err());
        }
        conn.execute("UPDATE settings SET value='?' WHERE name='links:who'", []).unwrap();
        assert_eq!(read(&conn).unwrap().who, "nobody", "what cannot be read is closed");
    }

    #[test]
    fn an_administrator_sees_and_ends_links_but_does_not_get_their_addresses() {
        let nas = Nas::new();
        let config = &nas.config;
        nas.file(&format!("homes/{ANN}/diary.txt"), b"diary");
        nas.file(&format!("homes/{BOB}/own.txt"), b"own");
        nas.file("shared/party.txt", b"party");
        let (ann, bob) = (media::load_user(config, ANN).unwrap(), media::load_user(config, BOB).unwrap());
        mutations::register_shared_owner(config, ANN, "party.txt").unwrap();
        let mut ids = Vec::new();
        for (user, scope, path) in
            [(&ann, "home", "diary.txt"), (&bob, "home", "own.txt"), (&ann, "shared", "party.txt")]
        {
            let made = shares::create(config, user, &json!({"scope":scope,"path":path})).unwrap();
            ids.push(made["id"].as_str().unwrap().to_owned());
        }
        let links = all(config, &bob).unwrap();
        let text = json!(links).to_string();
        assert!(ids.iter().all(|id| !text.contains(id.as_str())) && !text.contains("diary"), "{text}");
        assert!(text.contains("own.txt") && text.contains("party.txt"));
        let shared = links.iter().find(|link| link["space"] == "shared").unwrap();
        let conn = nas.db();
        assert_eq!(end(&conn, shared["handle"].as_str().unwrap()).unwrap(), ANN);
        assert!(end(&conn, shared["handle"].as_str().unwrap()).is_err() && end(&conn, &ids[0]).is_err());
        assert_eq!(all(config, &bob).unwrap().len(), 2);
    }

    #[test]
    fn a_file_lists_its_own_links_and_they_end_in_every_space() {
        let nas = Nas::new();
        let config = &nas.config;
        let ann = media::load_user(config, ANN).unwrap();
        for name in ["a.txt", "b.txt"] {
            nas.file(&format!("shared/{name}"), b"x");
            mutations::register_shared_owner(config, ANN, name).unwrap();
            shares::create(config, &ann, &json!({"scope":"shared","path":name})).unwrap();
        }
        let of = |path: &str| shares::list(config, &ann, "shared", path).unwrap()["shares"].as_array().unwrap().clone();
        assert_eq!((of("").len(), of("a.txt").len(), of("./b.txt").len()), (2, 1, 1));
        let id = of("a.txt")[0]["id"].as_str().unwrap().to_owned();
        let bob = media::load_user(config, BOB).unwrap();
        assert!(shares::revoke(config, &bob, &id).is_err(), "not theirs");
        shares::revoke(config, &ann, &id).unwrap();
        assert_eq!(of("a.txt")[0]["revoked"], 1);
    }
}
