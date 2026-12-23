//! The recovery kit from the web page: the file that brings this NAS back on a new server.
//!
//! `scripts/recovery_kit.py` writes the same file on the command line and explains its content.
//! This process has every part of it except the backup keys, which only the maintenance service
//! holds. It asks that service through a folder both can reach: the question carries a key made
//! for this one answer, both are encrypted, and both are gone seconds later. The finished kit and
//! its password are never written to a disk of this server.
use crate::{
    auth::{self, SessionUser},
    backup_connections,
    config::Config,
    db, mutations, security,
};
use anyhow::{Context, Result, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use openssl::{hash::MessageDigest, pkcs5, symm};
use rand::RngCore;
use serde_json::{Map, Value, json};
use std::{
    fs,
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::Path,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const MIN_PASSWORD: usize = 12;
const NOTE: &str = ".shnas-recovery-kit.json";
const DESK: &str = ".recovery-kit";
/// Copies of the pool keys, put here by scripts/storage_pool_agent.py.
pub const POOL_KEYS: &str = ".shnas-pool-keys";
const PATIENCE: Duration = Duration::from_secs(20);
const STALE: Duration = Duration::from_secs(60);
const BACKUP_KEYS: [&str; 3] = ["NAS_BACKUP_KEK", "NAS_BACKUP_KEYRING", "NAS_BACKUP_KEY_VERSION"];

/// Settings that belong to the NAS and not to the machine; the same list as in the script.
fn kept(name: &str) -> bool {
    matches!(name, "NAS_SECRET" | "NAS_USER" | "NAS_DEFAULT_QUOTA_BYTES" | "NAS_PASSWORD_MIN_LENGTH")
        || BACKUP_KEYS.contains(&name)
        || ["NAS_TOTP_", "NAS_OIDC_", "NAS_LDAP_", "NAS_GOOGLE_CALENDAR_", "NAS_VAPID_"]
            .iter()
            .any(|group| name.len() > group.len() && name.starts_with(group))
}
/// The value as it has to stand in an .env file.
fn written(value: &str) -> Result<String> {
    if value.bytes().all(|b| b.is_ascii_alphanumeric() || b"_./:@%+,=-".contains(&b)) {
        return Ok(value.to_owned());
    }
    if value.contains(['\'', '\n', '\r', '\0']) {
        bail!("recovery-kit-setting-unusable")
    }
    Ok(format!("'{value}'"))
}
fn settings(variables: impl Iterator<Item = (String, String)>) -> Result<Map<String, Value>> {
    variables
        .filter(|(name, value)| kept(name) && !value.is_empty())
        .map(|(name, value)| Ok((name, json!(written(&value)?))))
        .collect()
}

// ── The question to the maintenance service ─────────────────────────────────
fn desk_key(config: &Config) -> [u8; 32] {
    security::hmac_sha256(&config.secret, b"shnas/recovery-kit-desk/v1")
}
fn seal(key: &[u8; 32], id: &str, plain: &[u8]) -> Result<Vec<u8>> {
    let (sealed, nonce) = security::aes_gcm_encrypt(key, id.as_bytes(), plain)?;
    Ok([nonce.as_slice(), &sealed].concat())
}
fn open(key: &[u8; 32], id: &str, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let (nonce, sealed) = sealed.split_at_checked(12).context("recovery-kit-desk-damaged")?;
    Ok(Zeroizing::new(security::aes_gcm_decrypt(key, nonce, id.as_bytes(), sealed)?))
}
fn read(path: &Path) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?
        .take(64 * 1024)
        .read_to_end(&mut data)?;
    Ok(data)
}
/// Appears complete or not at all, and belongs to whoever owns the folder.
fn put(folder: &Path, name: &str, data: &[u8], mode: u32) -> Result<()> {
    let mut file = tempfile::Builder::new().permissions(fs::Permissions::from_mode(mode)).tempfile_in(folder)?;
    file.write_all(data)?;
    let owner = fs::symlink_metadata(folder)?;
    if file.as_file().metadata()?.uid() != owner.uid() {
        nix::unistd::fchown(
            file.as_file(),
            Some(nix::unistd::Uid::from_raw(owner.uid())),
            Some(nix::unistd::Gid::from_raw(owner.gid())),
        )?;
    }
    // The umask may have taken away the right of others to read the note.
    if unsafe { libc::fchmod(file.as_file().as_raw_fd(), mode) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    file.persist(folder.join(name))?;
    Ok(())
}

/// The maintenance service: answers questions for the backup keys until the process ends.
pub fn serve(config: &Config) {
    loop {
        answer(config, |name| std::env::var(name).ok());
        std::thread::sleep(Duration::from_secs(1));
    }
}
fn answer(config: &Config, key_of: impl Fn(&str) -> Option<String>) {
    let folder = config.root.join(DESK);
    for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
        // One that cannot be answered must not keep the next one waiting.
        if let Err(error) = answer_one(config, &folder, &entry, &key_of) {
            eprintln!("recovery kit: {error:#}");
        }
    }
}
fn answer_one(
    config: &Config,
    folder: &Path,
    entry: &fs::DirEntry,
    key_of: impl Fn(&str) -> Option<String>,
) -> Result<()> {
    // Files come and go here, and only regular ones are ever ours.
    let Some(about) = entry.metadata().ok().filter(fs::Metadata::is_file) else { return Ok(()) };
    let (path, name) = (entry.path(), entry.file_name().into_string().unwrap_or_default());
    if about.modified()?.elapsed().is_ok_and(|age| age > STALE) {
        return Ok(fs::remove_file(path)?);
    }
    let Some(id) = name.strip_suffix(".ask").filter(|id| uuid::Uuid::parse_str(id).is_ok()) else { return Ok(()) };
    let question = read(&path);
    fs::remove_file(&path)?;
    let once = open(&desk_key(config), id, &question?)?;
    let once = <&[u8; 32]>::try_from(once.as_slice())?;
    let keys = BACKUP_KEYS.iter().filter_map(|name| Some((name.to_string(), json!(key_of(name)?))));
    let body = Zeroizing::new(Value::Object(keys.collect()).to_string());
    put(folder, &format!("{id}.answer"), &seal(once, id, body.as_bytes())?, 0o600)
}
async fn backup_keys(config: &Config, patience: Duration) -> Result<Map<String, Value>> {
    let folder = config.root.join(DESK);
    if !folder.is_dir() {
        fs::DirBuilder::new().mode(0o700).create(&folder)?;
    }
    let (id, mut once) = (uuid::Uuid::new_v4().to_string(), Zeroizing::new([0u8; 32]));
    rand::rng().fill_bytes(once.as_mut_slice());
    let (ask, reply) = (format!("{id}.ask"), folder.join(format!("{id}.answer")));
    put(&folder, &ask, &seal(&desk_key(config), &id, once.as_slice())?, 0o600)?;
    let started = Instant::now();
    while !reply.exists() {
        if started.elapsed() > patience {
            let _ = fs::remove_file(folder.join(&ask));
            bail!("recovery-kit-service-unavailable")
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let sealed = read(&reply);
    fs::remove_file(&reply)?;
    let keys = serde_json::from_slice::<Map<String, Value>>(&open(&once, &id, &sealed?)?)?;
    if BACKUP_KEYS[..2].iter().any(|name| keys.get(*name).and_then(Value::as_str).is_none_or(str::is_empty)) {
        bail!("recovery-kit-keys-missing")
    }
    settings(keys.into_iter().map(|(name, value)| (name, value.as_str().unwrap_or("").to_owned())))
}

// ── The file ────────────────────────────────────────────────────────────────
/// Every location a whole NAS is saved to, the one used last first.
fn locations(config: &Config) -> Result<Vec<String>> {
    Ok(db::open_readonly(&config.db)?
        .prepare("SELECT target FROM backup_schedules WHERE deleted=0 AND scope='system' GROUP BY target ORDER BY MAX(COALESCE(last_run,0)) DESC")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}
fn encrypted_pools(config: &Config) -> Result<Vec<String>> {
    Ok(db::open_readonly(&config.db)?
        .prepare("SELECT id FROM storage_pools WHERE encrypted=1 AND state NOT IN ('creating','removed') ORDER BY id")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}
fn pool_keys(config: &Config) -> Result<Map<String, Value>> {
    encrypted_pools(config)?
        .into_iter()
        .map(|id| {
            let key = read(&config.root.join(POOL_KEYS).join(format!("{id}.key"))).unwrap_or_default();
            if key.len() != 64 || !key.iter().all(u8::is_ascii_hexdigit) {
                bail!("recovery-kit-pool-key-missing")
            }
            Ok((id, json!(String::from_utf8(key)?)))
        })
        .collect()
}
fn content(config: &Config, settings: Map<String, Value>) -> Result<Value> {
    let locations = locations(config)?;
    let connected = backup_connections::files(config)?;
    if locations
        .iter()
        .filter_map(|target| backup_connections::managed(target))
        .any(|name| !connected.contains_key(&format!("{name}.conf")))
    {
        bail!("recovery-kit-connection-missing")
    }
    let rclone = match fs::read_to_string(config.root.join(".shnas-rclone/rclone.conf")) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.into()),
    };
    let mut content = json!({"created":auth::now(),"settings":settings,"rclone":rclone,"connections":connected,"locations":locations});
    content["pool_keys"] = Value::Object(pool_keys(config)?);
    Ok(content)
}
/// The format of `lock` in scripts/recovery_kit.py: `openssl enc -aes-256-cbc -pbkdf2` with a
/// key from the password, and a seal over it.
fn lock(content: &Value, password: &str) -> Result<String> {
    let (mut salt, mut inner) = ([0u8; 16], [0u8; 8]);
    rand::rng().fill_bytes(&mut salt);
    rand::rng().fill_bytes(&mut inner);
    let mut both = Zeroizing::new([0u8; 64]);
    pkcs5::scrypt(password.as_bytes(), &salt, 1 << 16, 8, 1, 1 << 27, both.as_mut_slice())?;
    let phrase = Zeroizing::new(hex::encode(&both[..32]));
    let mut derived = Zeroizing::new([0u8; 48]);
    pkcs5::pbkdf2_hmac(phrase.as_bytes(), &inner, 10_000, MessageDigest::sha256(), derived.as_mut_slice())?;
    let plain = Zeroizing::new(content.to_string());
    let sealed = symm::encrypt(symm::Cipher::aes_256_cbc(), &derived[..32], Some(&derived[32..]), plain.as_bytes())?;
    let data = [b"Salted__".as_slice(), &inner, &sealed].concat();
    let mac = hex::encode(security::hmac_sha256(&both[32..], &[salt.as_slice(), &data].concat()));
    Ok(format!(
        "{:#}\n",
        json!({"format":"shnas-recovery-kit","v":1,"salt":STANDARD.encode(salt),"data":STANDARD.encode(data),"mac":mac})
    ))
}

/// What the note says about a location. For one connected in the web page it changes with the
/// sign-in; kits from before those were included do not count.
fn mark(config: &Config, location: &str) -> String {
    hex::encode(security::hmac_sha256(&config.secret, &backup_connections::recovery_mark(config, location)))
}
/// The same for an encrypted pool. It has one key for as long as it exists.
fn pool_mark(config: &Config, id: &str) -> String {
    hex::encode(security::hmac_sha256(&config.secret, format!("shnas/recovery-kit/pool/v1\0{id}").as_bytes()))
}
/// Tells the admin page when a kit was made and what it covers, without any secret.
fn remember(config: &Config, content: &Value) -> Result<()> {
    let marks = content["locations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|location| mark(config, location))
        .chain(content["pool_keys"].as_object().into_iter().flat_map(Map::keys).map(|id| pool_mark(config, id)))
        .collect::<Vec<_>>();
    let note = json!({"v":1,"created":content["created"],"locations":marks}).to_string();
    put(&config.root, NOTE, note.as_bytes(), 0o644)
}
/// Whether the last kit can bring this NAS back from every place that holds a backup of it, and open
/// every encrypted pool.
pub fn finding(config: &Config, locations: &[String]) -> Option<(&'static str, Value)> {
    let note = read(&config.root.join(NOTE)).ok().and_then(|text| serde_json::from_slice::<Value>(&text).ok());
    let covered = note
        .as_ref()
        .and_then(|note| note["locations"].as_array())
        .map(|list| list.iter().filter_map(Value::as_str).collect::<Vec<_>>())
        .unwrap_or_default();
    // First, because nothing else can open those disks. For backups there is still this server.
    let pools = encrypted_pools(config).unwrap_or_default();
    if pools.iter().any(|id| !covered.contains(&pool_mark(config, id).as_str())) {
        return Some(("recovery-kit-pool", json!({})));
    }
    if locations.is_empty() {
        return None;
    }
    let Some(note) = &note else { return Some(("recovery-kit-missing", json!({}))) };
    let missing = locations.iter().filter(|location| !covered.contains(&mark(config, location).as_str())).count();
    (missing > 0).then(|| {
        ("recovery-kit-outdated", json!({"locations": missing, "created": note["created"].as_i64().unwrap_or(0)}))
    })
}

pub fn check_password(password: &str) -> Result<()> {
    if password.chars().count() < MIN_PASSWORD || password.len() > 1024 || password.contains(['\n', '\r', '\0']) {
        bail!("recovery-kit-password-short")
    }
    Ok(())
}
pub async fn make(config: &Config, admin: &SessionUser, password: Zeroizing<String>) -> Result<Value> {
    check_password(&password)?;
    let mut all = settings(std::env::vars())?;
    all.insert("NAS_SECRET".into(), json!(written(std::str::from_utf8(&config.secret)?)?));
    all.extend(backup_keys(config, PATIENCE).await?);
    let (config, actor) = (config.clone(), admin.id.clone());
    tokio::task::spawn_blocking(move || {
        let content = content(&config, all)?;
        let kit = lock(&content, &password)?;
        remember(&config, &content)?;
        let count = content["locations"].as_array().map_or(0, Vec::len);
        mutations::audit_event(&config, &actor, "recovery_kit.created", "", json!({"locations":count}))?;
        Ok(json!({"v":1,"kit":kit,"locations":count}))
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    #[test]
    fn settings_of_the_nas_are_written_so_that_an_env_file_reads_them_back() {
        let all = settings(
            [
                ("NAS_SECRET", "ab+/="),
                ("NAS_TOTP_KEYRING", r#"{"1":"k"}"#),
                ("NAS_LDAP_USER_FILTER", "(uid={username})"),
                ("NAS_OIDC_ISSUER", ""),
                ("NAS_DATA_ROOT", "/data"),
                ("NAS_OFFICE_JWT_SECRET", "of-this-machine"),
                ("PATH", "/bin"),
            ]
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .into_iter(),
        )
        .unwrap();
        assert_eq!(
            Value::Object(all),
            json!({"NAS_SECRET":"ab+/=","NAS_TOTP_KEYRING":r#"'{"1":"k"}'"#,"NAS_LDAP_USER_FILTER":"'(uid={username})'"})
        );
        for value in ["it's", "two\nlines"] {
            assert!(written(value).is_err(), "{value}");
        }
    }

    #[tokio::test]
    async fn only_the_maintenance_service_can_answer_and_nothing_stays_behind() {
        let root = tempfile::tempdir().unwrap();
        let config = Config::test(root.path());
        let missing = backup_keys(&config, Duration::from_millis(50)).await.unwrap_err();
        assert_eq!(missing.to_string(), "recovery-kit-service-unavailable");
        let desk = root.path().join(DESK);
        assert_eq!(fs::metadata(&desk).unwrap().mode() & 0o777, 0o700);
        assert_eq!(fs::read_dir(&desk).unwrap().count(), 0);

        let (service, stop) = (config.clone(), Arc::new(AtomicBool::new(false)));
        let stopped = stop.clone();
        let seen = std::thread::spawn(move || {
            let desk = service.root.join(DESK);
            let mut seen = Vec::new();
            while !stopped.load(Ordering::SeqCst) {
                for entry in fs::read_dir(&desk).unwrap().flatten() {
                    seen.extend(read(&entry.path()).unwrap_or_default());
                }
                // Neither is ours to answer, and neither may hold up the one that is.
                let _ = std::os::unix::fs::symlink("/etc/passwd", desk.join(format!("{}.ask", uuid::Uuid::nil())));
                let _ = fs::write(desk.join(format!("{}.ask", uuid::Uuid::new_v4())), "not sealed with the secret");
                answer(&service, |name| Some(format!("value-of-{name}")));
                std::thread::sleep(Duration::from_millis(20));
            }
            seen
        });
        let keys = backup_keys(&config, Duration::from_secs(30)).await;
        stop.store(true, Ordering::SeqCst);
        let (keys, seen) = (keys.unwrap(), seen.join().unwrap());
        assert_eq!(keys["NAS_BACKUP_KEK"], "value-of-NAS_BACKUP_KEK");
        assert_eq!(keys.len(), 3);
        assert!(!seen.windows(8).any(|part| part == b"value-of"), "keys are never on the disk in the clear");
        assert!(
            !fs::read_dir(&desk)
                .unwrap()
                .flatten()
                .any(|entry| entry.path().extension().is_some_and(|x| x == "answer"))
        );
    }

    #[test]
    fn a_question_from_someone_without_the_secret_is_not_answered() {
        let root = tempfile::tempdir().unwrap();
        let config = Config::test(root.path());
        let desk = root.path().join(DESK);
        fs::create_dir(&desk).unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        fs::write(desk.join(format!("{id}.ask")), seal(&[7; 32], &id, &[1; 32]).unwrap()).unwrap();
        answer(&config, |_| Some("key".into()));
        assert_eq!(fs::read_dir(&desk).unwrap().count(), 0);
    }

    #[test]
    fn short_passwords_are_refused() {
        assert!(check_password("eleven char").is_err());
        assert!(check_password("열두 글자가 넘는 비밀번호").is_ok());
    }
}
