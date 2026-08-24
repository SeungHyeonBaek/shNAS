use anyhow::{bail, Context, Result};
use std::{env, net::IpAddr, path::{Path,PathBuf}, sync::Arc};

#[derive(Clone, Debug)]
pub struct Config {
    pub root: PathBuf,
    pub db: PathBuf,
    pub static_root: PathBuf,
    pub host: IpAddr,
    pub port: u16,
    pub secret: Arc<Vec<u8>>,
    pub session_ttl: i64,
    pub device_ttl: i64,
    pub max_upload: u64,
    pub default_quota_admin: u64,
    pub default_quota_user: u64,
    pub total_quota_bytes: u64,
    pub trusted_proxies: Arc<Vec<String>>,
    pub bootstrap_token: Arc<String>,
    pub totp_keyring: Arc<String>,
    pub totp_active_version: i64,
    pub password_max_age: i64,
    pub trash_ttl_days: i64,
    pub version_keep: i64,
    pub version_ttl_days: i64,
    pub shared_ttl_max: i64,
    pub shared_ttl_default: i64,
    pub upload_publish_attempts: u64,
    pub upload_public_base: Arc<String>,
    pub share_unlock_ttl: i64,
    pub share_rate_limit: usize,
    pub share_failed_max_keys: usize,
}

fn env_i64(name: &str, default: i64) -> Result<i64> {
    Ok(match env::var(name) { Ok(v) => v.parse().with_context(|| format!("invalid {name}"))?, Err(_) => default })
}
fn env_u64(name: &str, default: u64) -> Result<u64> {
    Ok(match env::var(name) { Ok(v) => v.parse().with_context(|| format!("invalid {name}"))?, Err(_) => default })
}

impl Config {
    pub fn load() -> Result<Self> {
        let root = PathBuf::from(env::var("NAS_ROOT").unwrap_or_else(|_| "./data".into()));
        let db = PathBuf::from(env::var("NAS_DB").unwrap_or_else(|_| root.join(".shnas.db").to_string_lossy().into_owned()));
        let static_root = PathBuf::from(env::var("NAS_STATIC").unwrap_or_else(|_| "/app/web".into()));
        let host: IpAddr = env::var("NAS_HOST").unwrap_or_else(|_| "0.0.0.0".into()).parse()?;
        let port: u16 = env::var("NAS_PORT").unwrap_or_else(|_| "8080".into()).parse()?;
        let secret = env::var("NAS_SECRET").unwrap_or_default();
        if secret.is_empty() { bail!("missing-nas-secret"); }
        if secret == "dev-secret-change-me" { bail!("insecure-nas-secret"); }
        let trusted_proxies = env::var("NAS_TRUSTED_PROXIES").unwrap_or_else(|_| "127.0.0.1,::1".into())
            .split(',').map(str::trim).filter(|v| !v.is_empty()).map(ToOwned::to_owned).collect();
        let upload_public_base=env::var("NAS_UPLOAD_PUBLIC_BASE").unwrap_or_default().trim_end_matches('/').to_owned();
        if !upload_public_base.is_empty(){let parsed=url::Url::parse(&upload_public_base).context("invalid NAS_UPLOAD_PUBLIC_BASE")?;if parsed.scheme()!="https"||parsed.host_str().is_none()||!matches!(parsed.path(),""|"/")||parsed.query().is_some()||parsed.fragment().is_some()||!parsed.username().is_empty()||parsed.password().is_some(){bail!("invalid-upload-public-base")}}
        Ok(Self {
            root,
            db,
            static_root,
            host,
            port,
            secret: Arc::new(secret.into_bytes()),
            session_ttl: env_i64("NAS_SESSION_TTL", 43_200)?,
            device_ttl: env_i64("NAS_DEVICE_TRUST_TTL", 90 * 86_400)?.max(86_400),
            max_upload: env_u64("NAS_MAX_UPLOAD", 10 * 1024 * 1024 * 1024)?,
            default_quota_admin: env_u64("NAS_DEFAULT_QUOTA_ADMIN", 50 * 1024 * 1024 * 1024)?,
            default_quota_user: env_u64("NAS_DEFAULT_QUOTA_USER", 20 * 1024 * 1024 * 1024)?,
            total_quota_bytes: env_u64("NAS_TOTAL_QUOTA_BYTES", 100 * 1024 * 1024 * 1024)?,
            trusted_proxies: Arc::new(trusted_proxies),
            bootstrap_token: Arc::new(env::var("NAS_BOOTSTRAP_TOKEN").unwrap_or_default()),
            totp_keyring: Arc::new(env::var("NAS_TOTP_KEYRING").unwrap_or_default()),
            totp_active_version: env_i64("NAS_TOTP_ACTIVE_KEY_VERSION", 1)?,
            password_max_age: env_i64("NAS_PASSWORD_MAX_AGE", 0)?,
            trash_ttl_days: env_i64("NAS_TRASH_TTL_DAYS", 30)?,
            version_keep: env_i64("NAS_VERSION_KEEP", 10)?,
            version_ttl_days: env_i64("NAS_VERSION_TTL_DAYS", 90)?,
            shared_ttl_max: env_i64("NAS_SHARED_TTL_MAX", 86_400)?,
            shared_ttl_default: env_i64("NAS_SHARED_TTL_DEFAULT", 1_800)?,
            upload_publish_attempts: env_u64("NAS_UPLOAD_PUBLISH_ATTEMPTS", 64)?,
            upload_public_base: Arc::new(upload_public_base),
            share_unlock_ttl: env_i64("NAS_SHARE_UNLOCK_TTL", 1_800)?.max(60),
            share_rate_limit: env_u64("NAS_SHARE_RATE_LIMIT", 5)? as usize,
            share_failed_max_keys: env_u64("NAS_SHARE_RATE_MAX_KEYS", 10_000)? as usize,
        })
    }

    #[cfg(test)]
    pub fn test(root:&Path)->Self{Self{root:root.to_path_buf(),db:root.join(".shnas.db"),static_root:root.join("web"),host:"127.0.0.1".parse().unwrap(),port:0,secret:Arc::new(b"shnas-test-secret-material".to_vec()),session_ttl:3600,device_ttl:86400,max_upload:1024*1024*1024,default_quota_admin:0,default_quota_user:0,total_quota_bytes:0,trusted_proxies:Arc::new(Vec::new()),bootstrap_token:Arc::new(String::new()),totp_keyring:Arc::new(String::new()),totp_active_version:1,password_max_age:0,trash_ttl_days:30,version_keep:10,version_ttl_days:90,shared_ttl_max:86400,shared_ttl_default:1800,upload_publish_attempts:64,upload_public_base:Arc::new(String::new()),share_unlock_ttl:1800,share_rate_limit:5,share_failed_max_keys:1000}}
}
