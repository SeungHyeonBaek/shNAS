use anyhow::{Context, Result, bail};
use std::{
    env, fmt,
    net::IpAddr,
    path::PathBuf,
    sync::Arc,
};

#[derive(Clone)]
pub struct OidcConfig {
    pub issuer: String,
    pub client_id: String,
    pub client_secret: Arc<String>,
    pub redirect_uri: String,
    pub label: String,
    pub auto_provision: bool,
    pub required_group: Option<String>,
}

impl fmt::Debug for OidcConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OidcConfig")
            .field("issuer", &self.issuer)
            .field("client_id", &self.client_id)
            .field("client_secret", &"[redacted]")
            .field("redirect_uri", &self.redirect_uri)
            .field("label", &self.label)
            .field("auto_provision", &self.auto_provision)
            .field("required_group", &self.required_group)
            .finish()
    }
}

#[derive(Clone)]
pub struct LdapConfig {
    pub directory_id: String,
    pub url: String,
    pub starttls: bool,
    pub base_dn: String,
    pub bind_dn: String,
    pub bind_password: Arc<String>,
    pub user_filter: String,
    pub id_attribute: String,
    pub username_attribute: String,
    pub display_name_attribute: String,
    pub email_attribute: String,
    pub group_attribute: String,
    pub required_group: Option<String>,
    pub auto_provision: bool,
    pub label: String,
}

impl fmt::Debug for LdapConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LdapConfig")
            .field("directory_id", &self.directory_id)
            .field("url", &self.url)
            .field("starttls", &self.starttls)
            .field("base_dn", &self.base_dn)
            .field("bind_dn", &self.bind_dn)
            .field("bind_password", &"[redacted]")
            .field("user_filter", &self.user_filter)
            .field("id_attribute", &self.id_attribute)
            .field("username_attribute", &self.username_attribute)
            .field("display_name_attribute", &self.display_name_attribute)
            .field("email_attribute", &self.email_attribute)
            .field("group_attribute", &self.group_attribute)
            .field("required_group", &self.required_group)
            .field("auto_provision", &self.auto_provision)
            .field("label", &self.label)
            .finish()
    }
}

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
    pub oidc: Option<Arc<OidcConfig>>,
    pub ldap: Option<Arc<LdapConfig>>,
}

fn env_i64(name: &str, default: i64) -> Result<i64> {
    Ok(match env::var(name) {
        Ok(v) => v.parse().with_context(|| format!("invalid {name}"))?,
        Err(_) => default,
    })
}
fn env_u64(name: &str, default: u64) -> Result<u64> {
    Ok(match env::var(name) {
        Ok(v) => v.parse().with_context(|| format!("invalid {name}"))?,
        Err(_) => default,
    })
}

fn env_bool(name: &str, default: bool) -> Result<bool> {
    let Ok(raw) = env::var(name) else { return Ok(default) };
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => bail!("invalid {name}"),
    }
}

fn oidc_config() -> Result<Option<Arc<OidcConfig>>> {
    let issuer = env::var("NAS_OIDC_ISSUER").unwrap_or_default().trim().to_owned();
    let client_id = env::var("NAS_OIDC_CLIENT_ID").unwrap_or_default().trim().to_owned();
    let client_secret = env::var("NAS_OIDC_CLIENT_SECRET").unwrap_or_default();
    let redirect_uri = env::var("NAS_OIDC_REDIRECT_URI").unwrap_or_default().trim().to_owned();
    let label = env::var("NAS_OIDC_LABEL").unwrap_or_else(|_| "Single sign-on".into()).trim().to_owned();
    let required_group =
        env::var("NAS_OIDC_REQUIRED_GROUP").ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
    build_oidc_config(
        issuer,
        client_id,
        client_secret,
        redirect_uri,
        label,
        env_bool("NAS_OIDC_AUTO_PROVISION", false)?,
        required_group,
    )
}

fn build_oidc_config(
    issuer: String,
    client_id: String,
    client_secret: String,
    redirect_uri: String,
    label: String,
    auto_provision: bool,
    required_group: Option<String>,
) -> Result<Option<Arc<OidcConfig>>> {
    if issuer.is_empty() && client_id.is_empty() && client_secret.is_empty() && redirect_uri.is_empty() {
        return Ok(None);
    }
    if issuer.is_empty() || client_id.is_empty() || client_secret.is_empty() || redirect_uri.is_empty() {
        bail!("incomplete-oidc-configuration")
    }
    if issuer.len() > 2048
        || redirect_uri.len() > 2048
        || client_id.len() > 512
        || client_id.chars().any(char::is_control)
        || client_secret.len() > 4096
        || client_secret.chars().any(char::is_control)
    {
        bail!("invalid-oidc-client")
    }
    let issuer_url = url::Url::parse(&issuer).context("invalid NAS_OIDC_ISSUER")?;
    if issuer_url.scheme() != "https"
        || issuer_url.host_str().is_none()
        || issuer_url.query().is_some()
        || issuer_url.fragment().is_some()
        || !issuer_url.username().is_empty()
        || issuer_url.password().is_some()
    {
        bail!("invalid-oidc-issuer")
    }
    let redirect = url::Url::parse(&redirect_uri).context("invalid NAS_OIDC_REDIRECT_URI")?;
    if redirect.scheme() != "https"
        || redirect.host_str().is_none()
        || redirect.path() != "/api/v2/oidc/callback"
        || redirect.query().is_some()
        || redirect.fragment().is_some()
        || !redirect.username().is_empty()
        || redirect.password().is_some()
    {
        bail!("invalid-oidc-redirect-uri")
    }
    if label.is_empty() || label.chars().count() > 64 || label.chars().any(char::is_control) {
        bail!("invalid-oidc-label")
    }
    if required_group.as_ref().is_some_and(|v| v.chars().count() > 255 || v.chars().any(char::is_control)) {
        bail!("invalid-oidc-required-group")
    }
    Ok(Some(Arc::new(OidcConfig {
        issuer,
        client_id,
        client_secret: Arc::new(client_secret),
        redirect_uri,
        label,
        auto_provision,
        required_group,
    })))
}

fn ldap_attr(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.as_bytes()[0].is_ascii_alphabetic()
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b';'))
}

fn ldap_config() -> Result<Option<Arc<LdapConfig>>> {
    let directory_id = env::var("NAS_LDAP_DIRECTORY_ID").unwrap_or_default().trim().to_owned();
    let url = env::var("NAS_LDAP_URL").unwrap_or_default().trim().to_owned();
    let base_dn = env::var("NAS_LDAP_BASE_DN").unwrap_or_default().trim().to_owned();
    let user_filter = env::var("NAS_LDAP_USER_FILTER").unwrap_or_default().trim().to_owned();
    let starttls = env_bool("NAS_LDAP_STARTTLS", false)?;
    let bind_dn = env::var("NAS_LDAP_BIND_DN").unwrap_or_default().trim().to_owned();
    let bind_password = env::var("NAS_LDAP_BIND_PASSWORD").unwrap_or_default();
    let required_group =
        env::var("NAS_LDAP_REQUIRED_GROUP").ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
    let auto_provision = env_bool("NAS_LDAP_AUTO_PROVISION", false)?;
    if directory_id.is_empty() && url.is_empty() && base_dn.is_empty() && user_filter.is_empty() {
        if starttls || !bind_dn.is_empty() || !bind_password.is_empty() || required_group.is_some() || auto_provision {
            bail!("incomplete-ldap-configuration")
        }
        return Ok(None);
    }
    if directory_id.is_empty() || url.is_empty() || base_dn.is_empty() || user_filter.is_empty() {
        bail!("incomplete-ldap-configuration")
    }
    let id_attribute = env::var("NAS_LDAP_ID_ATTRIBUTE").unwrap_or_else(|_| "entryUUID".into()).trim().to_owned();
    let username_attribute = env::var("NAS_LDAP_USERNAME_ATTRIBUTE").unwrap_or_else(|_| "uid".into()).trim().to_owned();
    let display_name_attribute =
        env::var("NAS_LDAP_DISPLAY_NAME_ATTRIBUTE").unwrap_or_else(|_| "displayName".into()).trim().to_owned();
    let email_attribute = env::var("NAS_LDAP_EMAIL_ATTRIBUTE").unwrap_or_else(|_| "mail".into()).trim().to_owned();
    let group_attribute = env::var("NAS_LDAP_GROUP_ATTRIBUTE").unwrap_or_else(|_| "memberOf".into()).trim().to_owned();
    let label = env::var("NAS_LDAP_LABEL").unwrap_or_else(|_| "Organization directory".into()).trim().to_owned();
    build_ldap_config(LdapConfig {
        directory_id,
        url,
        starttls,
        base_dn,
        bind_dn,
        bind_password: Arc::new(bind_password),
        user_filter,
        id_attribute,
        username_attribute,
        display_name_attribute,
        email_attribute,
        group_attribute,
        required_group,
        auto_provision,
        label,
    })
}

fn build_ldap_config(value: LdapConfig) -> Result<Option<Arc<LdapConfig>>> {
    if value.directory_id.is_empty()
        || value.directory_id.len() > 64
        || !value.directory_id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        bail!("invalid-ldap-directory-id")
    }
    let parsed = url::Url::parse(&value.url).context("invalid NAS_LDAP_URL")?;
    let transport = matches!((parsed.scheme(), value.starttls), ("ldaps", false) | ("ldap", true));
    if !transport
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || !matches!(parsed.path(), "" | "/")
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        bail!("insecure-ldap-transport")
    }
    if value.base_dn.is_empty()
        || value.base_dn.len() > 2048
        || value.base_dn.chars().any(char::is_control)
        || value.bind_dn.len() > 2048
        || value.bind_dn.chars().any(char::is_control)
        || value.bind_password.len() > 4096
        || value.bind_password.chars().any(char::is_control)
    {
        bail!("invalid-ldap-bind-configuration")
    }
    if value.bind_dn.is_empty() != value.bind_password.is_empty() {
        bail!("incomplete-ldap-bind-configuration")
    }
    if value.user_filter.len() > 2048
        || value.user_filter.matches("{username}").count() != 1
        || value.user_filter.chars().any(char::is_control)
    {
        bail!("invalid-ldap-user-filter")
    }
    for attr in [
        &value.id_attribute,
        &value.username_attribute,
        &value.display_name_attribute,
        &value.email_attribute,
        &value.group_attribute,
    ] {
        if !ldap_attr(attr) {
            bail!("invalid-ldap-attribute")
        }
    }
    if value.required_group.as_ref().is_some_and(|group| group.len() > 2048 || group.chars().any(char::is_control)) {
        bail!("invalid-ldap-required-group")
    }
    if value.label.is_empty() || value.label.chars().count() > 64 || value.label.chars().any(char::is_control) {
        bail!("invalid-ldap-label")
    }
    Ok(Some(Arc::new(value)))
}

/// Process-wide handle to the loaded configuration.
///
/// Optional-capability lookups happen deep inside preview and search helpers
/// that were written before the app store existed and do not carry a `Config`.
/// Publishing the loaded config once at startup lets those helpers resolve an
/// installed app without reshaping every signature between them and the caller.
static CURRENT: once_cell::sync::OnceCell<Config> = once_cell::sync::OnceCell::new();

/// Publish `config` as the process-wide handle. Later calls are ignored, so a
/// test that builds its own config cannot be overwritten by another.
pub fn publish(config: &Config) {
    let _ = CURRENT.set(config.clone());
}

/// The published configuration, if startup reached the point of publishing one.
pub fn current() -> Option<Config> {
    CURRENT.get().cloned()
}

impl Config {
    pub fn load() -> Result<Self> {
        let config = Self::from_env()?;
        publish(&config);
        Ok(config)
    }

    fn from_env() -> Result<Self> {
        let root = PathBuf::from(env::var("NAS_ROOT").unwrap_or_else(|_| "./data".into()));
        let db =
            PathBuf::from(env::var("NAS_DB").unwrap_or_else(|_| root.join(".shnas.db").to_string_lossy().into_owned()));
        let static_root = PathBuf::from(env::var("NAS_STATIC").unwrap_or_else(|_| "/app/web".into()));
        let host: IpAddr = env::var("NAS_HOST").unwrap_or_else(|_| "0.0.0.0".into()).parse()?;
        let port: u16 = env::var("NAS_PORT").unwrap_or_else(|_| "8080".into()).parse()?;
        let secret = env::var("NAS_SECRET").unwrap_or_default();
        if secret.is_empty() {
            bail!("missing-nas-secret");
        }
        if secret == "dev-secret-change-me" {
            bail!("insecure-nas-secret");
        }
        let trusted_proxies = env::var("NAS_TRUSTED_PROXIES")
            .unwrap_or_else(|_| "127.0.0.1,::1".into())
            .split(',')
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        let upload_public_base =
            env::var("NAS_UPLOAD_PUBLIC_BASE").unwrap_or_default().trim_end_matches('/').to_owned();
        if !upload_public_base.is_empty() {
            let parsed = url::Url::parse(&upload_public_base).context("invalid NAS_UPLOAD_PUBLIC_BASE")?;
            if parsed.scheme() != "https"
                || parsed.host_str().is_none()
                || !matches!(parsed.path(), "" | "/")
                || parsed.query().is_some()
                || parsed.fragment().is_some()
                || !parsed.username().is_empty()
                || parsed.password().is_some()
            {
                bail!("invalid-upload-public-base")
            }
        }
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
            oidc: oidc_config()?,
            ldap: ldap_config()?,
        })
    }

    #[cfg(test)]
    pub fn test(root: &std::path::Path) -> Self {
        Self {
            root: root.to_path_buf(),
            db: root.join(".shnas.db"),
            static_root: root.join("web"),
            host: "127.0.0.1".parse().unwrap(),
            port: 0,
            secret: Arc::new(b"shnas-test-secret-material".to_vec()),
            session_ttl: 3600,
            device_ttl: 86400,
            max_upload: 1024 * 1024 * 1024,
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
            share_failed_max_keys: 1000,
            oidc: None,
            ldap: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn build(issuer: &str, redirect: &str) -> Result<Option<Arc<OidcConfig>>> {
        build_oidc_config(
            issuer.into(),
            "client".into(),
            "top-secret-value".into(),
            redirect.into(),
            "Company SSO".into(),
            false,
            None,
        )
    }

    #[test]
    fn oidc_config_is_all_or_nothing_https_and_secret_redacted() {
        assert!(
            build_oidc_config(String::new(), String::new(), String::new(), String::new(), "SSO".into(), false, None)
                .unwrap()
                .is_none()
        );
        assert!(
            build_oidc_config(
                "https://id.example".into(),
                "client".into(),
                String::new(),
                "https://nas.example/api/v2/oidc/callback".into(),
                "SSO".into(),
                false,
                None
            )
            .unwrap_err()
            .to_string()
            .contains("incomplete")
        );
        assert!(build("http://id.example", "https://nas.example/api/v2/oidc/callback").is_err());
        assert!(build("https://id.example", "https://nas.example/wrong").is_err());
        assert!(build("https://id.example", "http://nas.example/api/v2/oidc/callback").is_err());
        let value = build("https://id.example/realm", "https://nas.example/api/v2/oidc/callback").unwrap().unwrap();
        let debug = format!("{value:?}");
        assert!(debug.contains("[redacted]"));
        assert!(!debug.contains("top-secret-value"));
    }

    #[test]
    fn ldap_config_requires_encrypted_transport_stable_filter_and_redacts_secret() {
        let base = LdapConfig {
            directory_id: "corp".into(),
            url: "ldaps://ldap.example:636".into(),
            starttls: false,
            base_dn: "dc=example,dc=org".into(),
            bind_dn: "cn=reader,dc=example,dc=org".into(),
            bind_password: Arc::new("directory-secret".into()),
            user_filter: "(&(objectClass=person)(uid={username}))".into(),
            id_attribute: "entryUUID".into(),
            username_attribute: "uid".into(),
            display_name_attribute: "displayName".into(),
            email_attribute: "mail".into(),
            group_attribute: "memberOf".into(),
            required_group: None,
            auto_provision: false,
            label: "Company directory".into(),
        };
        let built = build_ldap_config(base.clone()).unwrap().unwrap();
        let debug = format!("{built:?}");
        assert!(debug.contains("[redacted]"));
        assert!(!debug.contains("directory-secret"));
        let mut plain = base.clone();
        plain.url = "ldap://ldap.example:389".into();
        assert!(build_ldap_config(plain).unwrap_err().to_string().contains("insecure"));
        let mut starttls = base.clone();
        starttls.url = "ldap://ldap.example:389".into();
        starttls.starttls = true;
        assert!(build_ldap_config(starttls).is_ok());
        let mut filter = base.clone();
        filter.user_filter = "(uid=*)".into();
        assert!(build_ldap_config(filter).unwrap_err().to_string().contains("filter"));
        let mut partial = base;
        partial.bind_password = Arc::new(String::new());
        assert!(build_ldap_config(partial).unwrap_err().to_string().contains("incomplete"));
    }
}
