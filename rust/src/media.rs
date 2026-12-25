use crate::{
    albums,
    auth::{self, SessionUser},
    config::Config,
    content_identity, db, files, paths, perf,
    photo_library::{CHOSEN, Only},
    places, render_process,
};
use anyhow::{Context, Result, bail};
use hmac::{Hmac, Mac};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

const MEDIA_SUFFIXES: [&str; 14] =
    ["jpg", "jpeg", "png", "webp", "heic", "heif", "dng", "mp4", "mov", "m4v", "3gp", "3gpp", "webm", "mkv"];
/// How ffmpeg has to read a file of this kind; nothing for kinds it is not asked about. A file is
/// never read as anything else than what its name says.
fn demuxer(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "mp4" | "mov" | "m4v" | "3gp" | "3gpp" | "avif" => "mov",
        "webm" | "mkv" => "matroska",
        "avi" => "avi",
        "gif" => "gif",
        "jpg" | "jpeg" | "png" | "webp" | "heic" | "heif" | "dng" | "bmp" | "tif" | "tiff" => "image2",
        _ => return None,
    })
}
/// Whether this server makes a small picture of such a file by itself, without the document service.
pub fn makes_thumbnail(ext: &str) -> bool {
    demuxer(ext).is_some()
}
pub fn is_video(ext: &str) -> bool {
    matches!(ext, "mp4" | "mov" | "m4v" | "3gp" | "3gpp" | "webm" | "mkv" | "avi")
}
fn enabled(config: &Config) -> Result<bool> {
    let conn = db::open_readonly(&config.db)?;
    Ok(conn
        .query_row("SELECT enabled FROM feature_flags WHERE name='media'", [], |r| r.get::<_, i64>(0))
        .optional()?
        .unwrap_or(0)
        != 0)
}
pub fn require(config: &Config) -> Result<()> {
    if enabled(config)? { Ok(()) } else { bail!("feature-disabled") }
}
fn suffix(path: &Path) -> String {
    path.extension().and_then(|v| v.to_str()).unwrap_or("").to_ascii_lowercase()
}
pub fn kind(path: &Path) -> Result<&'static str> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink()
        || !meta.is_file()
        || meta.len()
            > std::env::var("NAS_MEDIA_MAX_BYTES")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(2 * 1024 * 1024 * 1024u64)
    {
        bail!("invalid-media")
    }
    let ext = suffix(path);
    if !MEDIA_SUFFIXES.contains(&ext.as_str()) {
        bail!("unsupported-media")
    }
    let mut f = File::open(path)?;
    let mut sample = vec![0u8; 4096.min(meta.len() as usize)];
    f.read_exact(&mut sample)?;
    let valid = match ext.as_str() {
        "jpg" | "jpeg" => sample.starts_with(&[0xff, 0xd8, 0xff]),
        "png" => sample.starts_with(b"\x89PNG\r\n\x1a\n"),
        "webp" => sample.starts_with(b"RIFF") && sample.get(8..12) == Some(b"WEBP"),
        "heic" | "heif" | "mp4" | "mov" | "m4v" | "3gp" | "3gpp" => {
            sample.len() >= 12 && sample.get(4..8) == Some(b"ftyp")
        }
        "webm" | "mkv" => sample.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]),
        "dng" => sample.starts_with(&[0x49, 0x49, 0x2a, 0x00]) || sample.starts_with(&[0x4d, 0x4d, 0x00, 0x2a]),
        _ => false,
    };
    if !valid {
        bail!("invalid-media")
    }
    if matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp")
        && (sample.windows(4).any(|w| w == b"PK\x03\x04")
            || String::from_utf8_lossy(&sample).to_lowercase().contains("<html"))
    {
        bail!("polyglot-media")
    }
    Ok(if is_video(&ext) { "video" } else { "photo" })
}
fn valid_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}
pub fn index(config: &Config, user: &SessionUser, scope: &str, root: &Path, source: &Path) -> Result<(String, String)> {
    index_with_metadata(config, user, scope, root, source, None, None, "")
}
/// The id of a new row. A renamed photo keeps the id it was given under its first name, so that
/// one may be taken when another photo comes to the old name. A photo in the trash keeps its id too.
pub fn new_asset_id(conn: &Connection, owner: &str, scope: &str, relative: &str) -> Result<String> {
    let of = |text: String| hex::encode(Sha256::digest(text.as_bytes()));
    let id = of(format!("{owner}\0{scope}\0{relative}"));
    let taken: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM media_assets WHERE id=?1) OR EXISTS(SELECT 1 FROM trash_media_assets WHERE id=?1)",
        params![id],
        |r| r.get(0),
    )?;
    Ok(if taken { of(uuid::Uuid::new_v4().to_string()) } else { id })
}
pub fn index_with_metadata(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    root: &Path,
    source: &Path,
    expected_sha256: Option<&str>,
    captured_at: Option<i64>,
    mime: &str,
) -> Result<(String, String)> {
    // HTTP indexing and legacy outbox rows both name user-visible namespace
    // files. Validate before sniffing/hash reads, never after catalog insertion.
    let relative = files::rel(source, root)?;
    if paths::user_path(root, &relative)?.as_path() != source {
        bail!("media-source-outside-scope")
    }
    require(config)?;
    let media_kind = kind(source)?.to_owned();
    let relative = files::rel(source, root)?;
    let now = auth::now();
    let meta = source.metadata()?;
    let modified = meta.modified()?.duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let identity =
        content_identity::get_or_hash(config, &content_identity::namespace(&user.id, scope), &relative, source)?;
    let (size, digest) = (identity.size, identity.sha256);
    if let Some(expected) = expected_sha256 {
        if !valid_sha256(expected) || !digest.eq_ignore_ascii_case(expected) {
            bail!("media-hash-mismatch")
        }
    }
    let captured = captured_at.filter(|v| *v > 0 && *v <= now + 86_400);
    if captured_at.is_some() && captured.is_none() {
        bail!("invalid-media-captured-at")
    }
    let mime = mime.trim();
    if mime.len() > 128 || mime.chars().any(char::is_control) {
        bail!("invalid-media-mime")
    }
    let conn = db::open(&config.db)?;
    let id = new_asset_id(&conn, &user.id, scope, &relative)?;
    let id = conn.query_row("INSERT INTO media_assets(id,owner_id,scope,path,kind,size,modified,created,content_sha256,captured_at,mime) VALUES(?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(owner_id,scope,path) DO UPDATE SET kind=excluded.kind,size=excluded.size,modified=excluded.modified,content_sha256=excluded.content_sha256,captured_at=COALESCE(excluded.captured_at,media_assets.captured_at),mime=CASE WHEN excluded.mime<>'' THEN excluded.mime ELSE media_assets.mime END RETURNING id",params![id,user.id,scope,relative,media_kind,size as i64,modified,now,digest,captured,mime],|r|r.get::<_,String>(0))?;
    Ok((id, media_kind))
}
pub fn duplicate(config: &Config, user: &SessionUser, scope: &str, digest: &str, size: u64) -> Result<Option<String>> {
    require(config)?;
    if !valid_sha256(digest) {
        bail!("invalid-media-sha256")
    };
    let root = auth::scope_root(config, user, scope)?;
    let conn = db::open(&config.db)?;
    let candidates = {
        let mut statement=conn.prepare("SELECT id,path FROM media_assets WHERE owner_id=? AND scope=? AND content_sha256=? AND size=? ORDER BY created,id")?;
        statement
            .query_map(
                params![user.id, scope, digest.to_ascii_lowercase(), i64::try_from(size).unwrap_or(i64::MAX)],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (id, path) in candidates {
        let source = match paths::user_path(&root, &path) {
            Ok(v) => v,
            Err(_) => {
                conn.execute("DELETE FROM media_assets WHERE id=? AND owner_id=?", params![id, user.id])?;
                continue;
            }
        };
        let good = (|| -> Result<bool> {
            let meta = fs::symlink_metadata(&source)?;
            if meta.file_type().is_symlink() || !meta.is_file() || meta.len() != size {
                return Ok(false);
            };
            let identity =
                content_identity::get_or_hash(config, &content_identity::namespace(&user.id, scope), &path, &source)?;
            Ok(identity.size == size && identity.sha256.eq_ignore_ascii_case(digest))
        })();
        match good {
            Ok(true) => return Ok(Some(path)),
            _ => {
                conn.execute("DELETE FROM media_assets WHERE id=? AND owner_id=?", params![id, user.id])?;
            }
        }
    }
    Ok(None)
}
fn permanent_index_error(error: &anyhow::Error, attempts: i64) -> bool {
    let message = error.to_string();
    attempts >= 8
        || message.contains("No such file")
        || message.contains("not-found")
        || message.contains("invalid-path")
        || message.contains("reserved-path")
        || message.contains("path-outside-root")
        || message.contains("unsupported-media")
        || message.contains("invalid-media")
        || message.contains("user-not-found")
        || message.contains("forbidden")
        || message.contains("Permission denied")
}
pub fn process_index_outbox(config: &Config, limit: i64) -> Result<usize> {
    let now = auth::now();
    let conn = db::open(&config.db)?;
    conn.execute(
        "UPDATE media_index_outbox SET state='queued',retry_at=? WHERE state='running' AND updated<=?",
        params![now, now - 60],
    )?;
    let rows = {
        let mut s=conn.prepare("SELECT upload_id,owner_id,scope,path,attempts,content_sha256,captured_at,mime FROM media_index_outbox WHERE state='queued' AND (retry_at<=? OR attempts>=8) ORDER BY created,upload_id LIMIT ?")?;
        s.query_map(params![now, limit], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, Option<i64>>(6)?,
                r.get::<_, String>(7)?,
            ))
        })?
        .filter_map(Result::ok)
        .collect::<Vec<_>>()
    };
    let mut processed = 0;
    for (upload, owner, scope, path, attempts, digest, captured, mime) in rows {
        if conn.execute("UPDATE media_index_outbox SET state='running',attempts=attempts+1,updated=? WHERE upload_id=? AND state='queued' AND (retry_at<=? OR attempts>=8)",params![now,upload,now])?==0{continue}
        let result = (|| -> Result<()> {
            let user = load_user(config, &owner)?;
            let root = auth::scope_root(config, &user, &scope)?;
            let source = paths::user_path(&root, &path)?;
            index_with_metadata(config, &user, &scope, &root, &source, digest.as_deref(), captured, &mime)?;
            Ok(())
        })();
        match result {
            Ok(_) => {
                conn.execute("DELETE FROM media_index_outbox WHERE upload_id=? AND state='running'", params![upload])?;
            }
            Err(e) => {
                if permanent_index_error(&e, attempts) {
                    conn.execute(
                        "DELETE FROM media_index_outbox WHERE upload_id=? AND state='running'",
                        params![upload],
                    )?;
                    conn.execute(
                        "DELETE FROM media_assets WHERE owner_id=? AND scope=? AND path=?",
                        params![owner, scope, path],
                    )?;
                } else {
                    let delay = std::cmp::min(3600, 30 * (1i64 << ((attempts.min(7) + 1) as u32)));
                    conn.execute("UPDATE media_index_outbox SET state='queued',retry_at=?,last_error=?,updated=? WHERE upload_id=? AND state='running'",params![now+delay,e.to_string().chars().take(512).collect::<String>(),now,upload])?;
                }
            }
        }
        processed += 1
    }
    Ok(processed)
}
pub(crate) fn load_user(config: &Config, id: &str) -> Result<SessionUser> {
    let conn = db::open_readonly(&config.db)?;
    conn.query_row("SELECT id,username,role,state,quota_bytes,must_change_password,session_epoch,guest,created,password_changed,privacy_mode,display_name,email,timezone,locale FROM users WHERE id=?",params![id],|r|Ok(SessionUser{id:r.get(0)?,username:r.get(1)?,role:r.get(2)?,state:r.get(3)?,quota_bytes:r.get(4)?,must_change_password:r.get::<_,i64>(5)?!=0,session_epoch:r.get(6)?,guest:r.get::<_,i64>(7)?!=0,created:r.get(8)?,password_changed:r.get(9)?,privacy_mode:r.get::<_,i64>(10)?!=0,display_name:r.get(11)?,email:r.get(12)?,timezone:r.get(13)?,locale:r.get(14)?,csrf:String::new(),sid:String::new(),restricted:false,device_id:String::new()})).map_err(Into::into)
}
/// Photos and videos below `path`, newest first. Like the file list, a shared or team
/// folder shows everyone's files: `scope_root` has already checked access to the scope.
/// Guests keep to their own rows, because public files reach them only through `public_files`.
pub fn gallery(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    path: &str,
    limit: i64,
    cursor: &str,
    before: Option<i64>,
    only: Only,
) -> Result<(Vec<Value>, Option<String>)> {
    require(config)?;
    let root = auth::scope_root(config, user, scope)?;
    let conn = db::open_readonly(&config.db)?;
    let row_json = |r: &rusqlite::Row<'_>| -> rusqlite::Result<Value> {
        Ok(
            json!({"id":r.get::<_,String>(0)?,"path":r.get::<_,String>(1)?,"kind":r.get::<_,String>(2)?,"size":r.get::<_,i64>(3)?,"modified":r.get::<_,i64>(4)?,"created":r.get::<_,i64>(5)?,"sha256":r.get::<_,Option<String>>(6)?,"captured_at":r.get::<_,Option<i64>>(7)?,"mime":r.get::<_,String>(8)?}),
        )
    };
    let folder = if path.is_empty() {
        String::new()
    } else {
        format!("{}/", files::rel(&paths::user_path(&root, path)?, &root)?)
    };
    let everyone = scope != "home" && !user.guest;
    if !only.album.is_empty() {
        albums::require_in(&conn, user, scope, only.album)?;
    }
    let [west, south, east, north] = places::sides(only.area);
    let chosen = format!("{CHOSEN} AND substr(path,1,length(?10))=?10");
    let (created, id) = if cursor.is_empty() {
        (before.unwrap_or(i64::MAX), String::new())
    } else {
        conn.query_row(
            &format!("SELECT COALESCE(captured_at,created),id FROM media_assets WHERE {chosen} AND id=?11"),
            params![user.id, scope, everyone, only.album, only.place, west, south, east, north, folder, cursor],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .context("invalid-cursor")?
    };
    let rows=conn.prepare(&format!("SELECT id,path,kind,size,modified,created,content_sha256,captured_at,mime FROM media_assets WHERE {chosen} AND (COALESCE(captured_at,created)<?11 OR (COALESCE(captured_at,created)=?11 AND id<?12)) ORDER BY COALESCE(captured_at,created) DESC,id DESC LIMIT ?13"))?.query_map(params![user.id,scope,everyone,only.album,only.place,west,south,east,north,folder,created,id,limit+1],row_json)?.collect::<rusqlite::Result<Vec<_>>>()?;
    let more = rows.len() as i64 > limit;
    let rows = rows.into_iter().take(limit as usize).collect::<Vec<_>>();
    // Legacy rows may predate namespace reservation. Do not expose their
    // metadata; advance the underlying cursor even if a page contains only
    // hidden rows so the next request can still reach authorized files.
    let next = if more { rows.last().and_then(|row| row["id"].as_str()).map(ToOwned::to_owned) } else { None };
    let mut visible = Vec::with_capacity(rows.len());
    for mut row in rows {
        if row["path"].as_str().is_none_or(|path| paths::user_path(&root, path).is_err()) {
            continue;
        }
        let id = row["id"].as_str().unwrap_or("");
        row["url"] = json!(format!("/api/v2/media/assets/{id}"));
        visible.push(row);
    }
    Ok((visible, next))
}
pub fn asset(config: &Config, user: &SessionUser, id: &str) -> Result<(PathBuf, String)> {
    require(config)?;
    let conn = db::open_readonly(&config.db)?;
    let (scope, path) = conn
        .query_row(
            "SELECT scope,path FROM media_assets WHERE id=? AND (owner_id=? OR (scope<>'home' AND ?))",
            params![id, user.id, !user.guest],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?
        .context("not-found")?;
    let root = auth::scope_root(config, user, &scope)?;
    Ok((
        paths::user_path(&root, &path)?,
        Path::new(&path).file_name().and_then(|v| v.to_str()).unwrap_or("media").to_owned(),
    ))
}
pub fn artifact_root(config: &Config) -> Result<PathBuf> {
    let configured = std::env::var("NAS_MEDIA_ARTIFACT_ROOT")
        .ok()
        .map(PathBuf::from)
        .unwrap_or_else(|| config.root.join(".media-artifacts"));
    if configured != config.root.join(".media-artifacts") {
        bail!("media-artifact-root-invalid")
    };
    fs::create_dir_all(&configured)?;
    Ok(configured)
}
pub fn artifact_path(config: &Config, user: &SessionUser, scope: &str, id: &str) -> Result<PathBuf> {
    if id.len() < 20 || id.len() > 128 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        bail!("invalid-media-artifact")
    };
    let root = artifact_root(config)?;
    let ns = if scope == "shared" {
        root.join("shared")
    } else if let Some(team) = scope.strip_prefix("team:") {
        root.join("teams").join(team)
    } else if scope == "home" {
        root.join("homes").join(&user.id)
    } else {
        bail!("invalid-media-artifact")
    };
    let d = ns.join("derivatives");
    fs::create_dir_all(&d)?;
    Ok(d.join(format!("{id}.jpg")))
}
pub fn migrate_legacy_jobs(config: &Config) -> Result<usize> {
    let now = auth::now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let changed=tx.execute("INSERT OR IGNORE INTO core_jobs(id,kind,dedupe_key,submitter_id,payload,result,state,owner,lease_expires,lease_fence,attempts,max_attempts,retry_at,last_error,created,updated) SELECT id,'media.derivative',id,submitter_id,payload,result,CASE WHEN state='running' AND lease_expires<=? AND attempts<max_attempts THEN 'queued' ELSE state END,CASE WHEN state='running' AND lease_expires>? THEN owner ELSE NULL END,CASE WHEN state='running' AND lease_expires>? THEN lease_expires ELSE 0 END,lease_fence,attempts,max_attempts,retry_at,last_error,created,updated FROM worker_jobs WHERE worker='media'",params![now,now,now])?;
    tx.commit()?;
    Ok(changed)
}
fn media_job(config: &Config, user: &SessionUser, id: &str) -> Result<(String, String, Option<String>)> {
    let conn = db::open_readonly(&config.db)?;
    if let Some(row) = conn
        .query_row(
            "SELECT state,payload,result FROM core_jobs WHERE id=? AND kind='media.derivative' AND submitter_id=?",
            params![id, user.id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?)),
        )
        .optional()?
    {
        return Ok(row);
    }
    drop(conn);
    let conn = db::open_readonly(&config.db)?;
    conn.query_row(
        "SELECT state,payload,result FROM worker_jobs WHERE id=? AND worker='media' AND submitter_id=?",
        params![id, user.id],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?)),
    )
    .optional()?
    .context("not-found")
}
fn derivative_source(config: &Config, user: &SessionUser, scope: &str, payload: &Value) -> Result<(PathBuf, String)> {
    // The persisted source is relative to NAS_ROOT, while reserved names are
    // defined relative to the current authorized file namespace. Keep private
    // output artifacts on their separate opaque-ID path.
    let root = auth::scope_root(config, user, scope)?;
    let source = paths::safe_path(&config.root, payload["source"].as_str().context("media-result-unavailable")?)?;
    if source != root && !source.starts_with(&root) {
        bail!("media-source-outside-scope")
    }
    let relative = files::rel(&source, &root)?;
    let source = paths::user_path(&root, &relative)?;
    Ok((source, relative))
}
pub fn queue_derivative(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    root: &Path,
    path: &str,
    preset: &str,
) -> Result<String> {
    require(config)?;
    if !matches!(preset, "thumbnail" | "preview") {
        bail!("invalid-media-job")
    };
    let source = paths::user_path(root, path)?;
    kind(&source)?;
    let (size, digest) = if user.guest {
        let artifact = crate::public_files::open(config, &content_identity::namespace(&user.id, scope), path)?;
        (artifact.size, artifact.digest)
    } else {
        let identity =
            content_identity::get_or_hash(config, &content_identity::namespace(&user.id, scope), path, &source)?;
        (identity.size, identity.sha256)
    };
    let data = format!("{}\0{}\0{}\0{}\0{}\0{}", user.id, scope, path, preset, size, digest);
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&config.secret).unwrap();
    mac.update(data.as_bytes());
    let id = hex::encode(mac.finalize().into_bytes());
    let artifact = artifact_path(config, user, scope, &id)?;
    let rel_source = source.strip_prefix(&config.root)?.to_string_lossy().into_owned();
    let rel_artifact = artifact.strip_prefix(artifact_root(config)?)?.to_string_lossy().into_owned();
    let payload = json!({"v":1,"submitter_id":user.id,"scope":scope,"source":rel_source,"derivative_id":id,"artifact":rel_artifact,"preset":preset,"source_bytes":size,"source_sha256":digest});
    let payload_text = serde_json::to_string(&payload)?;
    let now = auth::now();
    let conn = db::open(&config.db)?;
    let existing = conn
        .query_row(
            "SELECT payload,state FROM core_jobs WHERE id=? AND kind='media.derivative' AND submitter_id=?",
            params![id, user.id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    if let Some((old, state)) = existing {
        if old != payload_text {
            bail!("media-delivery-conflict")
        };
        if state == "failed" {
            conn.execute("UPDATE core_jobs SET state='queued',owner=NULL,lease_expires=0,lease_fence=lease_fence+1,attempts=0,retry_at=0,result=NULL,last_error=NULL,updated=? WHERE id=? AND kind='media.derivative' AND state='failed'",params![now,id])?;
        }
    } else {
        conn.execute("INSERT INTO core_jobs(id,kind,dedupe_key,submitter_id,payload,result,state,owner,lease_expires,lease_fence,attempts,max_attempts,retry_at,last_error,created,updated) VALUES(?,'media.derivative',?,?,?,NULL,'queued',NULL,0,0,0,5,0,NULL,?,?)",params![id,id,user.id,payload_text,now,now])?;
        perf::job_enqueued();
    }
    crate::jobs::wake(config);
    Ok(id)
}
pub fn derivative(config: &Config, user: &SessionUser, id: &str) -> Result<Value> {
    require(config)?;
    let (state, payload, result) = media_job(config, user, id)?;
    let payload: Value = serde_json::from_str(&payload)?;
    if payload.get("v").and_then(Value::as_i64) != Some(1)
        || payload.get("submitter_id").and_then(Value::as_str) != Some(&user.id)
        || payload.get("derivative_id").and_then(Value::as_str) != Some(id)
    {
        bail!("media-result-unavailable")
    };
    if state == "succeeded" {
        let result: Value = serde_json::from_str(result.as_deref().unwrap_or("{}"))?;
        if result != json!({"state":"succeeded","derivative_id":id}) {
            bail!("media-result-unavailable")
        };
        Ok(
            json!({"v":1,"state":"succeeded","derivative_id":id,"artifact_url":format!("/api/v2/media/derivatives/{id}/artifact")}),
        )
    } else if state == "failed" {
        let result: Value = serde_json::from_str(result.as_deref().unwrap_or("{}"))?;
        if result == json!({"state":"failed","error":"media-derivative-failed"}) {
            Ok(json!({"v":1,"state":"failed","error":"media-derivative-failed"}))
        } else {
            bail!("media-result-unavailable")
        }
    } else {
        Ok(json!({"v":1,"state":state,"derivative_id":id}))
    }
}
pub fn derivative_artifact(config: &Config, user: &SessionUser, id: &str) -> Result<PathBuf> {
    let status = derivative(config, user, id)?;
    if status["state"] != "succeeded" {
        bail!("media-not-ready")
    };
    let (_, payload, _) = media_job(config, user, id)?;
    let p: Value = serde_json::from_str(&payload)?;
    let scope = p["scope"].as_str().context("media-result-unavailable")?;
    let (_source, relative) = derivative_source(config, user, scope, &p)?;
    if user.guest {
        let artifact = crate::public_files::open(config, &content_identity::namespace(&user.id, scope), &relative)?;
        if p["source_sha256"].as_str() != Some(&artifact.digest) || p["source_bytes"].as_u64() != Some(artifact.size) {
            bail!("media-source-changed")
        }
    }
    let expected = artifact_path(config, user, scope, id)?;
    let rel = expected.strip_prefix(artifact_root(config)?)?.to_string_lossy().into_owned();
    if p["artifact"].as_str() != Some(&rel)
        || !expected.is_file()
        || expected.symlink_metadata()?.file_type().is_symlink()
    {
        bail!("media-result-unavailable")
    };
    Ok(expected)
}
struct ThumbnailOptions {
    ffmpeg: String,
    heif: String,
    timeout: Duration,
    input_max: u64,
    // Only runner/FD unit fixtures may omit OS isolation; production has no
    // option or environment switch that disables it. Native kernel tests use it.
    #[cfg(test)]
    sandbox: bool,
}
impl ThumbnailOptions {
    fn from_environment() -> Self {
        Self {
            ffmpeg: std::env::var("NAS_MEDIA_TOOL").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "ffmpeg".into()),
            heif: std::env::var("NAS_MEDIA_HEIF_TOOL")
                .ok()
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "heif-convert".into()),
            timeout: Duration::from_secs(
                std::env::var("NAS_MEDIA_TIMEOUT").ok().and_then(|v| v.parse().ok()).unwrap_or(120).clamp(1, 600),
            ),
            // The interactive document API already supports videos up to 8 GiB.
            input_max: std::env::var("NAS_MEDIA_INPUT_MAX_BYTES")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(8 * 1024 * 1024 * 1024u64)
                .clamp(1024, 8 * 1024 * 1024 * 1024),
            #[cfg(test)]
            sandbox: true,
        }
    }
}

fn remaining(deadline: Instant) -> Result<Duration> {
    deadline.checked_duration_since(Instant::now()).filter(|v| !v.is_zero()).context("render-timeout")
}

fn same_source(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    right.is_file()
        && !right.file_type().is_symlink()
        && left.dev() == right.dev()
        && left.ino() == right.ino()
        && left.len() == right.len()
        && left.mtime() == right.mtime()
        && left.mtime_nsec() == right.mtime_nsec()
        && left.ctime() == right.ctime()
        && left.ctime_nsec() == right.ctime_nsec()
}

/// What the converter reads. A picture is copied first. Of a video, which can have many gigabytes, it
/// gets the file itself, opened for reading only: it reads the few parts it needs, and its sandbox
/// lets it neither open the file again nor change its mode, times or attributes.
enum MediaInput {
    Copy(PathBuf),
    Video { file: File, before: fs::Metadata, live: Option<PathBuf> },
}
impl MediaInput {
    fn unchanged(&self) -> Result<()> {
        if let Self::Video { file, before, live } = self {
            if !same_source(before, &file.metadata()?)
                || live
                    .as_ref()
                    .is_some_and(|path| fs::symlink_metadata(path).map_or(true, |meta| !same_source(before, &meta)))
            {
                bail!("media-source-changed");
            }
        }
        Ok(())
    }
}

pub(crate) fn open_media_input(source: &Path) -> Result<File> {
    Ok(fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(source)?)
}

fn media_input(
    file: File,
    ext: &str,
    live: Option<&Path>,
    workspace: &Path,
    max: u64,
    deadline: Instant,
) -> Result<MediaInput> {
    if !is_video(ext) {
        return Ok(MediaInput::Copy(stage_open_media_input(file, ext, live, workspace, max, deadline)?));
    }
    let before = file.metadata()?;
    if !before.is_file() || before.len() == 0 || before.len() > max {
        bail!("invalid-media");
    }
    Ok(MediaInput::Video { file, before, live: live.map(Path::to_path_buf) })
}

fn stage_open_media_input(
    mut input: File,
    ext: &str,
    live_source: Option<&Path>,
    workspace: &Path,
    max: u64,
    deadline: Instant,
) -> Result<PathBuf> {
    if !makes_thumbnail(ext) {
        bail!("unsupported-media");
    }
    let before = input.metadata()?;
    if !before.is_file() || before.len() == 0 || before.len() > max {
        bail!("invalid-media");
    }
    input.seek(SeekFrom::Start(0))?;
    let staged = workspace.join(format!("input.{ext}"));
    let mut output = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&staged)?;
    remaining(deadline)?;
    // Reflink when supported avoids copying multi-GiB videos. The fallback is a
    // bounded private copy, never a hardlink to the live mutable inode.
    #[cfg(target_os = "linux")]
    let cloned = unsafe { libc::ioctl(output.as_raw_fd(), 0x4004_9409 as _, input.as_raw_fd()) } == 0;
    #[cfg(not(target_os = "linux"))]
    let cloned = false;
    if !cloned {
        output.set_len(0)?;
        let mut copied = 0u64;
        let mut buffer = vec![0u8; files::STREAM_CHUNK_BYTES];
        loop {
            remaining(deadline)?;
            let n = input.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            copied = copied.checked_add(n as u64).context("invalid-media")?;
            if copied > before.len() || copied > max {
                bail!("media-source-changed");
            }
            output.write_all(&buffer[..n])?;
        }
        if copied != before.len() {
            bail!("media-source-changed");
        }
    }
    output.flush()?;
    if !same_source(&before, &input.metadata()?)
        || live_source
            .is_some_and(|source| fs::symlink_metadata(source).map_or(true, |meta| !same_source(&before, &meta)))
        || output.metadata()?.len() != before.len()
    {
        bail!("media-source-changed");
    }
    output.set_permissions(fs::Permissions::from_mode(0o400))?;
    Ok(staged)
}

fn checked_jpeg(path: &Path, max: u64) -> Result<()> {
    let mut file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() < 4 || meta.len() > max || meta.nlink() != 1 {
        bail!("thumbnail-failed");
    }
    let mut prefix = [0u8; 3];
    file.read_exact(&mut prefix)?;
    if prefix != [0xff, 0xd8, 0xff] {
        bail!("thumbnail-failed");
    }
    Ok(())
}

pub fn build_thumbnail(source: &Path, target: &Path, edge: u32) -> Result<()> {
    #[cfg(not(test))]
    crate::renderer_sandbox::require()?;
    build_thumbnail_with_options(source, target, edge, &ThumbnailOptions::from_environment())
}

/// Public derivatives receive the already scanned private inode. The renderer
/// creates its private working input from this FD, without reopening a live name.
pub fn build_thumbnail_from_open_file(source: File, file_suffix: &str, target: &Path, edge: u32) -> Result<()> {
    #[cfg(not(test))]
    crate::renderer_sandbox::require()?;
    let options = ThumbnailOptions::from_environment();
    let deadline = Instant::now().checked_add(options.timeout).context("render-timeout")?;
    let workspace = tempfile::Builder::new()
        .prefix(".shnas-media-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(target.parent().context("thumbnail-failed")?)?;
    let workspace_path = fs::canonicalize(workspace.path())?;
    let input = media_input(source, file_suffix, None, &workspace_path, options.input_max, deadline)?;
    render_staged_thumbnail(input, file_suffix, &workspace_path, target, edge, &options, deadline)
}

fn build_thumbnail_with_options(source: &Path, target: &Path, edge: u32, options: &ThumbnailOptions) -> Result<()> {
    let deadline = Instant::now().checked_add(options.timeout).context("render-timeout")?;
    let parent = target.parent().context("thumbnail-failed")?;
    let workspace = tempfile::Builder::new()
        .prefix(".shnas-media-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)?;
    let workspace_path = fs::canonicalize(workspace.path())?;
    let ext = suffix(source);
    let file = open_media_input(source)?;
    let input = media_input(file, &ext, Some(source), &workspace_path, options.input_max, deadline)?;
    render_staged_thumbnail(input, &ext, &workspace_path, target, edge, options, deadline)
}

/// What a film is made of, so that the page can say why a browser does not play it.
pub fn video_info(file: File, ext: &str) -> Result<Value> {
    if !is_video(ext) {
        bail!("unsupported-media");
    }
    let mut command = Command::new("ffprobe");
    command.args(["-hide_banner", "-v", "error", "-max_alloc", "268435456", "-protocol_whitelist", "fd"]);
    let demuxer = demuxer(ext).context("unsupported-media")?;
    command.args(["-f", demuxer]);
    if demuxer == "mov" {
        command.args(["-enable_drefs", "0", "-use_absolute_path", "0"]);
    }
    command.args([
        "-show_entries",
        "stream=codec_type,codec_name,profile,width,height:stream_disposition=attached_pic:format=duration",
        "-of",
        "json",
        "-i",
        "fd:",
    ]);
    // Nothing is written there; the sandbox asks for a place of its own.
    let workspace = crate::renderer_sandbox::private_workspace()?;
    let workspace_path = fs::canonicalize(workspace.path())?;
    let work = workspace_path.join("work");
    fs::create_dir(&work)?;
    command.current_dir(&work);
    #[cfg(not(test))]
    {
        crate::renderer_sandbox::require()?;
        render_process::isolate_blocking_command(&mut command, &workspace_path);
    }
    let output = render_process::run_blocking_from(command, Some(file), Duration::from_secs(10), 256 * 1024)?;
    if !output.status.success() {
        bail!(if output.status.code().is_none() { "render-timeout" } else { "media-unreadable" });
    }
    let found: Value = serde_json::from_slice(&output.stdout).context("media-unreadable")?;
    Ok(streams(&found))
}

/// Of the answer of ffprobe only what the page needs, in short and plain values.
fn streams(found: &Value) -> Value {
    let word = |stream: &Value, name: &str| {
        let text = stream[name].as_str().unwrap_or_default();
        text.chars().filter(|c| c.is_ascii_alphanumeric() || " _.:-".contains(*c)).take(40).collect::<String>()
    };
    let all = found["streams"].as_array().map(Vec::as_slice).unwrap_or_default();
    let of = |kind: &'static str| {
        all.iter()
            .filter(move |stream| stream["codec_type"] == kind && stream["disposition"]["attached_pic"] != 1)
            .take(32)
    };
    json!({
        "v": 1,
        "seconds": found["format"]["duration"].as_str().and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite()),
        "video": of("video").next().map(|stream| json!({
            "codec": word(stream, "codec_name"),
            "profile": word(stream, "profile"),
            "width": stream["width"].as_u64(),
            "height": stream["height"].as_u64(),
        })),
        "audio": of("audio").map(|stream| word(stream, "codec_name")).collect::<Vec<_>>(),
    })
}

/// Why a converter made nothing. One that was ended from outside, by the kernel for want of memory or
/// by its time limit, says little about the file.
fn converter_failure(output: &std::process::Output) -> anyhow::Error {
    if String::from_utf8_lossy(&output.stderr).contains("No space left on device") {
        anyhow::anyhow!("preview-cache-full")
    } else if !output.status.success() && output.status.code().is_none() {
        anyhow::anyhow!("render-timeout")
    } else {
        anyhow::anyhow!("thumbnail-failed")
    }
}

fn render_staged_thumbnail(
    mut input: MediaInput,
    ext: &str,
    workspace_path: &Path,
    target: &Path,
    edge: u32,
    options: &ThumbnailOptions,
    deadline: Instant,
) -> Result<()> {
    let input_tree = workspace_path;
    let work = input_tree.join("work");
    fs::create_dir(&work)?;
    let workspace_path = work.as_path();
    #[cfg(not(test))]
    let isolate = true;
    #[cfg(test)]
    let isolate = options.sandbox;
    let staged = workspace_path.join("thumbnail.jpg");
    if let MediaInput::Copy(source) = &input
        && matches!(ext, "heic" | "heif")
    {
        let decoded = workspace_path.join("decoded.jpg");
        let mut cmd = Command::new(&options.heif);
        cmd.current_dir(&workspace_path).args(["--quiet", "-q", "90"]).arg(source).arg(&decoded);
        if isolate {
            render_process::isolate_blocking_command(&mut cmd, input_tree);
        }
        let output = render_process::run_blocking(cmd, remaining(deadline)?, render_process::DIAGNOSTIC_STDOUT)?;
        if !output.status.success() {
            return Err(converter_failure(&output));
        }
        checked_jpeg(&decoded, 256 * 1024 * 1024)?;
        fs::set_permissions(&decoded, fs::Permissions::from_mode(0o400))?;
        input = MediaInput::Copy(decoded);
    }
    let demuxer = demuxer(ext).context("unsupported-media")?;
    let edge = edge.clamp(64, 2048);
    let scale = format!("scale='min({edge},iw)':-2:flags=bilinear");
    let threads = render_process::threads().to_string();
    let mut failure = None;
    for seek in if is_video(ext) { &[true, false][..] } else { &[false][..] } {
        let _ = fs::remove_file(&staged);
        let mut cmd = Command::new(&options.ffmpeg);
        if isolate {
            render_process::isolate_blocking_command(&mut cmd, input_tree);
        }
        cmd.current_dir(&workspace_path).args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-y",
            "-max_alloc",
            "268435456",
            "-threads",
            &threads,
            "-filter_threads",
            &threads,
            "-filter_complex_threads",
            &threads,
            "-protocol_whitelist",
            if is_video(ext) { "fd" } else { "file,pipe" },
            "-f",
            demuxer,
        ]);
        if demuxer == "image2" {
            cmd.args(["-pattern_type", "none"]);
        }
        if demuxer == "mov" {
            cmd.args(["-enable_drefs", "0", "-use_absolute_path", "0"]);
        }
        if *seek {
            cmd.args(["-ss", "1"]);
        }
        let stdin = match &input {
            MediaInput::Copy(path) => {
                cmd.arg("-i").arg(path);
                None
            }
            MediaInput::Video { file, .. } => {
                cmd.args(["-i", "fd:"]);
                // Both share one position, which the attempt before this one has moved.
                let mut again = file.try_clone()?;
                again.seek(SeekFrom::Start(0))?;
                Some(again)
            }
        };
        cmd.args(["-threads", &threads, "-vf", &scale, "-frames:v", "1", "-q:v", "5", "-an"]).arg(&staged);
        let output =
            render_process::run_blocking_from(cmd, stdin, remaining(deadline)?, render_process::DIAGNOSTIC_STDOUT)?;
        if output.status.success() && checked_jpeg(&staged, 32 * 1024 * 1024).is_ok() {
            failure = None;
            break;
        }
        failure = Some(converter_failure(&output));
    }
    if let Some(failure) = failure {
        return Err(failure);
    }
    input.unchanged()?;
    fs::set_permissions(&staged, fs::Permissions::from_mode(0o640))?;
    fs::rename(&staged, target)?;
    Ok(())
}
pub fn run_derivative_payload(config: &Config, payload: &Value) -> Result<String> {
    let required = [
        "v",
        "submitter_id",
        "scope",
        "source",
        "derivative_id",
        "artifact",
        "preset",
        "source_bytes",
        "source_sha256",
    ];
    if payload.get("v").and_then(Value::as_i64) != Some(1) || required.iter().any(|k| payload.get(k).is_none()) {
        bail!("invalid-media-job")
    };
    let owner = payload["submitter_id"].as_str().context("invalid-media-job")?;
    let scope = payload["scope"].as_str().context("invalid-media-job")?;
    let id = payload["derivative_id"].as_str().context("invalid-media-job")?;
    let user = load_user(config, owner)?;
    let (source, relative) = derivative_source(config, &user, scope, payload)?;
    let pinned = if user.guest {
        Some(crate::public_files::open(config, &content_identity::namespace(&user.id, scope), &relative)?)
    } else {
        None
    };
    let (size, digest) = if let Some(artifact) = pinned.as_ref() {
        (artifact.size, artifact.digest.clone())
    } else {
        let identity =
            content_identity::get_or_hash(config, &content_identity::namespace(&user.id, scope), &relative, &source)?;
        (identity.size, identity.sha256)
    };
    if payload["source_bytes"].as_u64() != Some(size) || payload["source_sha256"].as_str() != Some(&digest) {
        bail!("media-source-changed")
    };
    let target = artifact_path(config, &user, scope, id)?;
    let expected = target.strip_prefix(artifact_root(config)?)?.to_string_lossy().into_owned();
    if payload["artifact"].as_str() != Some(&expected) {
        bail!("media-artifact-not-canonical")
    };
    if let Some(artifact) = pinned {
        build_thumbnail_from_open_file(artifact.file, &suffix(&source), &target, 320)?
    } else {
        build_thumbnail(&source, &target, 320)?
    };
    Ok(id.to_owned())
}

#[cfg(test)]
mod authorization_tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, Config, SessionUser, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let config = Config::test(temp.path());
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('media-user','media-user','user','fixture',10485760,'active',1)",[]).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='media'", []).unwrap();
        drop(conn);
        let user = crate::public_files::principal(&config, "media-user", Some(0)).unwrap();
        let root = auth::scope_root(&config, &user, "home").unwrap();
        fs::create_dir_all(&root).unwrap();
        (temp, config, user, root)
    }

    #[test]
    fn reserved_media_sources_are_rejected_at_index_queue_and_worker_boundaries() {
        let (_temp, config, user, root) = fixture();
        for name in paths::RESERVED_SCOPE_COMPONENTS {
            fs::create_dir_all(root.join(name)).unwrap();
            let path = format!("{name}/photo.jpg");
            let source = root.join(&path);
            fs::write(&source, [0xff, 0xd8, 0xff, 0xd9]).unwrap();
            assert_eq!(index(&config, &user, "home", &root, &source).unwrap_err().to_string(), "reserved-path");
            assert_eq!(
                queue_derivative(&config, &user, "home", &root, &path, "thumbnail").unwrap_err().to_string(),
                "reserved-path"
            );
            let payload = json!({"v":1,"submitter_id":user.id,"scope":"home","source":source.strip_prefix(&config.root).unwrap().to_str().unwrap(),"derivative_id":"a".repeat(64),"artifact":"unused.jpg","preset":"thumbnail","source_bytes":4,"source_sha256":"a".repeat(64)});
            assert_eq!(run_derivative_payload(&config, &payload).unwrap_err().to_string(), "reserved-path");
        }
        fs::create_dir_all(root.join("project/.uploads")).unwrap();
        for path in [".photo.jpg", "project/.uploads/photo.jpg"] {
            let source = root.join(path);
            fs::write(&source, [0xff, 0xd8, 0xff, 0xd9]).unwrap();
            assert!(index(&config, &user, "home", &root, &source).is_ok());
            assert!(queue_derivative(&config, &user, "home", &root, path, "thumbnail").is_ok());
        }
    }

    #[test]
    fn cached_media_artifact_rechecks_current_scope_and_reserved_source() {
        let (_temp, config, user, root) = fixture();
        let path = "photo.jpg";
        fs::write(root.join(path), [0xff, 0xd8, 0xff, 0xd9]).unwrap();
        let (asset_id, _) = index(&config, &user, "home", &root, &root.join(path)).unwrap();
        let id = queue_derivative(&config, &user, "home", &root, path, "thumbnail").unwrap();
        let artifact = artifact_path(&config, &user, "home", &id).unwrap();
        fs::write(&artifact, b"private cached derivative").unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute(
            "UPDATE core_jobs SET state='succeeded',result=? WHERE id=?",
            params![json!({"state":"succeeded","derivative_id":id}).to_string(), id],
        )
        .unwrap();
        drop(conn);
        assert_eq!(derivative_artifact(&config, &user, &id).unwrap(), artifact);
        db::open(&config.db)
            .unwrap()
            .execute("UPDATE users SET session_epoch=session_epoch+1 WHERE id=?", params![user.id])
            .unwrap();
        assert_eq!(derivative_artifact(&config, &user, &id).unwrap_err().to_string(), "forbidden");
        let current = crate::public_files::principal(&config, &user.id, Some(1)).unwrap();
        assert_eq!(derivative_artifact(&config, &current, &id).unwrap(), artifact);
        fs::create_dir_all(root.join(".uploads")).unwrap();
        fs::write(root.join(".uploads/photo.jpg"), [0xff, 0xd8, 0xff, 0xd9]).unwrap();
        db::open(&config.db)
            .unwrap()
            .execute(
                "UPDATE core_jobs SET payload=json_set(payload,'$.source',?) WHERE id=?",
                params![format!("homes/{}/.uploads/photo.jpg", user.id), id],
            )
            .unwrap();
        assert_eq!(derivative_artifact(&config, &current, &id).unwrap_err().to_string(), "reserved-path");
        assert_eq!(fs::read(artifact).unwrap(), b"private cached derivative");
        db::open(&config.db).unwrap().execute("INSERT INTO media_assets(id,owner_id,scope,path,kind,size,modified,created,content_sha256,captured_at,mime) SELECT 'legacy-reserved',owner_id,scope,'.uploads/photo.jpg',kind,size,modified,created+1,content_sha256,captured_at,mime FROM media_assets WHERE id=?",params![asset_id]).unwrap();
        let (hidden, next) = gallery(&config, &current, "home", "", 1, "", None, Only::default()).unwrap();
        assert!(hidden.is_empty());
        assert_eq!(next.as_deref(), Some("legacy-reserved"));
        let (visible, next) =
            gallery(&config, &current, "home", "", 1, next.as_deref().unwrap(), None, Only::default()).unwrap();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0]["id"], asset_id);
        assert!(next.is_none());
    }
}

#[cfg(test)]
mod gallery_tests {
    use super::*;

    #[test]
    fn gallery_keeps_to_the_open_folder_and_shows_shared_files_to_everyone() {
        let tmp = tempfile::tempdir().unwrap();
        let config = Config::test(tmp.path());
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        for id in ["ann", "bob"] {
            conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?1,?1,'user','x',0,'active',0)",params![id]).unwrap();
            fs::create_dir_all(config.root.join("homes").join(id)).unwrap();
        }
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='media'", []).unwrap();
        fs::create_dir_all(config.root.join("shared/trip")).unwrap();
        fs::create_dir_all(config.root.join("homes/ann/trip%")).unwrap();
        let add = |id: &str, owner: &str, scope: &str, path: &str, at: i64| {
            conn.execute("INSERT INTO media_assets(id,owner_id,scope,path,kind,size,modified,created) VALUES(?,?,?,?,'photo',1,0,?)",params![id,owner,scope,path,at]).unwrap();
        };
        add("a1", "ann", "home", "top.jpg", 1);
        add("a2", "ann", "home", "trip%/one.jpg", 2);
        add("a3", "ann", "home", "tripod/two.jpg", 3);
        add("a4", "ann", "home", "trip%/deep/three.jpg", 4);
        add("s1", "ann", "shared", "trip/x.jpg", 5);
        add("s2", "bob", "shared", "y.jpg", 6);
        let ann = load_user(&config, "ann").unwrap();
        let bob = load_user(&config, "bob").unwrap();
        let ids = |user: &SessionUser, scope: &str, path: &str| {
            gallery(&config, user, scope, path, 50, "", None, Only::default())
                .unwrap()
                .0
                .iter()
                .map(|row| row["id"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&ann, "home", ""), ["a4", "a3", "a2", "a1"]);
        assert_eq!(ids(&ann, "home", "trip%"), ["a4", "a2"]);
        assert!(ids(&bob, "home", "").is_empty());
        assert_eq!(ids(&ann, "shared", ""), ["s2", "s1"]);
        assert_eq!(ids(&bob, "shared", "trip"), ["s1"]);
        // Pages of a folder follow on from each other, and never from a file outside it.
        let (first, next) = gallery(&config, &ann, "home", "trip%", 1, "", None, Only::default()).unwrap();
        assert_eq!(first[0]["id"], "a4");
        let (second, end) =
            gallery(&config, &ann, "home", "trip%", 1, next.as_deref().unwrap(), None, Only::default()).unwrap();
        assert_eq!(second[0]["id"], "a2");
        assert!(end.is_none());
        assert!(gallery(&config, &ann, "home", "trip%", 1, "a1", None, Only::default()).is_err());
        assert!(gallery(&config, &ann, "home", "../bob", 1, "", None, Only::default()).is_err());
        assert!(asset(&config, &bob, "s1").is_ok());
        assert_eq!(asset(&config, &bob, "a1").unwrap_err().to_string(), "not-found");
    }
}

#[cfg(test)]
mod converter_tests {
    use super::*;

    fn fixture_tool(directory: &Path, script: &str) -> String {
        let executable = directory.join("converter.sh");
        fs::write(&executable, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        executable.to_str().unwrap().to_owned()
    }

    fn options(tool: &str, duration: Duration) -> ThumbnailOptions {
        ThumbnailOptions { ffmpeg: tool.into(), heif: tool.into(), timeout: duration, input_max: 1024, sandbox: false }
    }

    #[test]
    fn a_converter_ended_from_outside_says_nothing_about_the_file() {
        let directory = tempfile::tempdir().unwrap();
        let (source, target) = (directory.path().join("film.mkv"), directory.path().join("target.jpg"));
        fs::write(&source, b"a film").unwrap();
        for (script, expected) in [
            ("exit 1", "thumbnail-failed"),
            ("kill -9 $$", "render-timeout"),
            ("echo 'thumbnail.jpg: No space left on device' >&2; exit 1", "preview-cache-full"),
        ] {
            let tool = fixture_tool(directory.path(), script);
            let error = build_thumbnail_with_options(&source, &target, 320, &options(&tool, Duration::from_secs(5)));
            assert_eq!(error.unwrap_err().to_string(), expected, "{script}");
        }
    }

    fn staged(source: &Path, workspace: &Path) -> Result<PathBuf> {
        let deadline = Instant::now() + Duration::from_secs(2);
        stage_open_media_input(open_media_input(source)?, &suffix(source), Some(source), workspace, 1024, deadline)
    }

    #[test]
    fn a_video_is_read_where_it_is_and_must_stay_the_same() {
        let directory = tempfile::tempdir().unwrap();
        let (source, target) = (directory.path().join("film.mkv"), directory.path().join("target.jpg"));
        fs::write(&source, b"many gigabytes").unwrap();
        // The first attempt reads everything and fails, the second begins at the start again.
        let tool = fixture_tool(
            directory.path(),
            "for output do :; done; case \"$*\" in *'-ss 1'*) cat >/dev/null; exit 1;; esac\n[ \"$(cat)\" = 'many gigabytes' ] && [ \"$(ls ..)\" = work ] && printf '\\377\\330\\377\\331' >\"$output\"",
        );
        build_thumbnail_with_options(&source, &target, 320, &options(&tool, Duration::from_secs(5))).unwrap();
        assert_eq!(fs::read(&target).unwrap(), [0xff, 0xd8, 0xff, 0xd9]);
        fs::remove_file(&target).unwrap();
        let film = source.to_str().unwrap();
        let tool = fixture_tool(
            directory.path(),
            &format!("for output do :; done; echo more >>'{film}'; printf '\\377\\330\\377\\331' >\"$output\""),
        );
        let error = build_thumbnail_with_options(&source, &target, 320, &options(&tool, Duration::from_secs(5)));
        assert_eq!(error.unwrap_err().to_string(), "media-source-changed");
        assert!(!target.exists());
    }

    #[test]
    fn staged_input_is_independent_and_read_only() {
        let directory = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir_in(directory.path()).unwrap();
        let source = directory.path().join("source.jpg");
        fs::write(&source, b"original bytes").unwrap();
        let staged = staged(&source, workspace.path()).unwrap();
        fs::write(&source, b"changed bytes!").unwrap();
        assert_eq!(fs::read(&staged).unwrap(), b"original bytes");
        assert_eq!(staged.metadata().unwrap().permissions().mode() & 0o777, 0o400);
        assert_ne!(source.metadata().unwrap().ino(), staged.metadata().unwrap().ino());
    }

    #[test]
    fn public_renderer_stages_from_its_retained_descriptor_after_path_replacement() {
        let directory = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir_in(directory.path()).unwrap();
        let source = directory.path().join("original.jpg");
        fs::write(&source, b"scanned bytes").unwrap();
        let retained = File::open(&source).unwrap();
        fs::rename(&source, directory.path().join("retained.jpg")).unwrap();
        fs::write(&source, b"changed bytes").unwrap();
        let staged = stage_open_media_input(
            retained,
            "jpg",
            None,
            workspace.path(),
            1024,
            Instant::now() + Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(fs::read(staged).unwrap(), b"scanned bytes");
    }

    #[test]
    fn symlink_and_fifo_inputs_are_rejected_without_waiting() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source.jpg");
        fs::write(&source, b"private").unwrap();
        let link = directory.path().join("link.jpg");
        std::os::unix::fs::symlink(&source, &link).unwrap();
        let workspace = tempfile::tempdir_in(directory.path()).unwrap();
        assert!(staged(&link, workspace.path()).is_err());
        let fifo = directory.path().join("pipe.jpg");
        let path = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        assert!(staged(&fifo, workspace.path()).is_err());
    }

    #[test]
    fn timeout_kills_converter_helpers_and_preserves_existing_thumbnail() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source.jpg");
        let target = directory.path().join("target.jpg");
        let late = directory.path().join("late");
        fs::write(&source, b"synthetic input").unwrap();
        fs::write(&target, b"previous derivative").unwrap();
        let quoted = format!("'{}'", late.display().to_string().replace('\'', "'\\''"));
        let tool = fixture_tool(directory.path(), &format!("(sleep 0.4; printf escaped >{quoted}) & wait"));
        let error = build_thumbnail_with_options(&source, &target, 320, &options(&tool, Duration::from_millis(100)))
            .unwrap_err();
        assert!(error.to_string().contains("render-timeout"));
        std::thread::sleep(Duration::from_millis(550));
        assert!(!late.exists());
        assert_eq!(fs::read(&target).unwrap(), b"previous derivative");
        assert!(
            !fs::read_dir(directory.path()).unwrap().any(|entry| entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".shnas-media-"))
        );
    }

    #[test]
    fn non_jpeg_converter_output_is_not_published() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source.jpg");
        let target = directory.path().join("target.jpg");
        fs::write(&source, b"synthetic input").unwrap();
        let tool =
            fixture_tool(directory.path(), "for output do :; done; printf '<html>not an image</html>' >\"$output\"");
        assert!(build_thumbnail_with_options(&source, &target, 320, &options(&tool, Duration::from_secs(2))).is_err());
        assert!(!target.exists());
    }

    #[test]
    fn successful_job_publishes_only_derivative_and_cleans_workspace() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source.jpg");
        let target = directory.path().join("target.jpg");
        fs::write(&source, b"synthetic input").unwrap();
        let tool = fixture_tool(directory.path(), "for output do :; done; printf '\\377\\330\\377\\331' >\"$output\"");
        build_thumbnail_with_options(&source, &target, 320, &options(&tool, Duration::from_secs(2))).unwrap();
        assert_eq!(fs::read(&target).unwrap(), [0xff, 0xd8, 0xff, 0xd9]);
        assert_eq!(target.metadata().unwrap().permissions().mode() & 0o777, 0o640);
        assert!(
            !fs::read_dir(directory.path()).unwrap().any(|entry| entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".shnas-media-"))
        );
    }

    #[test]
    fn what_ffprobe_says_is_passed_on_in_plain_words() {
        let found = json!({"streams": [
            {"codec_type": "video", "codec_name": "mjpeg", "width": 9, "height": 9, "disposition": {"attached_pic": 1}},
            {"codec_type": "video", "codec_name": "hevc", "profile": "Main 10", "width": 3840, "height": 2160},
            {"codec_type": "audio", "codec_name": "dts<b>"},
            {"codec_type": "audio", "codec_name": "aac"},
            {"codec_type": "subtitle", "codec_name": "subrip"}], "format": {"duration": "12.5"}});
        assert_eq!(
            streams(&found),
            json!({"v": 1, "seconds": 12.5, "video": {"codec": "hevc", "profile": "Main 10", "width": 3840, "height": 2160}, "audio": ["dtsb", "aac"]})
        );
        assert_eq!(streams(&json!({})), json!({"v": 1, "seconds": null, "video": null, "audio": []}));
    }

    #[test]
    #[ignore = "requires actual ffmpeg and ffprobe; run explicitly in the media fixture environment"]
    fn real_ffmpeg_still_and_short_video_preserve_the_thumbnail_contract() {
        let directory = tempfile::tempdir().unwrap();
        let options = ThumbnailOptions {
            ffmpeg: "ffmpeg".into(),
            heif: "heif-convert".into(),
            timeout: Duration::from_secs(10),
            input_max: 4 * 1024 * 1024,
            sandbox: true,
        };
        for extension in ["png", "mp4", "mkv", "avi"] {
            let source = directory.path().join(format!("source.{extension}"));
            let target = directory.path().join(format!("thumbnail-{extension}.jpg"));
            let mut fixture = Command::new("ffmpeg");
            fixture.args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-nostdin",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=96x64:r=5",
                "-frames:v",
                "1",
                "-threads",
                "1",
            ]);
            if extension != "png" {
                fixture.args(["-c:v", "mpeg4"]);
            }
            fixture.arg(&source);
            let created = render_process::run_blocking(fixture, Duration::from_secs(10), 1024).unwrap();
            assert!(created.status.success(), "fixture {extension}: {}", String::from_utf8_lossy(&created.stderr));
            // The one-frame videos end before the one-second initial seek.
            // Their successful thumbnail exercises the bounded zero-seek retry.
            build_thumbnail_with_options(&source, &target, 320, &options).unwrap();
            let mut probe = Command::new("ffprobe");
            probe
                .args([
                    "-v",
                    "error",
                    "-select_streams",
                    "v:0",
                    "-show_entries",
                    "stream=codec_name,width,height",
                    "-of",
                    "json",
                ])
                .arg(&target);
            let inspected = render_process::run_blocking(probe, Duration::from_secs(5), 4096).unwrap();
            assert!(inspected.status.success());
            let metadata: Value = serde_json::from_slice(&inspected.stdout).unwrap();
            assert_eq!(metadata["streams"][0]["codec_name"], "mjpeg");
            assert_eq!(metadata["streams"][0]["width"], 96);
            assert_eq!(metadata["streams"][0]["height"], 64);
        }
        assert!(
            !fs::read_dir(directory.path()).unwrap().any(|entry| entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".shnas-media-"))
        );
    }
}
