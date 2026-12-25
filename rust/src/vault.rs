use crate::{
    auth::{self, SessionUser},
    config::Config,
    db, mutations, security,
};
use anyhow::{Context, Result, bail};
use axum::{
    body::Body,
    http::{HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use futures_util::StreamExt;
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, Write},
    os::fd::AsRawFd,
    os::unix::fs::{FileExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio_util::io::ReaderStream;

pub const VAULT_UPLOAD_PROTOCOL: u64 = 1;
pub const VAULT_CHUNK_MIN: u64 = 1024 * 1024;
pub const VAULT_CHUNK_MAX: u64 = 32 * 1024 * 1024;
pub const VAULT_PART_OVERHEAD: u64 = 28;
const CHUNK_OVERHEAD: u64 = VAULT_PART_OVERHEAD;
const MIN_ITER: i64 = 600_000;
const MAX_ITER: i64 = 1_000_000;
const MAX_META: usize = 8192;
const THUMB_MAX: u64 = 4 * 1024 * 1024;
const THUMB_ATTEMPT_VERSION: u32 = 2;
const THUMB_ATTEMPT_RETRY_SECONDS: i64 = 24 * 60 * 60;
const VAULT_METADATA_BATCH_MAX: usize = 1024;
/// How long an upload waits for its next part. Long enough for a phone that slept through the night;
/// a client that disappeared without saying so keeps its reserved space no longer than this.
pub const UPLOAD_TTL_SECONDS: i64 = 12 * 60 * 60;

fn audit(conn: &Connection, user: &str, action: &str, path: &str, detail: Value) -> Result<()> {
    conn.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,?,?,?,?)",
        params![user, action, path, serde_json::to_string(&detail).unwrap_or_default(), auth::now()],
    )?;
    Ok(())
}
fn b64(v: &[u8]) -> String {
    B64.encode(v)
}
fn unb64(v: Option<&str>, min: usize, max: usize) -> Result<Vec<u8>> {
    let v = v.context("invalid-vault-encoding")?;
    if v.len() > max.max(16) * 2 {
        bail!("invalid-vault-encoding")
    };
    let raw = B64.decode(v.as_bytes()).map_err(|_| anyhow::anyhow!("invalid-vault-encoding"))?;
    if raw.len() < min || raw.len() > max {
        bail!("invalid-vault-encoding")
    };
    Ok(raw)
}
fn valid_owner(id: &str) -> bool {
    id.len() >= 20 && id.len() <= 64 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}
fn valid_item(id: &str) -> bool {
    id.len() >= 20 && id.len() <= 128 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}
fn valid_vault(id: &str) -> bool {
    valid_owner(id)
}
fn owner_root(config: &Config, user: &str, create: bool) -> Result<PathBuf> {
    if !valid_owner(user) {
        bail!("invalid-vault-owner")
    };
    let base = config.root.join(".vaults");
    let target = base.join(user);
    if base.exists() && base.symlink_metadata()?.file_type().is_symlink() {
        bail!("vault-storage-invalid")
    };
    if create {
        fs::create_dir_all(&target)?;
        fs::set_permissions(&base, fs::Permissions::from_mode(0o700))?;
        fs::set_permissions(&target, fs::Permissions::from_mode(0o700))?
    }
    if target.exists() && (target.symlink_metadata()?.file_type().is_symlink() || !target.is_dir()) {
        bail!("vault-storage-invalid")
    };
    Ok(target)
}
fn vault_root(config: &Config, user: &str, vault: &str, create: bool) -> Result<PathBuf> {
    if !valid_vault(vault) {
        bail!("invalid-vault-id")
    };
    let owner = owner_root(config, user, create)?;
    if vault == user {
        return Ok(owner);
    }
    let target = owner.join(vault);
    if create {
        fs::create_dir_all(&target)?;
        fs::set_permissions(&target, fs::Permissions::from_mode(0o700))?
    }
    if target.exists() && (target.symlink_metadata()?.file_type().is_symlink() || !target.is_dir()) {
        bail!("vault-storage-invalid")
    };
    Ok(target)
}
fn parts_root(config: &Config, user: &str, vault: &str, item: &str, create: bool) -> Result<PathBuf> {
    if !valid_item(item) {
        bail!("invalid-vault-item")
    };
    let root = vault_root(config, user, vault, create)?;
    let parts = root.join(".parts").join(item);
    if create {
        fs::create_dir_all(&parts)?;
        fs::set_permissions(parts.parent().unwrap(), fs::Permissions::from_mode(0o700))?;
        fs::set_permissions(&parts, fs::Permissions::from_mode(0o700))?
    }
    if parts.exists() && (parts.symlink_metadata()?.file_type().is_symlink() || !parts.is_dir()) {
        bail!("vault-storage-invalid")
    };
    Ok(parts)
}
fn staging(config: &Config, user: &str, vault: &str, item: &str, create: bool) -> Result<PathBuf> {
    let p = parts_root(config, user, vault, item, create)?.join("payload.bin");
    if p.exists() && p.symlink_metadata()?.file_type().is_symlink() {
        bail!("vault-storage-invalid")
    };
    Ok(p)
}
fn marker(config: &Config, user: &str, vault: &str, item: &str, index: u64, create: bool) -> Result<PathBuf> {
    let p = parts_root(config, user, vault, item, create)?.join(format!("{index}.ok"));
    if p.exists() && p.symlink_metadata()?.file_type().is_symlink() {
        bail!("vault-storage-invalid")
    };
    Ok(p)
}
fn legacy_part(config: &Config, user: &str, vault: &str, item: &str, index: u64, create: bool) -> Result<PathBuf> {
    let p = parts_root(config, user, vault, item, create)?.join(format!("{index}.part"));
    if p.exists() && p.symlink_metadata()?.file_type().is_symlink() {
        bail!("vault-storage-invalid")
    };
    Ok(p)
}
fn storage(config: &Config, user: &str, vault: &str, name: &str) -> Result<PathBuf> {
    let re = Regex::new(r"^[A-Za-z0-9_-]{20,160}\.bin$").unwrap();
    if !re.is_match(name) {
        bail!("invalid-vault-storage")
    };
    let p = vault_root(config, user, vault, false)?.join(name);
    if p.exists() && p.symlink_metadata()?.file_type().is_symlink() {
        bail!("vault-storage-invalid")
    };
    Ok(p)
}
fn thumb(config: &Config, user: &str, vault: &str, item: &str, create: bool) -> Result<PathBuf> {
    if !valid_item(item) {
        bail!("invalid-vault-item")
    };
    let p = vault_root(config, user, vault, create)?.join(format!("{item}.thumb.bin"));
    if p.exists() && p.symlink_metadata()?.file_type().is_symlink() {
        bail!("vault-storage-invalid")
    };
    Ok(p)
}
fn thumb_attempt(config: &Config, user: &str, vault: &str, item: &str, create: bool) -> Result<PathBuf> {
    if !valid_item(item) {
        bail!("invalid-vault-item")
    };
    let p = vault_root(config, user, vault, create)?.join(format!("{item}.thumb.attempted"));
    if p.exists() && p.symlink_metadata()?.file_type().is_symlink() {
        bail!("vault-storage-invalid")
    };
    Ok(p)
}

#[derive(Clone)]
struct ItemRow {
    id: String,
    user_id: String,
    vault_id: String,
    name_nonce: Vec<u8>,
    name_ciphertext: Vec<u8>,
    plaintext: u64,
    chunk: u64,
    count: u64,
    ciphertext: u64,
    storage: String,
    state: String,
    reservation: Option<String>,
    created: i64,
    updated: i64,
    expires: i64,
    thumb: u64,
}
fn read_item(r: &rusqlite::Row<'_>) -> rusqlite::Result<ItemRow> {
    Ok(ItemRow {
        id: r.get("id")?,
        user_id: r.get("user_id")?,
        vault_id: r.get::<_, Option<String>>("vault_id")?.unwrap_or_else(|| r.get("user_id").unwrap_or_default()),
        name_nonce: r.get("name_nonce")?,
        name_ciphertext: r.get("name_ciphertext")?,
        plaintext: r.get::<_, i64>("plaintext_size")?.max(0) as u64,
        chunk: r.get::<_, i64>("chunk_size")?.max(0) as u64,
        count: r.get::<_, i64>("chunk_count")?.max(0) as u64,
        ciphertext: r.get::<_, i64>("ciphertext_size")?.max(0) as u64,
        storage: r.get("storage")?,
        state: r.get("state")?,
        reservation: r.get("reservation_id")?,
        created: r.get("created")?,
        updated: r.get("updated")?,
        expires: r.get("expires")?,
        thumb: r.get::<_, i64>("thumbnail_ciphertext_size")?.max(0) as u64,
    })
}
fn expected(plain: u64, chunk: u64, count: u64, max_upload: u64) -> Result<u64> {
    if plain > max_upload {
        bail!("invalid-vault-size")
    };
    if !(VAULT_CHUNK_MIN..=VAULT_CHUNK_MAX).contains(&chunk) {
        bail!("invalid-vault-chunk-size")
    };
    let n = ((plain + chunk - 1) / chunk).max(1);
    if count != n {
        bail!("invalid-vault-chunk-count")
    };
    Ok((0..count).map(|i| chunk.min(plain.saturating_sub(i * chunk)) + CHUNK_OVERHEAD).sum())
}
fn ensure_upload_reservation(conn: &Connection, row: &ItemRow, total: u64, expires: i64) -> Result<()> {
    let Some(rid) = row.reservation.as_deref() else { return Ok(()) };
    let now = auth::now();
    conn.execute(
        "INSERT OR IGNORE INTO quota_reservations(id,user_id,scope,bytes,created,expires) VALUES(?,?,'home',?,?,?)",
        params![rid, row.user_id, total as i64, now, expires],
    )?;
    conn.execute(
        "UPDATE quota_reservations SET scope='home',bytes=?,expires=? WHERE id=? AND user_id=?",
        params![total as i64, expires, rid, row.user_id],
    )?;
    Ok(())
}
fn part_size(row: &ItemRow, index: u64) -> Result<u64> {
    if index >= row.count {
        bail!("invalid-vault-part")
    };
    Ok(row.chunk.min(row.plaintext.saturating_sub(index * row.chunk)) + CHUNK_OVERHEAD)
}
fn part_offset(row: &ItemRow, index: u64) -> Result<u64> {
    if index >= row.count {
        bail!("invalid-vault-part")
    };
    Ok(index * (row.chunk + CHUNK_OVERHEAD))
}
fn ensure_staging(config: &Config, row: &ItemRow, total: u64) -> Result<PathBuf> {
    let parts = parts_root(config, &row.user_id, &row.vault_id, &row.id, true)?;
    let lock = OpenOptions::new().read(true).write(true).create(true).mode(0o600).open(parts.join(".payload.lock"))?;
    unsafe {
        if libc::flock(lock.as_raw_fd(), libc::LOCK_EX) != 0 {
            return Err(io::Error::last_os_error().into());
        }
    };
    let result = (|| {
        let p = staging(config, &row.user_id, &row.vault_id, &row.id, true)?;
        if !p.exists() {
            let f = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&p)?;
            f.set_len(total)?;
            f.sync_all()?
        }
        let m = p.symlink_metadata()?;
        if m.file_type().is_symlink() || !m.is_file() || m.len() != total {
            bail!("vault-storage-invalid")
        };
        Ok(p)
    })();
    unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_UN) };
    result
}
fn file_hash(p: &Path) -> Result<String> {
    let mut h = Sha256::new();
    let mut f = File::open(p)?;
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}
fn secure_unlink(p: &Path) {
    let Ok(meta) = fs::symlink_metadata(p) else { return };
    if meta.file_type().is_symlink() || !meta.is_file() {
        let _ = fs::remove_file(p);
        return;
    }
    if let Ok(mut f) = OpenOptions::new().write(true).open(p) {
        let mut left = meta.len();
        let zero = vec![0u8; 1024 * 1024];
        while left > 0 {
            let n = left.min(zero.len() as u64) as usize;
            if f.write_all(&zero[..n]).is_err() {
                break;
            }
            left -= n as u64
        }
        let _ = f.sync_all();
        let _ = f.set_len(0);
        let _ = f.sync_all();
    }
    let _ = fs::remove_file(p);
}
fn secure_tree(p: &Path) {
    let Ok(meta) = fs::symlink_metadata(p) else { return };
    if meta.is_dir() && !meta.file_type().is_symlink() {
        if let Ok(it) = fs::read_dir(p) {
            for e in it.filter_map(Result::ok) {
                secure_tree(&e.path())
            }
        }
        let _ = fs::remove_dir(p);
    } else {
        secure_unlink(p)
    }
}
fn removed(p: &Path) -> Result<()> {
    if p.exists() {
        bail!("vault-delete-cleanup-failed")
    };
    Ok(())
}
fn cleanup_item_artifacts(config: &Config, row: &ItemRow) -> Result<()> {
    if let Ok(p) = storage(config, &row.user_id, &row.vault_id, &row.storage) {
        secure_unlink(&p);
        removed(&p)?
    }
    if let Ok(p) = thumb(config, &row.user_id, &row.vault_id, &row.id, false) {
        secure_unlink(&p);
        removed(&p)?
    }
    if let Ok(p) = thumb_attempt(config, &row.user_id, &row.vault_id, &row.id, false) {
        secure_unlink(&p);
        removed(&p)?
    }
    if let Ok(root) = vault_root(config, &row.user_id, &row.vault_id, false) {
        let prefix = format!(".{}.thumb.bin.", row.id);
        if let Ok(entries) = fs::read_dir(&root) {
            for entry in entries.filter_map(Result::ok) {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with(&prefix) && name.ends_with(".tmp") {
                    secure_tree(&entry.path());
                    removed(&entry.path())?
                }
            }
        }
    }
    if let Ok(p) = parts_root(config, &row.user_id, &row.vault_id, &row.id, false) {
        secure_tree(&p);
        removed(&p)?
    }
    Ok(())
}
fn direct_vault_artifact(name: &str) -> bool {
    name == ".parts"
        || name.ends_with(".bin")
        || name.ends_with(".thumb.attempted")
        || (name.starts_with('.') && name.contains(".thumb.bin.") && name.ends_with(".tmp"))
}
fn thumbnail_attempt_recent_bytes(bytes: &[u8], now: i64) -> bool {
    let Ok(value) = std::str::from_utf8(bytes) else { return false };
    let Some((version, created)) = value.trim().split_once(':') else { return false };
    if version != format!("v{THUMB_ATTEMPT_VERSION}") {
        return false;
    }
    let Ok(created) = created.parse::<i64>() else { return false };
    created > 0 && created <= now.saturating_add(300) && now.saturating_sub(created) < THUMB_ATTEMPT_RETRY_SECONDS
}
fn thumbnail_attempt_recent(path: &Path, now: i64) -> bool {
    let Ok(meta) = path.symlink_metadata() else { return false };
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > 128 {
        return false;
    }
    let Ok(bytes) = fs::read(path) else { return false };
    thumbnail_attempt_recent_bytes(&bytes, now)
}
fn claim_thumbnail_marker(path: &Path, now: i64) -> Result<bool> {
    let mut file =
        OpenOptions::new().read(true).write(true).create(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > 128 {
        bail!("vault-storage-invalid")
    }
    unsafe {
        if libc::flock(file.as_raw_fd(), libc::LOCK_EX) != 0 {
            return Err(io::Error::last_os_error().into());
        }
    }
    let result = (|| {
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        if thumbnail_attempt_recent_bytes(&bytes, now) {
            return Ok(false);
        }
        file.set_len(0)?;
        file.seek(io::SeekFrom::Start(0))?;
        file.write_all(format!("v{THUMB_ATTEMPT_VERSION}:{now}\n").as_bytes())?;
        file.sync_all()?;
        Ok(true)
    })();
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
    result
}
fn attempted_items(config: &Config, user: &str, vault: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    let Ok(root) = vault_root(config, user, vault, false) else { return out };
    let Ok(entries) = fs::read_dir(root) else { return out };
    let now = auth::now();
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(id) = name.strip_suffix(".thumb.attempted") else { continue };
        if valid_item(id) && thumbnail_attempt_recent(&entry.path(), now) {
            out.insert(id.to_owned());
        }
    }
    out
}
fn dto(row: &ItemRow, attempted: bool) -> Value {
    json!({"id":row.id,"vault_id":row.vault_id,"name_nonce":b64(&row.name_nonce),"name_ciphertext":b64(&row.name_ciphertext),"plaintext_size":row.plaintext,"chunk_size":row.chunk,"chunk_count":row.count,"ciphertext_size":row.ciphertext,"state":row.state,"created":row.created,"modified":row.updated,"thumbnail":row.thumb>0,"thumbnail_attempted":row.thumb>0||attempted})
}

pub fn listing(config: &Config, user: &SessionUser) -> Result<Value> {
    let conn = db::open_readonly(&config.db)?;
    let mut folder_stmt=conn.prepare("SELECT id,user_id,name,salt,iterations,check_nonce,check_ciphertext,crypto_version,key_nonce,key_ciphertext,created,updated FROM encrypted_vault_folders WHERE user_id=? ORDER BY updated DESC,id DESC")?;
    let folders = folder_stmt
        .query_map(params![user.id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(2)?,
                r.get::<_, Vec<u8>>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, Vec<u8>>(5)?,
                r.get::<_, Vec<u8>>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, Option<Vec<u8>>>(8)?,
                r.get::<_, Option<Vec<u8>>>(9)?,
                r.get::<_, i64>(10)?,
                r.get::<_, i64>(11)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut item_stmt = conn.prepare(
        "SELECT * FROM encrypted_vault_items WHERE user_id=? AND state='complete' ORDER BY updated DESC,id DESC",
    )?;
    let items = item_stmt.query_map(params![user.id], read_item)?.collect::<rusqlite::Result<Vec<_>>>()?;
    // Group once while materializing DTOs. The previous folder-by-folder filter
    // scanned the complete item list for every folder, which became noticeable
    // when an account had many secure folders or hundreds of items.
    let mut grouped: HashMap<String, Vec<Value>> = HashMap::new();
    let mut markers: HashMap<String, HashSet<String>> = HashMap::new();
    for item in &items {
        let attempted = markers
            .entry(item.vault_id.clone())
            .or_insert_with(|| attempted_items(config, &item.user_id, &item.vault_id));
        grouped.entry(item.vault_id.clone()).or_default().push(dto(item, attempted.contains(&item.id)));
    }
    let mut vaults = Vec::new();
    for (id, name, salt, iterations, check_nonce, check_cipher, version, key_nonce, key_cipher, created, updated) in
        folders
    {
        let folder_items = grouped.remove(&id).unwrap_or_default();
        vaults.push(json!({"id":id,"name":name,"salt":b64(&salt),"iterations":iterations,"check_nonce":b64(&check_nonce),"check_ciphertext":b64(&check_cipher),"crypto_version":version,"key_nonce":key_nonce.as_deref().map(b64).unwrap_or_default(),"key_ciphertext":key_cipher.as_deref().map(b64).unwrap_or_default(),"created":created,"updated":updated,"items":folder_items}));
    }
    let mut out = json!({"exists":!vaults.is_empty(),"vaults":vaults,"items":[]});
    if let Some(first) = out["vaults"].as_array().and_then(|a| a.first()).cloned() {
        for key in ["salt", "iterations", "check_nonce", "check_ciphertext", "created", "updated", "items"] {
            out[key] = first[key].clone();
        }
    }
    Ok(out)
}

// The locked home screen only needs folder credentials and an item count. Keep
// the full listing above as the default because native clients and unlocked
// secure-folder operations still require encrypted item metadata.
pub fn listing_summary(config: &Config, user: &SessionUser) -> Result<Value> {
    let conn = db::open_readonly(&config.db)?;
    let mut folder_stmt=conn.prepare("SELECT id,user_id,name,salt,iterations,check_nonce,check_ciphertext,crypto_version,key_nonce,key_ciphertext,created,updated FROM encrypted_vault_folders WHERE user_id=? ORDER BY updated DESC,id DESC")?;
    let folders = folder_stmt
        .query_map(params![user.id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(2)?,
                r.get::<_, Vec<u8>>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, Vec<u8>>(5)?,
                r.get::<_, Vec<u8>>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, Option<Vec<u8>>>(8)?,
                r.get::<_, Option<Vec<u8>>>(9)?,
                r.get::<_, i64>(10)?,
                r.get::<_, i64>(11)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut count_stmt = conn.prepare(
        "SELECT vault_id,COUNT(*) FROM encrypted_vault_items WHERE user_id=? AND state='complete' GROUP BY vault_id",
    )?;
    let counts = count_stmt
        .query_map(params![user.id], |r| {
            Ok((r.get::<_, Option<String>>(0)?.unwrap_or_else(|| user.id.clone()), r.get::<_, i64>(1)?.max(0) as u64))
        })?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    let mut vaults = Vec::with_capacity(folders.len());
    for (id, name, salt, iterations, check_nonce, check_cipher, version, key_nonce, key_cipher, created, updated) in
        folders
    {
        vaults.push(json!({"id":id,"name":name,"salt":b64(&salt),"iterations":iterations,"check_nonce":b64(&check_nonce),"check_ciphertext":b64(&check_cipher),"crypto_version":version,"key_nonce":key_nonce.as_deref().map(b64).unwrap_or_default(),"key_ciphertext":key_cipher.as_deref().map(b64).unwrap_or_default(),"created":created,"updated":updated,"items":[],"item_count":counts.get(&id).copied().unwrap_or(0),"summary":true}));
    }
    let mut out = json!({"exists":!vaults.is_empty(),"vaults":vaults,"items":[],"summary":true});
    if let Some(first) = out["vaults"].as_array().and_then(|a| a.first()).cloned() {
        for key in ["salt", "iterations", "check_nonce", "check_ciphertext", "created", "updated", "items"] {
            out[key] = first[key].clone();
        }
        out["item_count"] = first["item_count"].clone();
    }
    Ok(out)
}

// A secure folder cannot be filtered by the server because the logical name
// and path are encrypted. It can still page the ciphertext metadata in the
// same stable order, allowing the client to paint the first screen before it
// has downloaded and inspected the rest of the folder.
pub fn listing_page(
    config: &Config,
    user: &SessionUser,
    vault_id: &str,
    requested_limit: u64,
    cursor: &str,
) -> Result<Value> {
    if !valid_vault(vault_id) {
        bail!("vault-not-found")
    }
    let limit = requested_limit.clamp(1, 200) as usize;
    let parsed_cursor = if cursor.is_empty() {
        None
    } else {
        let Some((updated, id)) = cursor.split_once(':') else { bail!("invalid-vault-cursor") };
        let updated = updated.parse::<i64>().map_err(|_| anyhow::anyhow!("invalid-vault-cursor"))?;
        if id.is_empty() || id.len() > 128 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            bail!("invalid-vault-cursor")
        }
        Some((updated, id.to_owned()))
    };
    let conn = db::open_readonly(&config.db)?;
    let folder=conn.query_row("SELECT id,user_id,name,salt,iterations,check_nonce,check_ciphertext,crypto_version,key_nonce,key_ciphertext,created,updated FROM encrypted_vault_folders WHERE id=? AND user_id=?",params![vault_id,user.id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(2)?,r.get::<_,Vec<u8>>(3)?,r.get::<_,i64>(4)?,r.get::<_,Vec<u8>>(5)?,r.get::<_,Vec<u8>>(6)?,r.get::<_,i64>(7)?,r.get::<_,Option<Vec<u8>>>(8)?,r.get::<_,Option<Vec<u8>>>(9)?,r.get::<_,i64>(10)?,r.get::<_,i64>(11)?))).optional()?.context("vault-not-found")?;
    let total: i64 = conn.query_row(
        "SELECT COUNT(*) FROM encrypted_vault_items WHERE user_id=? AND vault_id=? AND state='complete'",
        params![user.id, vault_id],
        |r| r.get(0),
    )?;
    let mut rows = if let Some((updated, id)) = parsed_cursor {
        let mut stmt=conn.prepare("SELECT * FROM encrypted_vault_items WHERE user_id=? AND vault_id=? AND state='complete' AND (updated<? OR (updated=? AND id<?)) ORDER BY updated DESC,id DESC LIMIT ?")?;
        stmt.query_map(params![user.id, vault_id, updated, updated, id, (limit + 1) as i64], read_item)?
            .collect::<rusqlite::Result<Vec<_>>>()?
    } else {
        let mut stmt=conn.prepare("SELECT * FROM encrypted_vault_items WHERE user_id=? AND vault_id=? AND state='complete' ORDER BY updated DESC,id DESC LIMIT ?")?;
        stmt.query_map(params![user.id, vault_id, (limit + 1) as i64], read_item)?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let has_more = rows.len() > limit;
    if has_more {
        rows.truncate(limit)
    }
    let next_cursor = if has_more {
        rows.last().map(|row| format!("{}:{}", row.updated, row.id)).unwrap_or_default()
    } else {
        String::new()
    };
    let markers = attempted_items(config, &user.id, vault_id);
    let items = rows.iter().map(|row| dto(row, markers.contains(&row.id))).collect::<Vec<_>>();
    let (id, name, salt, iterations, check_nonce, check_cipher, version, key_nonce, key_cipher, created, updated) =
        folder;
    let folder = json!({"id":id,"name":name,"salt":b64(&salt),"iterations":iterations,"check_nonce":b64(&check_nonce),"check_ciphertext":b64(&check_cipher),"crypto_version":version,"key_nonce":key_nonce.as_deref().map(b64).unwrap_or_default(),"key_ciphertext":key_cipher.as_deref().map(b64).unwrap_or_default(),"created":created,"updated":updated,"items":items,"item_count":total.max(0) as u64,"paged":true});
    Ok(
        json!({"exists":true,"vaults":[folder],"items":[],"paged":true,"next_cursor":next_cursor,"item_count":total.max(0) as u64}),
    )
}

pub fn create_folder(config: &Config, user: &SessionUser, body: &Value) -> Result<Value> {
    let version = body.get("crypto_version").and_then(Value::as_i64).unwrap_or(1);
    if !matches!(version, 1 | 2) {
        bail!("invalid-vault-crypto-version")
    };
    let name = body.get("name").and_then(Value::as_str).unwrap_or("개인 보안 폴더").trim();
    if name.is_empty() || name.len() > 255 || name.contains('/') || name.contains('\\') {
        bail!("invalid-vault-name")
    };
    let salt = unb64(body.get("salt").and_then(Value::as_str), 16, 512)?;
    let nonce = unb64(body.get("check_nonce").and_then(Value::as_str), 12, 12)?;
    let cipher = unb64(body.get("check_ciphertext").and_then(Value::as_str), 16, MAX_META)?;
    let key_nonce =
        if version == 2 { Some(unb64(body.get("key_nonce").and_then(Value::as_str), 12, 12)?) } else { None };
    let key_cipher = if version == 2 {
        Some(unb64(body.get("key_ciphertext").and_then(Value::as_str), 48, MAX_META)?)
    } else {
        None
    };
    if version == 1 && (body.get("key_nonce").is_some() || body.get("key_ciphertext").is_some()) {
        bail!("invalid-vault-dto")
    };
    let iterations = body.get("iterations").and_then(Value::as_i64).context("invalid-vault-iterations")?;
    if !(MIN_ITER..=MAX_ITER).contains(&iterations) {
        bail!("invalid-vault-iterations")
    };
    let id = uuid::Uuid::new_v4().to_string();
    vault_root(config, &user.id, &id, true)?;
    let conn = db::open(&config.db)?;
    if conn.execute("INSERT INTO encrypted_vault_folders(id,user_id,name,salt,iterations,check_nonce,check_ciphertext,crypto_version,key_nonce,key_ciphertext,created,updated) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",params![id,user.id,name,salt,iterations,nonce,cipher,version,key_nonce,key_cipher,auth::now(),auth::now()]).is_err(){secure_tree(&vault_root(config,&user.id,&id,false)?);bail!("vault-name-conflict")};
    audit(&conn, &user.id, "security.vault.created", name, json!({"vault_id":id,"crypto_version":version}))?;
    let mut result = listing(config, user)?;
    result["v"] = json!(1);
    result["id"] = json!(id);
    result["name"] = json!(name);
    Ok(result)
}
pub fn rename_folder(config: &Config, user: &SessionUser, id: &str, body: &Value) -> Result<Value> {
    let name = body.get("name").and_then(Value::as_str).unwrap_or("").trim();
    if name.is_empty() || name.len() > 255 || name.contains('/') || name.contains('\\') {
        bail!("invalid-vault-name")
    };
    let conn = db::open(&config.db)?;
    let now = auth::now();
    let changed = conn.execute(
        "UPDATE encrypted_vault_folders SET name=?,updated=? WHERE id=? AND user_id=?",
        params![name, now, id, user.id],
    );
    match changed {
        Ok(0) => bail!("vault-not-found"),
        Err(_) => bail!("vault-name-conflict"),
        _ => {}
    }
    audit(&conn, &user.id, "security.vault.renamed", name, json!({"vault_id":id}))?;
    Ok(json!({"v":1,"id":id,"name":name,"updated":now}))
}

pub fn create_item(config: &Config, user: &SessionUser, body: &Value) -> Result<Value> {
    let id = body.get("id").and_then(Value::as_str).context("invalid-vault-item-dto")?;
    if !valid_item(id) {
        bail!("invalid-vault-item-dto")
    };
    let conn = db::open(&config.db)?;
    let vault = if let Some(v) = body.get("vault_id").and_then(Value::as_str) {
        v.to_owned()
    } else {
        let mut s = conn.prepare("SELECT id FROM encrypted_vault_folders WHERE user_id=? ORDER BY created,id")?;
        let rows = s.query_map(params![user.id], |r| r.get::<_, String>(0))?.filter_map(Result::ok).collect::<Vec<_>>();
        if rows.len() != 1 {
            bail!("vault-id-required")
        };
        rows[0].clone()
    };
    if conn.query_row(
        "SELECT count(*) FROM encrypted_vault_folders WHERE id=? AND user_id=?",
        params![vault, user.id],
        |r| r.get::<_, i64>(0),
    )? == 0
    {
        bail!("vault-not-found")
    };
    if conn.query_row("SELECT count(*) FROM encrypted_vault_items WHERE id=?", params![id], |r| r.get::<_, i64>(0))? > 0
    {
        bail!("vault-item-conflict")
    };
    drop(conn);
    let nonce = unb64(body.get("name_nonce").and_then(Value::as_str), 12, 12)?;
    let cipher = unb64(body.get("name_ciphertext").and_then(Value::as_str), 16, MAX_META)?;
    let plain = body.get("plaintext_size").and_then(Value::as_u64).context("invalid-vault-size")?;
    let chunk = body.get("chunk_size").and_then(Value::as_u64).context("invalid-vault-chunk-size")?;
    let count = body.get("chunk_count").and_then(Value::as_u64).context("invalid-vault-chunk-count")?;
    let total = expected(plain, chunk, count, config.max_upload)?;
    vault_root(config, &user.id, &vault, true)?;
    let home = auth::scope_write_root(config, user, "home")?;
    let rid = mutations::check_quota(config, Some(&user.id), &home, "home", total)?;
    let now = auth::now();
    let expires = now + UPLOAD_TTL_SECONDS;
    let mut row = ItemRow {
        id: id.to_owned(),
        user_id: user.id.clone(),
        vault_id: vault.clone(),
        name_nonce: nonce.clone(),
        name_ciphertext: cipher.clone(),
        plaintext: plain,
        chunk,
        count,
        ciphertext: 0,
        storage: format!("{id}.bin"),
        state: "uploading".into(),
        reservation: rid.clone(),
        created: now,
        updated: now,
        expires,
        thumb: 0,
    };
    let result = (|| -> Result<()> {
        parts_root(config, &user.id, &vault, id, true)?;
        let conn = db::open(&config.db)?;
        conn.execute("INSERT INTO encrypted_vault_items(id,user_id,vault_id,name_nonce,name_ciphertext,plaintext_size,chunk_size,chunk_count,ciphertext_size,storage,state,reservation_id,created,updated,expires) VALUES(?,?,?,?,?,?,?,?,0,?,'uploading',?,?,?,?)",params![id,user.id,vault,nonce,cipher,plain as i64,chunk as i64,count as i64,row.storage,rid,now,now,expires])?;
        ensure_upload_reservation(&conn, &row, total, expires)?;
        ensure_staging(config, &row, total)?;
        Ok(())
    })();
    if let Err(e) = result {
        mutations::release_quota(config, rid.as_deref());
        secure_tree(&parts_root(config, &user.id, &vault, id, false).unwrap_or_default());
        return Err(e);
    };
    row.ciphertext = total;
    Ok(
        json!({"v":1,"id":id,"vault_id":vault,"state":"uploading","plaintext_size":plain,"chunk_size":chunk,"chunk_count":count,"ciphertext_size":total,"expires":expires}),
    )
}

pub fn upload_status(config: &Config, user: &SessionUser, id: &str) -> Result<Value> {
    let conn = db::open_readonly(&config.db)?;
    let row = conn
        .query_row("SELECT * FROM encrypted_vault_items WHERE id=? AND user_id=?", params![id, user.id], read_item)
        .optional()?
        .context("vault-item-not-found")?;
    let mut received = Vec::new();
    if row.state == "complete" {
        received = (0..row.count).collect()
    } else {
        let total = expected(row.plaintext, row.chunk, row.count, config.max_upload)?;
        let stage = staging(config, &row.user_id, &row.vault_id, &row.id, true)?;
        let ok =
            stage.is_file() && !stage.symlink_metadata()?.file_type().is_symlink() && stage.metadata()?.len() == total;
        // Finishing moves the file to its place first and writes that down afterwards.
        let published = !ok
            && storage(config, &row.user_id, &row.vault_id, &row.storage)?
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() == total);
        for i in 0..row.count {
            if published {
                received.push(i);
                continue;
            }
            let m = marker(config, &row.user_id, &row.vault_id, &row.id, i, false)?;
            let l = legacy_part(config, &row.user_id, &row.vault_id, &row.id, i, false)?;
            if (ok && m.is_file() && !m.symlink_metadata()?.file_type().is_symlink())
                || (l.is_file()
                    && !l.symlink_metadata()?.file_type().is_symlink()
                    && l.metadata()?.len() == part_size(&row, i)?)
            {
                received.push(i)
            }
        }
    }
    if row.state == "uploading" && row.expires <= auth::now() {
        bail!("vault-item-expired")
    };
    Ok(
        json!({"v":1,"id":id,"vault_id":row.vault_id,"state":row.state,"plaintext_size":row.plaintext,"chunk_size":row.chunk,"chunk_count":row.count,"received_parts":received,"name_nonce":b64(&row.name_nonce),"name_ciphertext":b64(&row.name_ciphertext),"ciphertext_size":row.ciphertext,"expires":row.expires}),
    )
}

fn lock_part(path: &Path) -> Result<File> {
    let file = OpenOptions::new().read(true).write(true).create(true).mode(0o600).open(path)?;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        let e = io::Error::last_os_error();
        if matches!(e.raw_os_error(), Some(libc::EWOULDBLOCK)) {
            bail!("vault-part-busy")
        };
        return Err(e.into());
    }
    Ok(file)
}
pub async fn put_part(
    config: &Config,
    user: &SessionUser,
    id: &str,
    index: u64,
    headers: &HeaderMap,
    body: Body,
) -> Result<Value> {
    let conn = db::open(&config.db)?;
    let row = conn
        .query_row("SELECT * FROM encrypted_vault_items WHERE id=? AND user_id=?", params![id, user.id], read_item)
        .optional()?
        .context("vault-item-not-found")?;
    drop(conn);
    if row.state != "uploading" {
        bail!("vault-item-not-uploading")
    };
    let size = part_size(&row, index)?;
    let length = headers
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .context("invalid-vault-part-size")?;
    if length != size {
        bail!("invalid-vault-part-size")
    };
    let supplied = headers.get("x-shnas-vault-part-sha256").and_then(|v| v.to_str().ok()).unwrap_or("").to_lowercase();
    if !supplied.is_empty() && (supplied.len() != 64 || !supplied.chars().all(|c| c.is_ascii_hexdigit())) {
        bail!("invalid-vault-part-hash")
    };
    let total = expected(row.plaintext, row.chunk, row.count, config.max_upload)?;
    let parts = parts_root(config, &row.user_id, &row.vault_id, id, true)?;
    let mark = marker(config, &row.user_id, &row.vault_id, id, index, true)?;
    let legacy = legacy_part(config, &row.user_id, &row.vault_id, id, index, true)?;
    if mark.is_file() {
        let stored = fs::read_to_string(&mark)?.trim().to_lowercase();
        if stored.len() != 64 || (!supplied.is_empty() && stored != supplied) {
            bail!("vault-part-conflict")
        };
        return Ok(json!({"v":1,"id":id,"part":index,"size":size,"already_present":true}));
    }
    if legacy.is_file() && legacy.metadata()?.len() == size {
        if !supplied.is_empty() && file_hash(&legacy)? != supplied {
            bail!("vault-part-conflict")
        };
        return Ok(json!({"v":1,"id":id,"part":index,"size":size,"already_present":true}));
    }
    let _lock = lock_part(&parts.join(format!(".{index}.lock")))?;
    let stage = ensure_staging(config, &row, total)?;
    let std_file =
        OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(&stage)?;
    let mut file = tokio::fs::File::from_std(std_file);
    let offset = part_offset(&row, index)?;
    file.seek(std::io::SeekFrom::Start(offset)).await?;
    let mut stream = body.into_data_stream();
    let mut hash = Sha256::new();
    let mut written = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if written + chunk.len() as u64 > size {
            bail!("invalid-vault-part-size")
        };
        file.write_all(&chunk).await?;
        hash.update(&chunk);
        written += chunk.len() as u64;
    }
    if written != size {
        bail!("vault-upload-disconnected")
    };
    file.sync_all().await?;
    let digest = hex::encode(hash.finalize());
    if !supplied.is_empty() && digest != supplied {
        bail!("vault-part-hash-mismatch")
    };
    let tmp = parts.join(format!(".{index}-{}.ok.tmp", security::random_token(8)));
    {
        let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        f.write_all(digest.as_bytes())?;
        f.sync_all()?
    }
    fs::rename(&tmp, &mark)?;
    let now = auth::now();
    let renewed = now + UPLOAD_TTL_SECONDS;
    let conn = db::open(&config.db)?;
    conn.execute(
        "UPDATE encrypted_vault_items SET updated=?,expires=? WHERE id=? AND user_id=? AND state='uploading'",
        params![now, renewed, id, user.id],
    )?;
    ensure_upload_reservation(&conn, &row, total, renewed)?;
    Ok(json!({"v":1,"id":id,"part":index,"size":size}))
}

pub fn complete(config: &Config, user: &SessionUser, id: &str) -> Result<Value> {
    let conn = db::open(&config.db)?;
    let row = conn
        .query_row("SELECT * FROM encrypted_vault_items WHERE id=? AND user_id=?", params![id, user.id], read_item)
        .optional()?
        .context("vault-item-not-found")?;
    drop(conn);
    if row.state == "complete" {
        return Ok(json!({"v":1,"id":id,"state":"complete","ciphertext_size":row.ciphertext}));
    }
    if row.expires <= auth::now() {
        bail!("vault-item-expired")
    };
    let total = expected(row.plaintext, row.chunk, row.count, config.max_upload)?;
    let parts = parts_root(config, &row.user_id, &row.vault_id, id, false)?;
    let target = storage(config, &row.user_id, &row.vault_id, &row.storage)?;
    let published = target.symlink_metadata().map(|m| m.file_type().is_file() && m.len() == total).unwrap_or(false);
    if !published {
        let stage = ensure_staging(config, &row, total)?;
        let fd = OpenOptions::new().read(true).write(true).open(&stage)?;
        for i in 0..row.count {
            let m = marker(config, &row.user_id, &row.vault_id, id, i, false)?;
            if m.is_file() {
                let h = fs::read_to_string(m)?;
                if h.trim().len() != 64 {
                    bail!("vault-storage-invalid")
                };
                continue;
            }
            let legacy = legacy_part(config, &row.user_id, &row.vault_id, id, i, false)?;
            let size = part_size(&row, i)?;
            if !legacy.is_file() || legacy.metadata()?.len() != size {
                bail!("vault-item-incomplete")
            };
            let mut src = File::open(&legacy)?;
            let mut buf = vec![0u8; 1024 * 1024];
            let mut wrote = 0u64;
            loop {
                let n = src.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                fd.write_all_at(&buf[..n], part_offset(&row, i)? + wrote)?;
                wrote += n as u64
            }
            if wrote != size {
                bail!("vault-item-incomplete")
            }
        }
        fd.sync_all()?;
        drop(fd);
        mutations::rename_noreplace(&stage, &target).map_err(|_| anyhow::anyhow!("vault-item-conflict"))?;
    }
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let fresh = tx
        .query_row(
            "SELECT state,reservation_id FROM encrypted_vault_items WHERE id=? AND user_id=?",
            params![id, user.id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
        )
        .optional()?
        .context("vault-item-not-found")?;
    if fresh.0 == "complete" {
        return Ok(json!({"v":1,"id":id,"state":"complete","ciphertext_size":total}));
    }
    if tx.execute("UPDATE encrypted_vault_items SET state='complete',ciphertext_size=?,updated=?,reservation_id=NULL WHERE id=? AND user_id=? AND state='uploading'",params![total as i64,auth::now(),id,user.id])?==0{bail!("vault-item-conflict")};
    if let Some(r) = fresh.1 {
        tx.execute("DELETE FROM quota_reservations WHERE id=?", params![r])?;
    }
    audit(&tx, &user.id, "security.vault.item.completed", id, json!({"bytes":total}))?;
    tx.commit()?;
    let _ = fs::remove_dir_all(parts);
    Ok(json!({"v":1,"id":id,"state":"complete","ciphertext_size":total}))
}

pub fn metadata(config: &Config, user: &SessionUser, id: &str, body: &Value) -> Result<Value> {
    let nonce = unb64(body.get("name_nonce").and_then(Value::as_str), 12, 12)?;
    let cipher = unb64(body.get("name_ciphertext").and_then(Value::as_str), 16, MAX_META)?;
    let conn = db::open(&config.db)?;
    let now = auth::now();
    if conn.execute("UPDATE encrypted_vault_items SET name_nonce=?,name_ciphertext=?,updated=? WHERE id=? AND user_id=? AND state='complete'",params![nonce,cipher,now,id,user.id])?==0{bail!("vault-item-not-found")};
    audit(&conn, &user.id, "security.vault.item.metadata", id, json!({"bytes":cipher.len()}))?;
    Ok(json!({"v":1,"id":id,"updated":now}))
}
pub fn metadata_batch(config: &Config, user: &SessionUser, body: &Value) -> Result<Value> {
    let vault_id = body.get("vault_id").and_then(Value::as_str).context("invalid-vault-metadata-batch")?;
    if !valid_vault(vault_id) {
        bail!("invalid-vault-metadata-batch")
    };
    let items = body.get("items").and_then(Value::as_array).context("invalid-vault-metadata-batch")?;
    if items.is_empty() || items.len() > VAULT_METADATA_BATCH_MAX {
        bail!("invalid-vault-metadata-batch")
    };
    let mut seen = HashSet::new();
    let mut updates = Vec::with_capacity(items.len());
    for item in items {
        let id = item.get("id").and_then(Value::as_str).context("invalid-vault-metadata-batch")?;
        if !valid_item(id) || !seen.insert(id.to_owned()) {
            bail!("invalid-vault-metadata-batch")
        };
        let nonce = unb64(item.get("name_nonce").and_then(Value::as_str), 12, 12)?;
        let cipher = unb64(item.get("name_ciphertext").and_then(Value::as_str), 16, MAX_META)?;
        updates.push((id.to_owned(), nonce, cipher));
    }
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if tx.query_row(
        "SELECT count(*) FROM encrypted_vault_folders WHERE id=? AND user_id=?",
        params![vault_id, user.id],
        |r| r.get::<_, i64>(0),
    )? != 1
    {
        bail!("vault-not-found")
    };
    let now = auth::now();
    for (id, nonce, cipher) in &updates {
        if tx.execute("UPDATE encrypted_vault_items SET name_nonce=?,name_ciphertext=?,updated=? WHERE id=? AND user_id=? AND vault_id=? AND state='complete'",params![nonce,cipher,now,id,user.id,vault_id])?!=1{bail!("vault-item-not-found")}
    }
    audit(&tx, &user.id, "security.vault.items.metadata_batch", vault_id, json!({"count":updates.len()}))?;
    tx.commit()?;
    Ok(json!({"v":1,"vault_id":vault_id,"updated":now,"count":updates.len()}))
}

/// Move a completed encrypted item between secure folders without decrypting
/// or re-uploading its ciphertext.  The browser still re-wraps the per-file
/// key and encrypted metadata, but the potentially multi-gigabyte payload and
/// thumbnail are renamed atomically on the server.
pub fn move_item(config: &Config, user: &SessionUser, id: &str, body: &Value) -> Result<Value> {
    if !valid_item(id) {
        bail!("vault-item-not-found")
    }
    let target_vault = body.get("target_vault_id").and_then(Value::as_str).context("invalid-vault-move")?;
    if !valid_vault(target_vault) {
        bail!("invalid-vault-move")
    }
    let nonce = unb64(body.get("name_nonce").and_then(Value::as_str), 12, 12)?;
    let cipher = unb64(body.get("name_ciphertext").and_then(Value::as_str), 16, MAX_META)?;
    let conn = db::open(&config.db)?;
    let row = conn
        .query_row(
            "SELECT * FROM encrypted_vault_items WHERE id=? AND user_id=? AND state='complete'",
            params![id, user.id],
            read_item,
        )
        .optional()?
        .context("vault-item-not-found")?;
    if conn.query_row(
        "SELECT count(*) FROM encrypted_vault_folders WHERE id=? AND user_id=?",
        params![target_vault, user.id],
        |r| r.get::<_, i64>(0),
    )? != 1
    {
        bail!("vault-not-found")
    }
    drop(conn);
    let now = auth::now();
    if row.vault_id == target_vault {
        let conn = db::open(&config.db)?;
        if conn.execute("UPDATE encrypted_vault_items SET name_nonce=?,name_ciphertext=?,updated=? WHERE id=? AND user_id=? AND vault_id=? AND state='complete'",params![nonce,cipher,now,id,user.id,target_vault])?!=1{bail!("vault-item-not-found")}
        audit(
            &conn,
            &user.id,
            "security.vault.item.moved",
            id,
            json!({"source_vault_id":row.vault_id,"target_vault_id":target_vault,"metadata_only":true}),
        )?;
        return Ok(json!({"v":1,"id":id,"vault_id":target_vault,"updated":now,"moved":false}));
    }
    let source = storage(config, &row.user_id, &row.vault_id, &row.storage)?;
    if !source.is_file()
        || source.symlink_metadata()?.file_type().is_symlink()
        || source.metadata()?.len() != row.ciphertext
    {
        bail!("vault-item-not-found")
    }
    let _target_root = vault_root(config, &row.user_id, target_vault, true)?;
    // Re-validate the opaque storage filename against the target vault root;
    // never construct a cross-folder destination by concatenating an
    // unvalidated database value.
    let destination = storage(config, &row.user_id, target_vault, &row.storage)?;
    if destination.exists() {
        bail!("vault-item-conflict")
    }
    let source_thumb = thumb(config, &row.user_id, &row.vault_id, id, false)?;
    let target_thumb = thumb(config, &row.user_id, target_vault, id, false)?;
    let has_thumb = row.thumb > 0;
    if has_thumb
        && (!source_thumb.is_file()
            || source_thumb.symlink_metadata()?.file_type().is_symlink()
            || source_thumb.metadata()?.len() != row.thumb)
    {
        bail!("vault-thumbnail-not-found")
    }
    if has_thumb && target_thumb.exists() {
        bail!("vault-item-conflict")
    }
    let source_marker = thumb_attempt(config, &row.user_id, &row.vault_id, id, false)?;
    let target_marker = thumb_attempt(config, &row.user_id, target_vault, id, false)?;
    let has_marker = source_marker.is_file() && !source_marker.symlink_metadata()?.file_type().is_symlink();
    if has_marker && target_marker.exists() {
        bail!("vault-item-conflict")
    }
    mutations::rename_noreplace(&source, &destination).map_err(|_| anyhow::anyhow!("vault-item-conflict"))?;
    let mut moved_thumb = false;
    let mut moved_marker = false;
    let move_result = (|| -> Result<Value> {
        if has_thumb {
            mutations::rename_noreplace(&source_thumb, &target_thumb)
                .map_err(|_| anyhow::anyhow!("vault-item-conflict"))?;
            moved_thumb = true;
        }
        if has_marker {
            mutations::rename_noreplace(&source_marker, &target_marker)
                .map_err(|_| anyhow::anyhow!("vault-item-conflict"))?;
            moved_marker = true;
        }
        let mut conn = db::open(&config.db)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if tx.execute("UPDATE encrypted_vault_items SET vault_id=?,name_nonce=?,name_ciphertext=?,updated=? WHERE id=? AND user_id=? AND vault_id=? AND state='complete'",params![target_vault,nonce,cipher,now,id,user.id,row.vault_id])?!=1{bail!("vault-item-not-found")}
        audit(
            &tx,
            &user.id,
            "security.vault.item.moved",
            id,
            json!({"source_vault_id":row.vault_id,"target_vault_id":target_vault,"ciphertext_bytes":row.ciphertext}),
        )?;
        tx.commit()?;
        Ok(json!({"v":1,"id":id,"vault_id":target_vault,"updated":now,"moved":true}))
    })();
    match move_result {
        Ok(value) => Ok(value),
        Err(error) => {
            if moved_marker {
                let _ = fs::rename(&target_marker, &source_marker);
            }
            if moved_thumb {
                let _ = fs::rename(&target_thumb, &source_thumb);
            }
            let _ = fs::rename(&destination, &source);
            Err(error)
        }
    }
}

pub fn claim_thumbnail(config: &Config, user: &SessionUser, id: &str) -> Result<Value> {
    let conn = db::open(&config.db)?;
    let row = conn
        .query_row(
            "SELECT * FROM encrypted_vault_items WHERE id=? AND user_id=? AND state='complete'",
            params![id, user.id],
            read_item,
        )
        .optional()?
        .context("vault-item-not-found")?;
    drop(conn);
    if row.thumb > 0 {
        return Ok(json!({"v":1,"id":id,"thumbnail":true,"thumbnail_attempted":true,"claimed":false}));
    }
    let marker = thumb_attempt(config, &row.user_id, &row.vault_id, id, true)?;
    let claimed = claim_thumbnail_marker(&marker, auth::now())?;
    if claimed {
        let conn = db::open(&config.db)?;
        audit(
            &conn,
            &user.id,
            "security.vault.item.thumbnail.claimed",
            id,
            json!({"retry_version":THUMB_ATTEMPT_VERSION}),
        )?
    }
    Ok(json!({"v":1,"id":id,"thumbnail":false,"thumbnail_attempted":true,"claimed":claimed}))
}

pub async fn put_thumbnail(
    config: &Config,
    user: &SessionUser,
    id: &str,
    headers: &HeaderMap,
    body: Body,
) -> Result<Value> {
    let length = headers
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .context("invalid-vault-thumbnail")?;
    if length < CHUNK_OVERHEAD || length > THUMB_MAX {
        bail!("invalid-vault-thumbnail")
    };
    let conn = db::open(&config.db)?;
    let row = conn
        .query_row(
            "SELECT * FROM encrypted_vault_items WHERE id=? AND user_id=? AND state='complete'",
            params![id, user.id],
            read_item,
        )
        .optional()?
        .context("vault-item-not-found")?;
    drop(conn);
    let increase = length.saturating_sub(row.thumb);
    let home = auth::scope_write_root(config, user, "home")?;
    let rid = mutations::check_quota(config, Some(&user.id), &home, "home", increase)?;
    let target = thumb(config, &user.id, &row.vault_id, id, true)?;
    let tmp = target.with_file_name(format!(
        ".{}.{}.tmp",
        target.file_name().unwrap().to_string_lossy(),
        security::random_token(12)
    ));
    let result=async{let mut f=OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;let mut stream=body.into_data_stream();let mut written=0u64;while let Some(c)=stream.next().await{let c=c?;written+=c.len() as u64;if written>length{bail!("invalid-vault-thumbnail")};f.write_all(&c)?}if written!=length{bail!("invalid-vault-thumbnail")};f.sync_all()?;fs::rename(&tmp,&target)?;let conn=db::open(&config.db)?;if conn.execute("UPDATE encrypted_vault_items SET thumbnail_ciphertext_size=?,updated=? WHERE id=? AND user_id=? AND state='complete'",params![length as i64,auth::now(),id,user.id])?==0{bail!("vault-item-not-found")};if let Ok(marker)=thumb_attempt(config,&row.user_id,&row.vault_id,id,false){secure_unlink(&marker)}audit(&conn,&user.id,"security.vault.item.thumbnail",id,json!({"bytes":length}))?;Ok::<_,anyhow::Error>(json!({"v":1,"id":id,"thumbnail":true,"size":length}))}.await;
    let _ = fs::remove_file(&tmp);
    mutations::release_quota(config, rid.as_deref());
    result
}

fn parse_range(headers: &HeaderMap, size: u64) -> Result<(u64, u64, StatusCode)> {
    let Some(raw) = headers.get("range").and_then(|v| v.to_str().ok()) else {
        return Ok((0, size.saturating_sub(1), StatusCode::OK));
    };
    let re = Regex::new(r"^bytes=(\d*)-(\d*)$").unwrap();
    let c = re.captures(raw).context("invalid-range")?;
    let l = &c[1];
    let r = &c[2];
    let (start, mut end) = if !l.is_empty() {
        let s = l.parse::<u64>()?;
        (s, if r.is_empty() { size.saturating_sub(1) } else { r.parse()? })
    } else if !r.is_empty() {
        let n = r.parse::<u64>()?;
        (size.saturating_sub(n), size.saturating_sub(1))
    } else {
        bail!("invalid-range")
    };
    if start > end || start >= size {
        bail!("invalid-range")
    };
    end = end.min(size - 1);
    Ok((start, end, StatusCode::PARTIAL_CONTENT))
}
pub async fn serve_file(
    config: &Config,
    user: &SessionUser,
    id: &str,
    thumbnail: bool,
    headers: &HeaderMap,
    head: bool,
) -> Response {
    // SQLite and the metadata/symlink checks are short, but they still touch
    // the filesystem. Keep them off Tokio's async workers so a secure-folder
    // thumbnail or video request cannot delay uploads and list responses.
    let worker_config = config.clone();
    let worker_user = user.id.clone();
    let worker_id = id.to_owned();
    let result = tokio::task::spawn_blocking(move || -> Result<(PathBuf, u64, String)> {
        let conn = db::open_readonly(&worker_config.db)?;
        let row = conn
            .query_row(
                "SELECT * FROM encrypted_vault_items WHERE id=? AND user_id=? AND state='complete'",
                params![worker_id, worker_user],
                read_item,
            )
            .optional()?
            .context(if thumbnail { "vault-thumbnail-not-found" } else { "vault-item-not-found" })?;
        if thumbnail && row.thumb == 0 {
            bail!("vault-thumbnail-not-found")
        }
        let p = if thumbnail {
            thumb(&worker_config, &row.user_id, &row.vault_id, &row.id, false)?
        } else {
            storage(&worker_config, &row.user_id, &row.vault_id, &row.storage)?
        };
        let size = if thumbnail { row.thumb } else { row.ciphertext };
        if !p.is_file() || p.symlink_metadata()?.file_type().is_symlink() || p.metadata()?.len() != size {
            bail!(if thumbnail { "vault-thumbnail-not-found" } else { "vault-item-not-found" })
        }
        Ok((p, size, if thumbnail { "vault-thumbnail.bin".into() } else { "vault.bin".into() }))
    })
    .await;
    let Ok(Ok((path, size, label))) = result else {
        return auth::v2_error(
            if thumbnail { "vault-thumbnail-not-found" } else { "vault-item-not-found" },
            StatusCode::NOT_FOUND,
        );
    };
    let Ok((start, end, status)) = parse_range(headers, size) else {
        return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
    };
    let count = if size == 0 { 0 } else { end - start + 1 };
    let mut f = match tokio::fs::File::open(path).await {
        Ok(v) => v,
        Err(_) => return StatusCode::NOT_FOUND.into_response(),
    };
    if f.seek(std::io::SeekFrom::Start(start)).await.is_err() {
        return StatusCode::NOT_FOUND.into_response();
    };
    let body = if head {
        Body::empty()
    } else {
        Body::from_stream(ReaderStream::with_capacity(f.take(count), crate::files::STREAM_CHUNK_BYTES))
    };
    let mut response = Response::new(body);
    *response.status_mut() = status;
    let h = response.headers_mut();
    auth::apply_common_headers(h);
    h.insert("content-type", HeaderValue::from_static("application/octet-stream"));
    h.insert("content-length", HeaderValue::from_str(&count.to_string()).unwrap());
    h.insert("accept-ranges", HeaderValue::from_static("bytes"));
    h.insert("cache-control", HeaderValue::from_static("private, no-store"));
    h.insert("content-disposition", HeaderValue::from_str(&format!("inline; filename*=UTF-8''{label}")).unwrap());
    if status == StatusCode::PARTIAL_CONTENT {
        h.insert("content-range", HeaderValue::from_str(&format!("bytes {start}-{end}/{size}")).unwrap());
    }
    response
}

pub fn delete_item(config: &Config, user: &SessionUser, id: &str) -> Result<Value> {
    let conn = db::open(&config.db)?;
    let row = conn
        .query_row("SELECT * FROM encrypted_vault_items WHERE id=? AND user_id=?", params![id, user.id], read_item)
        .optional()?
        .context("vault-item-not-found")?;
    drop(conn);
    // Completed items have no writer left. Clean their physical bytes before
    // removing the row so a filesystem failure cannot silently turn into a
    // quota leak. Uploading rows retain the old DB-first order because an
    // already-running PUT may still hold the staging file open.
    if row.state == "complete" {
        cleanup_item_artifacts(config, &row)?;
    }
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let changed = tx.execute("DELETE FROM encrypted_vault_items WHERE id=? AND user_id=?", params![id, user.id])?;
    if changed == 0 {
        bail!("vault-item-not-found")
    }
    if let Some(ref rid) = row.reservation {
        tx.execute("DELETE FROM quota_reservations WHERE id=?", params![rid])?;
    }
    audit(&tx, &user.id, "security.vault.item.deleted", id, json!({}))?;
    tx.commit()?;
    if row.state != "complete" {
        cleanup_item_artifacts(config, &row)?;
    }
    Ok(json!({"v":1,"deleted":true,"id":id}))
}
fn cleanup_folder_artifacts(config: &Config, user: &str, id: &str, rows: &[ItemRow]) -> Result<()> {
    let Ok(root) = vault_root(config, user, id, false) else { return Ok(()) };
    if id == user {
        for row in rows {
            cleanup_item_artifacts(config, row)?;
        }
        if let Ok(entries) = fs::read_dir(&root) {
            for entry in entries.filter_map(Result::ok) {
                let name = entry.file_name().to_string_lossy().to_string();
                if direct_vault_artifact(&name) {
                    secure_tree(&entry.path());
                    removed(&entry.path())?;
                }
            }
        }
    } else {
        secure_tree(&root);
        removed(&root)?;
    }
    Ok(())
}
pub fn delete_folder(config: &Config, user: &SessionUser, id: &str) -> Result<Value> {
    let conn = db::open(&config.db)?;
    let name: Option<String> = conn
        .query_row("SELECT name FROM encrypted_vault_folders WHERE id=? AND user_id=?", params![id, user.id], |r| {
            r.get(0)
        })
        .optional()?;
    let Some(name) = name else { bail!("vault-not-found") };
    let rows = {
        let mut s = conn.prepare("SELECT * FROM encrypted_vault_items WHERE user_id=? AND vault_id=?")?;
        s.query_map(params![user.id, id], read_item)?.filter_map(Result::ok).collect::<Vec<_>>()
    };
    drop(conn);
    // If every item is complete, remove the bytes first. This makes folder
    // deletion fail safely instead of dropping the DB rows and leaving quota
    // invisible encrypted artifacts behind. Uploading rows are handled after
    // the DB delete because an active PUT can still hold a staging file.
    let all_complete = rows.iter().all(|row| row.state == "complete");
    if all_complete {
        cleanup_folder_artifacts(config, &user.id, id, &rows)?;
    }
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let reservations = {
        let mut s = tx.prepare("SELECT reservation_id FROM encrypted_vault_items WHERE user_id=? AND vault_id=?")?;
        s.query_map(params![user.id, id], |r| r.get::<_, Option<String>>(0))?.filter_map(Result::ok).collect::<Vec<_>>()
    };
    tx.execute("DELETE FROM encrypted_vault_items WHERE user_id=? AND vault_id=?", params![user.id, id])?;
    if tx.execute("DELETE FROM encrypted_vault_folders WHERE id=? AND user_id=?", params![id, user.id])? == 0 {
        bail!("vault-not-found")
    }
    if id == user.id {
        tx.execute("DELETE FROM encrypted_vaults WHERE user_id=?", params![user.id])?;
    }
    for rid in reservations.into_iter().flatten() {
        tx.execute("DELETE FROM quota_reservations WHERE id=?", params![rid])?;
    }
    audit(&tx, &user.id, "security.vault.deleted", &name, json!({"vault_id":id}))?;
    tx.commit()?;
    // Also sweep once after the transaction so an item that raced the first
    // snapshot cannot leave a file behind after its row is removed.
    cleanup_folder_artifacts(config, &user.id, id, &rows)?;
    Ok(json!({"v":1,"id":id,"deleted":true}))
}

pub fn sweep(config: &Config) -> Result<usize> {
    let now = auth::now();
    let conn = db::open(&config.db)?;
    let mut s = conn.prepare("SELECT * FROM encrypted_vault_items WHERE state='uploading' AND expires<=?")?;
    let rows = s.query_map(params![now], read_item)?.filter_map(Result::ok).collect::<Vec<_>>();
    drop(s);
    drop(conn);
    let mut removed = 0;
    for row in rows {
        // Stale uploads are no longer expected to have an active writer. Wipe
        // their staging tree first; otherwise a DB failure after cleanup could
        // leave unaccounted encrypted bytes with no row for a later sweep.
        if let Err(error) = cleanup_item_artifacts(config, &row) {
            eprintln!("vault sweep artifact cleanup failed id={}: {error:#}", row.id);
            continue;
        }
        let changed = match db::open(&config.db) {
            Ok(mut conn) => match conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate) {
                Ok(tx) => match tx.execute(
                    "DELETE FROM encrypted_vault_items WHERE id=? AND state='uploading' AND expires<=?",
                    params![row.id, now],
                ) {
                    Ok(changed) => {
                        if changed > 0 {
                            if let Some(r) = row.reservation.as_deref() {
                                if let Err(error) = tx.execute("DELETE FROM quota_reservations WHERE id=?", params![r])
                                {
                                    eprintln!("vault sweep reservation cleanup failed id={}: {error:#}", row.id);
                                    continue;
                                }
                            }
                        }
                        if let Err(error) = tx.commit() {
                            eprintln!("vault sweep database commit failed id={}: {error:#}", row.id);
                            continue;
                        }
                        changed
                    }
                    Err(error) => {
                        eprintln!("vault sweep database cleanup failed id={}: {error:#}", row.id);
                        continue;
                    }
                },
                Err(error) => {
                    eprintln!("vault sweep transaction failed id={}: {error:#}", row.id);
                    continue;
                }
            },
            Err(error) => {
                eprintln!("vault sweep database open failed id={}: {error:#}", row.id);
                continue;
            }
        };
        if changed == 0 {
            continue;
        }
        removed += 1;
    }
    Ok(removed)
}

#[cfg(test)]
mod thumbnail_attempt_tests {
    use super::*;

    #[test]
    fn legacy_and_expired_markers_are_retryable() {
        let temp = tempfile::tempdir().unwrap();
        let marker = temp.path().join("item.thumb.attempted");
        let now = 1_800_000_000;
        fs::write(&marker, b"1\n").unwrap();
        assert!(claim_thumbnail_marker(&marker, now).unwrap());
        assert!(!claim_thumbnail_marker(&marker, now + 1).unwrap());
        fs::write(&marker, format!("v{THUMB_ATTEMPT_VERSION}:{}\n", now - THUMB_ATTEMPT_RETRY_SECONDS - 1)).unwrap();
        assert!(claim_thumbnail_marker(&marker, now).unwrap());
    }

    #[test]
    fn only_current_recent_markers_block_generation() {
        let now = 1_800_000_000;
        assert!(thumbnail_attempt_recent_bytes(format!("v{THUMB_ATTEMPT_VERSION}:{}\n", now - 60).as_bytes(), now));
        assert!(!thumbnail_attempt_recent_bytes(b"v1:1799999940\n", now));
        assert!(!thumbnail_attempt_recent_bytes(format!("v{THUMB_ATTEMPT_VERSION}:{}\n", now + 301).as_bytes(), now));
        assert!(!thumbnail_attempt_recent_bytes(b"broken\n", now));
    }
}

#[cfg(test)]
mod metadata_batch_tests {
    use super::*;
    use serde_json::json;
    use std::{net::IpAddr, sync::Arc};

    fn cfg(root: &Path) -> Config {
        Config {
            root: root.to_path_buf(),
            db: root.join(".shnas.db"),
            static_root: root.join("web"),
            host: "127.0.0.1".parse::<IpAddr>().unwrap(),
            port: 0,
            secret: Arc::new(b"vault-batch-test-secret".to_vec()),
            session_ttl: 3600,
            device_ttl: 86400,
            max_upload: 1024 * 1024,
            default_quota_admin: 0,
            default_quota_user: 0,
            total_quota_bytes: 0,
            trusted_proxies: Arc::new(Vec::new()),
            bootstrap_token: Arc::new(String::new()),
            totp_keyring: Arc::new(String::new()),
            totp_active_version: 1,
            password_max_age: 0,
            trash_ttl_days: 30,
            version_keep: 10,
            version_ttl_days: 90,
            shared_ttl_max: 86400,
            shared_ttl_default: 1800,
            upload_publish_attempts: 64,
            upload_public_base: Arc::new(String::new()),
            share_unlock_ttl: 1800,
            share_rate_limit: 5,
            share_failed_max_keys: 10000,
            oidc: None,
            ldap: None,
        }
    }
    fn user() -> SessionUser {
        SessionUser {
            id: "00000000-0000-4000-8000-0000000000a1".into(),
            username: "vaultowner".into(),
            role: "user".into(),
            state: "active".into(),
            quota_bytes: 0,
            must_change_password: false,
            session_epoch: 0,
            guest: false,
            created: 1,
            password_changed: 1,
            privacy_mode: false,
            display_name: String::new(),
            email: String::new(),
            timezone: String::new(),
            locale: String::new(),
            csrf: String::new(),
            sid: String::new(),
            restricted: false,
            device_id: String::new(),
        }
    }
    fn b64(bytes: &[u8]) -> String {
        B64.encode(bytes)
    }

    #[test]
    fn an_upload_that_was_moved_but_not_written_down_counts_as_received() {
        let temp = tempfile::tempdir().unwrap();
        let (config, user) = (cfg(temp.path()), user());
        crate::db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,'vaultowner','user','x',0,'active',1)", params![user.id]).unwrap();
        let (item, file) = ("i".repeat(32), format!("{}.bin", "s".repeat(32)));
        conn.execute("INSERT INTO encrypted_vault_items(id,user_id,vault_id,name_nonce,name_ciphertext,plaintext_size,chunk_size,chunk_count,storage,state,created,updated,expires) VALUES(?,?,?,x'00',x'00',10,?,1,?,'uploading',1,1,?)", params![item, user.id, user.id, VAULT_CHUNK_MIN as i64, file, auth::now() + 900]).unwrap();
        let received = || upload_status(&config, &user, &item).unwrap()["received_parts"].clone();
        assert_eq!(received(), json!([]));
        let place = vault_root(&config, &user.id, &user.id, true).unwrap().join(&file);
        fs::write(&place, vec![0; 9 + CHUNK_OVERHEAD as usize]).unwrap();
        assert_eq!(received(), json!([]), "not all of it");
        fs::write(&place, vec![0; 10 + CHUNK_OVERHEAD as usize]).unwrap();
        assert_eq!(received(), json!([0]));
    }

    #[test]
    fn an_upload_waits_for_its_next_part_until_its_deadline() {
        let t = tempfile::tempdir().unwrap();
        let c = cfg(t.path());
        db::initialize(&c).unwrap();
        let (u, now) = (user(), auth::now());
        let vault = "11111111-1111-4111-8111-111111111111";
        let conn = db::open(&c.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,?,'x',0,'active',1)",params![u.id,u.username,u.role]).unwrap();
        conn.execute("INSERT INTO encrypted_vault_folders(id,user_id,name,salt,iterations,check_nonce,check_ciphertext,crypto_version,key_nonce,key_ciphertext,created,updated) VALUES(?,?,?,?,?,?,?,?,NULL,NULL,1,1)",params![vault,u.id,"test",vec![1u8;16],MIN_ITER,vec![2u8;12],vec![3u8;16],1]).unwrap();
        conn.execute("INSERT INTO encrypted_vault_items(id,user_id,vault_id,name_nonce,name_ciphertext,plaintext_size,chunk_size,chunk_count,ciphertext_size,storage,state,reservation_id,created,updated,expires) VALUES('aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',?,?,?,?,1,1,1,29,'a.bin','uploading',NULL,1,?,?)",params![u.id,vault,vec![1u8;12],vec![2u8;16],now-8*3600,now+3600]).unwrap();
        assert_eq!(sweep(&c).unwrap(), 0, "a phone that slept for hours can go on");
        conn.execute("UPDATE encrypted_vault_items SET expires=?", params![now - 1]).unwrap();
        assert_eq!(sweep(&c).unwrap(), 1);
    }

    #[test]
    fn metadata_batch_is_atomic_and_vault_scoped() {
        let t = tempfile::tempdir().unwrap();
        let c = cfg(t.path());
        db::initialize(&c).unwrap();
        let u = user();
        let vault = "11111111-1111-4111-8111-111111111111";
        let a = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        let b = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
        let conn = db::open(&c.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,?,'x',0,'active',1)",params![u.id,u.username,u.role]).unwrap();
        conn.execute("INSERT INTO encrypted_vault_folders(id,user_id,name,salt,iterations,check_nonce,check_ciphertext,crypto_version,key_nonce,key_ciphertext,created,updated) VALUES(?,?,?,?,?,?,?,?,NULL,NULL,1,1)",params![vault,u.id,"test",vec![1u8;16],MIN_ITER,vec![2u8;12],vec![3u8;16],1]).unwrap();
        for (id, marker) in [(a, 10u8), (b, 20u8)] {
            conn.execute("INSERT INTO encrypted_vault_items(id,user_id,vault_id,name_nonce,name_ciphertext,plaintext_size,chunk_size,chunk_count,ciphertext_size,storage,state,reservation_id,created,updated,expires) VALUES(?,?,?,?,?,1,1,1,17,?,'complete',NULL,1,1,9999999999)",params![id,u.id,vault,vec![marker;12],vec![marker;16],format!("{id}.bin")]).unwrap();
        }
        drop(conn);
        let first = json!({"vault_id":vault,"items":[{"id":a,"name_nonce":b64(&[31u8;12]),"name_ciphertext":b64(&[41u8;16])},{"id":b,"name_nonce":b64(&[32u8;12]),"name_ciphertext":b64(&[42u8;16])}]});
        let result = metadata_batch(&c, &u, &first).unwrap();
        assert_eq!(result["count"], 2);
        let conn = db::open(&c.db).unwrap();
        let a_after: Vec<u8> = conn
            .query_row("SELECT name_ciphertext FROM encrypted_vault_items WHERE id=?", params![a], |r| r.get(0))
            .unwrap();
        let b_after: Vec<u8> = conn
            .query_row("SELECT name_ciphertext FROM encrypted_vault_items WHERE id=?", params![b], |r| r.get(0))
            .unwrap();
        assert_eq!(a_after, vec![41u8; 16]);
        assert_eq!(b_after, vec![42u8; 16]);
        drop(conn);
        let invalid = json!({"vault_id":vault,"items":[{"id":a,"name_nonce":b64(&[51u8;12]),"name_ciphertext":b64(&[61u8;16])},{"id":"cccccccc-cccc-4ccc-8ccc-cccccccccccc","name_nonce":b64(&[52u8;12]),"name_ciphertext":b64(&[62u8;16])}]});
        assert!(metadata_batch(&c, &u, &invalid).is_err());
        let conn = db::open(&c.db).unwrap();
        let a_rollback: Vec<u8> = conn
            .query_row("SELECT name_ciphertext FROM encrypted_vault_items WHERE id=?", params![a], |r| r.get(0))
            .unwrap();
        assert_eq!(a_rollback, vec![41u8; 16]);
        assert_eq!(conn.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
    }
}

// The browser now maps a plaintext offset onto a ciphertext range and decrypts only
// the chunks a seek covers, so secure-folder video no longer downloads in full before
// the first frame. That mapping is only sound if this parser is exact: an off-by-one
// end, or a silently clamped start, would hand the worker a short chunk and surface as
// a decrypt failure rather than a wrong byte count.
#[cfg(test)]
mod range_tests {
    use super::parse_range;
    use axum::http::{HeaderMap, HeaderValue, StatusCode};
    fn headers(value: &str) -> HeaderMap {
        let mut map = HeaderMap::new();
        if !value.is_empty() {
            map.insert("range", HeaderValue::from_str(value).unwrap());
        }
        map
    }
    #[test]
    fn absent_range_serves_the_whole_object() {
        let (start, end, status) = parse_range(&headers(""), 1000).unwrap();
        assert_eq!((start, end), (0, 999));
        assert_eq!(status, StatusCode::OK);
    }
    #[test]
    fn closed_range_is_inclusive() {
        let (start, end, status) = parse_range(&headers("bytes=0-99"), 1000).unwrap();
        assert_eq!((start, end), (0, 99));
        assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    }
    #[test]
    fn open_ended_range_runs_to_the_last_byte() {
        // This is the first request a media element sends.
        assert_eq!(parse_range(&headers("bytes=500-"), 1000).unwrap(), (500, 999, StatusCode::PARTIAL_CONTENT));
    }
    #[test]
    fn suffix_range_counts_back_from_the_end() {
        assert_eq!(parse_range(&headers("bytes=-100"), 1000).unwrap(), (900, 999, StatusCode::PARTIAL_CONTENT));
    }
    #[test]
    fn suffix_larger_than_the_object_starts_at_zero() {
        assert_eq!(parse_range(&headers("bytes=-5000"), 1000).unwrap(), (0, 999, StatusCode::PARTIAL_CONTENT));
    }
    #[test]
    fn end_past_the_object_is_clamped() {
        assert_eq!(parse_range(&headers("bytes=900-99999"), 1000).unwrap(), (900, 999, StatusCode::PARTIAL_CONTENT));
    }
    #[test]
    fn exact_chunk_boundaries_are_whole() {
        // A vault chunk is chunk_size plaintext plus a 28-byte nonce and tag, so the
        // client asks for spans of that exact width. A short answer would break decrypt.
        let chunk = 1_048_576u64 + 28;
        let size = chunk * 4;
        for index in 0..4u64 {
            let spec = format!("bytes={}-{}", index * chunk, index * chunk + chunk - 1);
            let (start, end, status) = parse_range(&headers(&spec), size).unwrap();
            assert_eq!(end - start + 1, chunk, "chunk {index} must be whole");
            assert_eq!(status, StatusCode::PARTIAL_CONTENT);
        }
    }
    #[test]
    fn single_byte_range_is_one_byte() {
        assert_eq!(parse_range(&headers("bytes=999-999"), 1000).unwrap(), (999, 999, StatusCode::PARTIAL_CONTENT));
    }
    #[test]
    fn unsatisfiable_and_malformed_ranges_are_refused() {
        for spec in [
            "bytes=1000-",
            "bytes=1000-1001",
            "bytes=500-100",
            "bytes=-",
            "bytes=-0",
            "items=0-10",
            "bytes=abc-def",
            "bytes=0-abc",
            "bytes 0-10",
            "bytes=0-10,20-30",
        ] {
            assert!(parse_range(&headers(spec), 1000).is_err(), "{spec} must be refused");
        }
    }
    #[test]
    fn an_empty_object_has_no_satisfiable_range() {
        assert!(parse_range(&headers("bytes=0-0"), 0).is_err());
    }
}
