//! Open Cloud Mesh (OCM) federation: server-to-server sharing.
//!
//! Trust model is allowlist-only. An administrator registers a peer domain
//! before any federated share can be sent to it or accepted from it. OCM's
//! inbound endpoints (/shares, /invite-accepted) carry no session
//! authentication by protocol design, so an open deployment would let any host
//! on the internet push share notifications at us. Requiring a registered peer
//! keeps the inbound surface closed by default, which suits a self-hosted NAS.
//!
//! Protocol references: IETF draft-ietf-ocm-open-cloud-mesh-00 and the cs3org
//! OCM-API. Discovery is served at /.well-known/ocm with the legacy
//! /ocm-provider alias retained for older implementations.
use crate::{
    auth::{self, SessionUser},
    config::Config,
    db, files, http_clients, paths, security,
};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    fs,
    net::IpAddr,
    path::{Path, PathBuf},
    time::Duration,
};
use url::{Host, Url};

pub const API_VERSION: &str = "1.1.0";
const PROVIDER_NAME: &str = "shNAS";
const DISCOVERY_LIMIT: usize = 64 * 1024;
pub const PAYLOAD_MAX: usize = 64 * 1024;
const INVITE_TTL: i64 = 7 * 86400;
const NAME_MAX: usize = 255;
const ADDRESS_MAX: usize = 255;

/// Feature flag. Every federation surface refuses cleanly while disabled.
pub fn feature_enabled(config: &Config) -> Result<bool> {
    let conn = db::open_readonly(&config.db)?;
    Ok(conn.query_row("SELECT COALESCE((SELECT enabled FROM feature_flags WHERE name='federation'),0)", [], |row| {
        row.get::<_, i64>(0)
    })? != 0)
}

pub fn require_feature(config: &Config) -> Result<()> {
    if !feature_enabled(config)? {
        bail!("federation-disabled")
    }
    Ok(())
}

/// Lab/LAN escape hatches. Both default to off.
///
/// Federation normally requires https to a public, dotted domain. Two NAS boxes
/// on one LAN or a VPN mesh are a real deployment shape, so an operator can opt
/// into private-range peers. Peers still have to be allowlisted, and the cloud
/// metadata range stays blocked either way, because no legitimate peer lives
/// there. Plaintext is a separate, louder opt-in: the sharedSecret crosses the
/// wire, so it is only defensible on a trusted link.
/// The two operator opt-ins, resolved once into a value. Passing this explicitly
/// keeps the policy checks pure, so the tests never have to mutate std::env,
/// which is global to the whole test binary and races under parallel runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeerPolicy {
    pub private: bool,
    pub plaintext: bool,
}

impl PeerPolicy {
    /// Production default: https only, public addresses only.
    #[cfg(test)]
    pub const STRICT: Self = Self { private: false, plaintext: false };

    fn from_env() -> Self {
        Self {
            private: std::env::var("NAS_FEDERATION_ALLOW_PRIVATE_PEERS").ok().as_deref() == Some("1"),
            plaintext: std::env::var("NAS_FEDERATION_ALLOW_PLAINTEXT_PEERS").ok().as_deref() == Some("1"),
        }
    }
}

#[cfg(test)]
fn allow_private_peers() -> bool {
    PeerPolicy::from_env().private
}

fn allow_plaintext_peers() -> bool {
    PeerPolicy::from_env().plaintext
}

/// Plaintext peers are an explicit operator opt-in in every build, including
/// tests. Baking a cfg(test) exception in here would make the production
/// https-only default impossible to assert.
fn plaintext_ok() -> bool {
    allow_plaintext_peers()
}

fn allow_url_with(url: &Url, policy: PeerPolicy) -> bool {
    if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return false;
    }
    let plaintext = policy.plaintext;
    let Some(host) = url.host() else { return false };
    match host {
        Host::Ipv4(ip) => plaintext && url.scheme() == "http" && ip.is_loopback(),
        Host::Ipv6(_) => false,
        Host::Domain(name) => {
            if name.is_empty() || name.len() > ADDRESS_MAX {
                return false;
            }
            if !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-')) {
                return false;
            }
            if let Ok(ip) = name.parse::<IpAddr>() {
                return plaintext && url.scheme() == "http" && ip.is_loopback();
            }
            if name == "localhost" {
                return plaintext && url.scheme() == "http";
            }
            let scheme_ok = url.scheme() == "https" || (plaintext && url.scheme() == "http");
            name.contains('.') && !name.ends_with('.') && scheme_ok
        }
    }
}

pub fn endpoint(raw: &str) -> Result<Url> {
    endpoint_with(raw, PeerPolicy::from_env())
}

fn endpoint_with(raw: &str, policy: PeerPolicy) -> Result<Url> {
    let url = Url::parse(raw).context("federation-invalid-url")?;
    if !allow_url_with(&url, policy) {
        bail!("federation-insecure-endpoint")
    }
    Ok(url)
}

/// True when an address is safe to connect to. Blocks loopback, private,
/// link-local (including cloud metadata at 169.254.169.254), CGNAT and
/// unspecified ranges.
pub fn global_address(ip: IpAddr) -> bool {
    global_address_with(ip, PeerPolicy::from_env())
}

fn global_address_with(ip: IpAddr, policy: PeerPolicy) -> bool {
    // Never reachable, in any mode: no OCM peer lives on loopback, on the
    // 169.254.169.254 cloud metadata service, or on a multicast address.
    let never = match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback() || v4.is_link_local() || v4.is_broadcast() || v4.is_unspecified() || v4.is_multicast()
        }
        IpAddr::V6(v6) => {
            v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    };
    if never {
        return false;
    }
    if policy.private {
        return true;
    }
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                || o[0] == 0
                || (o[0] == 100 && (64..128).contains(&o[1]))
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                || (o[0] == 198 && (18..20).contains(&o[1]))
                || o[0] >= 240)
        }
        IpAddr::V6(v6) => {
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
                || v6.to_ipv4_mapped().is_some_and(|m| !global_address_with(IpAddr::V4(m), policy)))
        }
    }
}

/// An address on the internet, whatever this server allows for other NAS.
pub fn public_address(ip: IpAddr) -> bool {
    global_address_with(ip, PeerPolicy { private: false, plaintext: false })
}

/// Resolve the target and refuse non-global addresses before connecting, so an
/// allowlisted domain that resolves inward (DNS rebinding, split-horizon DNS)
/// cannot be used to reach internal services. `http_clients::peer` applies the
/// same rule to the address it really connects to; this gives the clear error.
pub async fn assert_public_target(url: &Url) -> Result<()> {
    if cfg!(test) {
        return Ok(());
    }
    let host = url.host_str().context("federation-invalid-url")?;
    let port = url.port_or_known_default().unwrap_or(443);
    let mut resolved = 0usize;
    for address in tokio::net::lookup_host((host, port)).await.context("federation-dns-failed")? {
        resolved += 1;
        if !global_address(address.ip()) {
            bail!("federation-target-not-public")
        }
    }
    if resolved == 0 {
        bail!("federation-dns-empty")
    }
    Ok(())
}

/// An OCM address is user@domain. The domain half identifies the peer.
pub fn split_address(raw: &str) -> Result<(String, String)> {
    let value = raw.trim();
    if value.is_empty() || value.len() > ADDRESS_MAX || value.chars().any(char::is_control) {
        bail!("federation-invalid-address")
    }
    let (user, domain) = value.rsplit_once('@').context("federation-invalid-address")?;
    if user.is_empty() || domain.is_empty() {
        bail!("federation-invalid-address")
    }
    if !user.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+')) {
        bail!("federation-invalid-address")
    }
    Ok((user.to_ascii_lowercase(), normalize_domain(domain)?))
}

pub fn normalize_domain(raw: &str) -> Result<String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    let value = trimmed.strip_prefix("https://").or_else(|| trimmed.strip_prefix("http://")).unwrap_or(&trimmed);
    let value = value.trim_end_matches('/');
    if value.is_empty() || value.len() > ADDRESS_MAX {
        bail!("federation-invalid-domain")
    }
    if value.contains('/') || value.contains('@') {
        bail!("federation-invalid-domain")
    }
    let bare = value.split(':').next().unwrap_or_default();
    if !value.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':')) {
        bail!("federation-invalid-domain")
    }
    if bare.parse::<IpAddr>().is_ok() {
        bail!("federation-invalid-domain")
    }
    if !bare.contains('.') && bare != "localhost" {
        bail!("federation-invalid-domain")
    }
    Ok(value.to_owned())
}

/// Our own OCM provider domain, used to build owner/sender addresses.
pub fn local_domain(config: &Config) -> Result<String> {
    if let Ok(value) = std::env::var("NAS_FEDERATION_DOMAIN") {
        if !value.trim().is_empty() {
            return normalize_domain(&value);
        }
    }
    let base = config.upload_public_base.as_str().trim().to_owned();
    let base = if base.is_empty() { crate::public_origin::configured().unwrap_or_default() } else { base };
    if base.trim().is_empty() {
        bail!("federation-local-domain-unset")
    }
    let url = Url::parse(&base).context("federation-local-domain-invalid")?;
    let host = url.host_str().context("federation-local-domain-invalid")?;
    Ok(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_ascii_lowercase(),
    })
}

pub fn local_address(config: &Config, username: &str) -> Result<String> {
    Ok(format!("{}@{}", username.to_ascii_lowercase(), local_domain(config)?))
}

fn scheme_for(_domain: &str) -> &'static str {
    if plaintext_ok() { "http" } else { "https" }
}

// ---------------------------------------------------------------- discovery

/// Discovery document for GET /.well-known/ocm and the /ocm-provider alias.
///
/// Advertises only what this server actually implements. A sender is required
/// by spec to restrict itself to advertised resource/share/protocol
/// combinations, so over-advertising here would cause real interop failures.
pub fn discovery_document(config: &Config) -> Value {
    let enabled = feature_enabled(config).unwrap_or(false);
    let domain = local_domain(config).unwrap_or_default();
    let scheme = if plaintext_ok() { "http" } else { "https" };
    json!({
        "enabled":enabled,
        "apiVersion":API_VERSION,
        "endPoint":format!("{scheme}://{domain}/ocm"),
        "provider":PROVIDER_NAME,
        "resourceTypes":[{
            "name":"file",
            "shareTypes":["user"],
            "protocols":{"webdav":"/ocm/dav/"}
        }]
    })
}

#[derive(Debug, Clone)]
pub struct PeerDiscovery {
    pub api_version: String,
    pub end_point: String,
    pub provider: String,
    pub enabled: bool,
    pub webdav_root: String,
}

fn parse_discovery(doc: &Value) -> Result<PeerDiscovery> {
    let enabled = doc.get("enabled").and_then(Value::as_bool).unwrap_or(false);
    let api_version = doc.get("apiVersion").and_then(Value::as_str).unwrap_or_default().to_owned();
    let end_point = doc.get("endPoint").and_then(Value::as_str).unwrap_or_default().trim_end_matches('/').to_owned();
    let provider = doc.get("provider").and_then(Value::as_str).unwrap_or_default().to_owned();
    if end_point.is_empty() {
        bail!("federation-peer-endpoint-missing")
    }
    endpoint(&end_point)?;
    if api_version.len() > 32 || provider.len() > NAME_MAX {
        bail!("federation-peer-metadata-invalid")
    }
    // The peer must advertise a resourceType we can actually use.
    let types = doc.get("resourceTypes").and_then(Value::as_array).cloned().unwrap_or_default();
    for entry in &types {
        if entry.get("name").and_then(Value::as_str) != Some("file") {
            continue;
        }
        let share_types = entry.get("shareTypes").and_then(Value::as_array).cloned().unwrap_or_default();
        if !share_types.iter().any(|v| v.as_str() == Some("user")) {
            continue;
        }
        let protocols = entry.get("protocols");
        let webdav_root = match protocols.and_then(|p| p.get("webdav")) {
            Some(Value::String(root)) => root.clone(),
            Some(Value::Object(map)) => map.get("uri").and_then(Value::as_str).unwrap_or("/").to_owned(),
            _ => continue,
        };
        if webdav_root.len() > NAME_MAX {
            bail!("federation-peer-metadata-invalid")
        }
        return Ok(PeerDiscovery { api_version, end_point, provider, enabled, webdav_root });
    }
    bail!("federation-peer-protocol-unsupported")
}

async fn fetch_json(url: &Url) -> Result<Value> {
    assert_public_target(url).await?;
    let response = http_clients::peer()
        .get(url.clone())
        .header("accept", "application/json")
        .timeout(Duration::from_secs(15))
        .send()
        .await?;
    if !response.status().is_success() {
        bail!("federation-discovery-status")
    }
    if response.content_length().is_some_and(|len| len > DISCOVERY_LIMIT as u64) {
        bail!("federation-discovery-too-large")
    }
    let body = response.bytes().await?;
    if body.len() > DISCOVERY_LIMIT {
        bail!("federation-discovery-too-large")
    }
    Ok(serde_json::from_slice(&body)?)
}

/// Resolve a peer's OCM API location. Tries the current well-known path first
/// and falls back to the legacy path, per OCM 1.2 compatibility guidance.
pub async fn discover(domain: &str) -> Result<PeerDiscovery> {
    let domain = normalize_domain(domain)?;
    let scheme = scheme_for(&domain);
    let mut last = None;
    for path in ["/.well-known/ocm", "/ocm-provider"] {
        let url = endpoint(&format!("{scheme}://{domain}{path}"))?;
        match fetch_json(&url).await.and_then(|doc| parse_discovery(&doc)) {
            Ok(found) => return Ok(found),
            Err(error) => last = Some(error),
        }
    }
    Err(last.unwrap_or_else(|| anyhow::anyhow!("federation-discovery-failed")))
}

// -------------------------------------------------------------------- peers

pub fn list_peers(config: &Config) -> Result<Value> {
    // Consistent with every other federation surface: nothing is enumerable
    // while the feature is disabled.
    require_feature(config)?;
    let conn = db::open_readonly(&config.db)?;
    let mut stmt=conn.prepare("SELECT domain,display_name,api_version,end_point,inbound_enabled,outbound_enabled,created,last_seen FROM federation_peers ORDER BY domain")?;
    let rows=stmt.query_map([],|r|Ok(json!({
        "domain":r.get::<_,String>(0)?,"display_name":r.get::<_,String>(1)?,"api_version":r.get::<_,String>(2)?,
        "end_point":r.get::<_,String>(3)?,"inbound_enabled":r.get::<_,i64>(4)?!=0,"outbound_enabled":r.get::<_,i64>(5)?!=0,
        "created":r.get::<_,i64>(6)?,"last_seen":r.get::<_,i64>(7)?
    })))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(
        json!({"v":1,"enabled":feature_enabled(config)?,"local_domain":local_domain(config).unwrap_or_default(),"peers":rows}),
    )
}

/// Register or update an allowlisted peer. Discovery is probed so a bad domain
/// fails at registration time rather than at first share.
pub async fn upsert_peer(config: &Config, actor: &SessionUser, body: &Value) -> Result<Value> {
    require_feature(config)?;
    if actor.role != "admin" {
        bail!("forbidden")
    }
    let domain = normalize_domain(body.get("domain").and_then(Value::as_str).unwrap_or_default())?;
    if domain == local_domain(config)? {
        bail!("federation-peer-is-self")
    }
    let inbound = body.get("inbound_enabled").and_then(Value::as_bool).unwrap_or(true);
    let outbound = body.get("outbound_enabled").and_then(Value::as_bool).unwrap_or(true);
    let found = discover(&domain).await?;
    if !found.enabled {
        bail!("federation-peer-disabled")
    }
    let now = auth::now();
    let conn = db::open(&config.db)?;
    conn.execute(
        "INSERT INTO federation_peers(domain,display_name,api_version,end_point,webdav_root,inbound_enabled,outbound_enabled,created,last_seen)
         VALUES(?,?,?,?,?,?,?,?,?)
         ON CONFLICT(domain) DO UPDATE SET display_name=excluded.display_name,api_version=excluded.api_version,
           end_point=excluded.end_point,webdav_root=excluded.webdav_root,inbound_enabled=excluded.inbound_enabled,
           outbound_enabled=excluded.outbound_enabled,last_seen=excluded.last_seen",
        params![domain,found.provider,found.api_version,found.end_point,found.webdav_root,inbound as i64,outbound as i64,now,now],
    )?;
    audit(
        &conn,
        Some(&actor.id),
        "federation.peer.registered",
        &domain,
        json!({"end_point":found.end_point,"api_version":found.api_version}),
    )?;
    Ok(json!({"v":1,"peer":{"domain":domain,"api_version":found.api_version,"end_point":found.end_point,
        "provider":found.provider,"inbound_enabled":inbound,"outbound_enabled":outbound}}))
}

pub fn remove_peer(config: &Config, actor: &SessionUser, domain: &str) -> Result<Value> {
    require_feature(config)?;
    if actor.role != "admin" {
        bail!("forbidden")
    }
    let domain = normalize_domain(domain)?;
    let conn = db::open(&config.db)?;
    let affected = conn.execute("DELETE FROM federation_peers WHERE domain=?", params![domain])?;
    if affected == 0 {
        bail!("not-found")
    }
    audit(&conn, Some(&actor.id), "federation.peer.removed", &domain, json!({}))?;
    Ok(json!({"v":1,"removed":true,"domain":domain}))
}

#[derive(Debug, Clone)]
struct Peer {
    end_point: String,
    api_version: String,
    inbound: bool,
    outbound: bool,
}

fn peer(conn: &Connection, domain: &str) -> Result<Peer> {
    conn.query_row(
        "SELECT end_point,api_version,inbound_enabled,outbound_enabled FROM federation_peers WHERE domain=?",
        params![domain],
        |r| {
            Ok(Peer {
                end_point: r.get(0)?,
                api_version: r.get(1)?,
                inbound: r.get::<_, i64>(2)? != 0,
                outbound: r.get::<_, i64>(3)? != 0,
            })
        },
    )
    .optional()?
    .context("federation-peer-unknown")
}

fn audit(conn: &Connection, actor: Option<&str>, action: &str, path: &str, detail: Value) -> Result<()> {
    conn.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,?,?,?,?)",
        params![actor, action, path, serde_json::to_string(&detail).unwrap_or_else(|_| "{}".into()), auth::now()],
    )?;
    Ok(())
}

// ----------------------------------------------------------------- outgoing

/// Send a local file or folder to a user on an allowlisted peer.
///
/// The sharedSecret we mint is the peer's bearer credential for pulling the
/// data back over WebDAV. It is stored hashed and never written to the audit
/// log.
pub async fn create_outgoing(config: &Config, user: &SessionUser, body: &Value) -> Result<Value> {
    require_feature(config)?;
    if user.guest {
        bail!("forbidden")
    }
    let (remote_user, domain) = split_address(body.get("share_with").and_then(Value::as_str).unwrap_or_default())?;
    let scope = body.get("scope").and_then(Value::as_str).unwrap_or("home");
    let raw_path = body.get("path").and_then(Value::as_str).unwrap_or_default();
    let permissions = body.get("permissions").and_then(Value::as_str).unwrap_or("read");
    // What is given can only be read, so a promise to write would be a false one.
    if permissions != "read" {
        bail!("federation-invalid-permissions")
    }
    if domain == local_domain(config)? {
        bail!("federation-peer-is-self")
    }

    let root = auth::scope_root(config, user, scope)?;
    let path = paths::user_path(&root, raw_path)?;
    let metadata = fs::symlink_metadata(&path).context("not-found")?;
    if metadata.file_type().is_symlink() {
        bail!("not-found")
    }
    let resource_type = if metadata.is_dir() {
        "folder"
    } else if metadata.is_file() {
        "file"
    } else {
        bail!("not-found")
    };
    let relative = files::rel(&path, &root)?;
    if relative.is_empty() || relative == "." {
        bail!("federation-invalid-target")
    }
    let name = Path::new(&relative).file_name().and_then(|v| v.to_str()).unwrap_or_default().to_owned();
    if name.is_empty() || name.len() > NAME_MAX {
        bail!("federation-invalid-target")
    }

    let found = {
        let conn = db::open_readonly(&config.db)?;
        peer(&conn, &domain)?
    };
    if !found.outbound {
        bail!("federation-peer-outbound-disabled")
    }

    let provider_id = security::random_token(16);
    let secret = security::random_token(32);
    let owner = local_address(config, &user.username)?;
    let share_with = format!("{remote_user}@{domain}");
    let dav_scheme = if plaintext_ok() { "http" } else { "https" };
    let payload = json!({
        "shareWith":share_with,
        "name":name,
        "description":"",
        "providerId":provider_id,
        "owner":owner,
        "sender":owner,
        "ownerDisplayName":user.username,
        "senderDisplayName":user.username,
        "shareType":"user",
        "resourceType":resource_type,
        "protocol":{
            "name":"webdav",
            "webdav":{
                "sharedSecret":secret,
                "permissions":["read"],
                "uri":format!("{}://{}/ocm/dav/{}",dav_scheme,local_domain(config)?,provider_id)
            }
        }
    });

    let url = endpoint(&format!("{}/shares", found.end_point))?;
    assert_public_target(&url).await?;
    let response = http_clients::peer().post(url).json(&payload).timeout(Duration::from_secs(20)).send().await?;
    let status = response.status();
    if !status.is_success() {
        let detail = response.text().await.unwrap_or_default();
        bail!("federation-share-rejected:{}:{}", status.as_u16(), detail.chars().take(200).collect::<String>())
    }

    let now = auth::now();
    let conn = db::open(&config.db)?;
    conn.execute(
        "INSERT INTO federation_outgoing_shares(id,owner_id,scope,path,name,resource_type,share_with,peer_domain,permissions,secret_verifier,state,created,updated)
         VALUES(?,?,?,?,?,?,?,?,?,?,'sent',?,?)",
        params![provider_id,user.id,scope,relative,name,resource_type,share_with,domain,permissions,security::password_hash(&secret),now,now],
    )?;
    // Deliberately no shared secret in the audit detail.
    audit(
        &conn,
        Some(&user.id),
        "federation.share.sent",
        &relative,
        json!({"peer":domain,"share_with":share_with,"permissions":permissions,"api_version":found.api_version}),
    )?;
    Ok(json!({"v":1,"share":{"id":provider_id,"share_with":share_with,"name":name,
        "resource_type":resource_type,"permissions":permissions,"state":"sent"}}))
}

pub fn list_outgoing(config: &Config, user: &SessionUser) -> Result<Value> {
    require_feature(config)?;
    let conn = db::open_readonly(&config.db)?;
    let mut stmt=conn.prepare("SELECT id,scope,path,name,resource_type,share_with,peer_domain,permissions,state,created FROM federation_outgoing_shares WHERE owner_id=? AND state<>'revoked' ORDER BY created DESC")?;
    let rows=stmt.query_map(params![user.id],|r|Ok(json!({
        "id":r.get::<_,String>(0)?,"scope":r.get::<_,String>(1)?,"path":r.get::<_,String>(2)?,"name":r.get::<_,String>(3)?,
        "resource_type":r.get::<_,String>(4)?,"share_with":r.get::<_,String>(5)?,"peer_domain":r.get::<_,String>(6)?,
        "permissions":r.get::<_,String>(7)?,"state":r.get::<_,String>(8)?,"created":r.get::<_,i64>(9)?
    })))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({"v":1,"shares":rows}))
}

pub fn revoke_outgoing(config: &Config, user: &SessionUser, id: &str) -> Result<Value> {
    let conn = db::open(&config.db)?;
    let affected=conn.execute("UPDATE federation_outgoing_shares SET state='revoked',secret_verifier='',updated=? WHERE id=? AND owner_id=? AND state<>'revoked'",
        params![auth::now(),id,user.id])?;
    if affected == 0 {
        bail!("not-found")
    }
    audit(&conn, Some(&user.id), "federation.share.revoked", id, json!({}))?;
    Ok(json!({"v":1,"revoked":true}))
}

/// A peer's authorized view of one outgoing share.
#[derive(Debug, Clone)]
pub struct OutgoingGrant {
    pub id: String,
    pub name: String,
    pub root: PathBuf,
    pub resource_type: String,
    /// The folder of the owner this is in, and its name in the antivirus records.
    pub scope_root: PathBuf,
    pub namespace: String,
}

/// Authorize a peer pulling an outgoing share with its sharedSecret. Revoked
/// shares clear the verifier, so a revoked secret can never match again.
///
/// Resolves the owner's scope root the same way an interactive session would,
/// then confirms the shared path still exists and is not a symlink, so a share
/// cannot be redirected outside the owner's storage after the fact.
pub fn authorize_outgoing(config: &Config, provider_id: &str, secret: &str) -> Result<OutgoingGrant> {
    require_feature(config)?;
    let conn = db::open_readonly(&config.db)?;
    let (owner_id,scope,path,name,resource_type,verifier)=conn.query_row(
        "SELECT owner_id,scope,path,name,resource_type,secret_verifier FROM federation_outgoing_shares WHERE id=? AND state<>'revoked'",
        params![provider_id],
        |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,
               r.get::<_,String>(4)?,r.get::<_,String>(5)?)),
    ).optional()?.context("federation-share-unknown")?;
    // Constant-time-ish password verification; empty verifier means revoked.
    if verifier.is_empty() || !security::verify_password(secret, &verifier) {
        bail!("federation-share-unauthorized")
    }
    let owner = load_owner(config, &owner_id)?;
    let root = auth::scope_root(config, &owner, &scope)?;
    let target = paths::user_path(&root, &path)?;
    let metadata = fs::symlink_metadata(&target).context("federation-share-missing")?;
    if metadata.file_type().is_symlink() {
        bail!("federation-share-missing")
    }
    if (resource_type == "folder") != metadata.is_dir() {
        bail!("federation-share-missing")
    }
    let namespace = crate::content_identity::namespace(&owner_id, &scope);
    Ok(OutgoingGrant { id: provider_id.to_owned(), name, root: target, resource_type, scope_root: root, namespace })
}

/// Load the share owner so the peer's request is resolved against exactly the
/// storage that owner would see. Retired or disabled owners stop serving.
fn load_owner(config: &Config, id: &str) -> Result<SessionUser> {
    let conn = db::open_readonly(&config.db)?;
    conn.query_row(
        "SELECT id,username,role,state,quota_bytes,must_change_password,session_epoch,guest,created,COALESCE(password_changed,0),COALESCE(privacy_mode,0),COALESCE(display_name,''),COALESCE(email,''),COALESCE(timezone,''),COALESCE(locale,'') FROM users WHERE id=? AND state NOT IN ('disabled','retired')",
        params![id],
        |r|Ok(SessionUser{id:r.get(0)?,username:r.get(1)?,role:r.get(2)?,state:r.get(3)?,quota_bytes:r.get(4)?,
            must_change_password:r.get::<_,i64>(5)?!=0,session_epoch:r.get(6)?,guest:r.get::<_,i64>(7)?!=0,
            created:r.get(8)?,password_changed:r.get(9)?,privacy_mode:r.get::<_,i64>(10)?!=0,
            display_name:r.get(11)?,email:r.get(12)?,timezone:r.get(13)?,locale:r.get(14)?,
            csrf:String::new(),sid:String::new(),restricted:false,device_id:String::new()}),
    ).optional()?.context("federation-share-owner-unavailable")
}

/// Extract the sharedSecret a peer presents. OCM implementations send it either
/// as HTTP Basic (providerId as the username) or as a bearer token.
pub fn present_secret(header: Option<&str>) -> Option<String> {
    let value = header?.trim();
    if let Some(rest) = value.strip_prefix("Bearer ") {
        let token = rest.trim();
        return (!token.is_empty() && token.len() <= 512).then(|| token.to_owned());
    }
    let rest = value.strip_prefix("Basic ")?;
    let decoded = security::base64_standard_decode(rest.trim())?;
    let text = String::from_utf8(decoded).ok()?;
    let (name, password) = text.split_once(':')?;
    // Some servers put the secret where the user name goes and leave the password empty.
    let password = if password.is_empty() { name } else { password };
    (!password.is_empty() && password.len() <= 512).then(|| password.to_owned())
}

/// Resolve a request path inside an authorized share. The grant root is already
/// the shared file or folder, so a file share only ever serves itself and a
/// folder share is confined below its own root by safe_path.
pub fn resolve_in_grant(grant: &OutgoingGrant, relative: &str) -> Result<PathBuf> {
    let trimmed = relative.trim_matches('/');
    // Refuse traversal explicitly instead of relying only on safe_path, so the
    // intent is local to the federation boundary and returns a stable code.
    if trimmed.split('/').any(|segment| segment == "..") {
        bail!("federation-share-path-invalid")
    }
    if trimmed.contains('\0') || trimmed.len() > 4096 {
        bail!("federation-share-path-invalid")
    }
    if grant.resource_type == "file" {
        if !trimmed.is_empty() {
            bail!("federation-share-path-invalid")
        }
        return Ok(grant.root.clone());
    }
    if trimmed.is_empty() {
        return Ok(grant.root.clone());
    }
    // The listing leaves these names out; asking for one directly must not get it either.
    // Nor does a name that would be one of them when decoded once more.
    let hidden = |path: &str| path.replace('\\', "/").split('/').any(|segment| segment.starts_with('.'));
    let again = percent_encoding::percent_decode_str(trimmed).decode_utf8();
    if hidden(trimmed) || again.is_ok_and(|path| hidden(&path)) {
        bail!("federation-share-path-invalid")
    }
    // The web server has decoded the address already; a % left in it belongs to the name.
    let resolved = paths::safe_path(&grant.root, trimmed)?;
    if fs::symlink_metadata(&resolved).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
        bail!("federation-share-path-invalid")
    }
    Ok(resolved)
}

/// Directory listing for an authorized folder share, used to build the PROPFIND
/// multistatus response. Symlinks and internal state dirs are hidden.
pub fn list_in_grant(path: &Path) -> Result<Vec<(String, bool, u64, i64)>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let metadata = entry.metadata()?;
        if metadata.file_type().is_symlink() || (!metadata.is_file() && !metadata.is_dir()) {
            continue;
        }
        let mtime = metadata
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        entries.push((name, metadata.is_dir(), metadata.len(), mtime));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(entries)
}

fn xml_escape(value: &str) -> String {
    value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

fn href_encode(value: &str) -> String {
    // Percent-encode each path segment; '/' stays a separator.
    value
        .split('/')
        .map(|segment| percent_encoding::utf8_percent_encode(segment, percent_encoding::NON_ALPHANUMERIC).to_string())
        .collect::<Vec<_>>()
        .join("/")
}

fn propstat(href: &str, is_dir: bool, size: u64, mtime: i64, name: &str) -> String {
    let resourcetype = if is_dir { "<D:resourcetype><D:collection/></D:resourcetype>" } else { "<D:resourcetype/>" };
    let length = if is_dir { String::new() } else { format!("<D:getcontentlength>{size}</D:getcontentlength>") };
    format!(
        "<D:response><D:href>{}</D:href><D:propstat><D:prop>{}{}<D:displayname>{}</D:displayname><D:getlastmodified>{}</D:getlastmodified></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>",
        xml_escape(href),
        resourcetype,
        length,
        xml_escape(name),
        u64::try_from(mtime)
            .ok()
            .and_then(|v| crate::http_file::last_modified(std::time::UNIX_EPOCH + Duration::from_secs(v)))
            .unwrap_or_default()
    )
}

/// Build a DAV multistatus body for an authorized share. Depth 0 describes the
/// target itself; depth 1 adds direct children of a folder share.
pub fn propfind_body(
    grant: &OutgoingGrant,
    target: &Path,
    is_dir: bool,
    depth: &str,
    base_href: &str,
) -> Result<String> {
    let metadata = fs::symlink_metadata(target)?;
    let mtime = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let relative = target.strip_prefix(&grant.root).ok().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    let self_href =
        if relative.is_empty() { format!("{base_href}/") } else { format!("{base_href}/{}", href_encode(&relative)) };
    let self_href = if is_dir && !self_href.ends_with('/') { format!("{self_href}/") } else { self_href };
    let display = if relative.is_empty() {
        grant.name.clone()
    } else {
        Path::new(&relative).file_name().and_then(|v| v.to_str()).unwrap_or_default().to_owned()
    };
    let mut body = propstat(&self_href, is_dir, metadata.len(), mtime, &display);
    if depth == "1" && is_dir {
        for (name, child_dir, size, child_mtime) in list_in_grant(target)? {
            let child_rel = if relative.is_empty() { name.clone() } else { format!("{relative}/{name}") };
            let mut href = format!("{base_href}/{}", href_encode(&child_rel));
            if child_dir {
                href.push('/')
            }
            body.push_str(&propstat(&href, child_dir, size, child_mtime, &name));
        }
    }
    Ok(format!("<?xml version=\"1.0\" encoding=\"utf-8\"?><D:multistatus xmlns:D=\"DAV:\">{body}</D:multistatus>"))
}

// ----------------------------------------------------------------- incoming

/// POST {endPoint}/shares - a peer notifying us of a share.
///
/// Unauthenticated by protocol design, so the allowlist is the control: the
/// sender's domain must be a registered peer with inbound enabled, and the
/// owner/sender addresses must belong to that same domain. Without that check a
/// registered peer could forge shares appearing to come from a third party.
pub fn receive_share(config: &Config, body: &Value, raw_len: usize) -> Result<Value> {
    require_feature(config)?;
    if raw_len > PAYLOAD_MAX {
        bail!("federation-payload-too-large")
    }
    let provider_id = body.get("providerId").and_then(Value::as_str).unwrap_or_default();
    let owner = body.get("owner").and_then(Value::as_str).unwrap_or_default();
    let sender = body.get("sender").and_then(Value::as_str).unwrap_or(owner);
    let name = body.get("name").and_then(Value::as_str).unwrap_or_default();
    if provider_id.is_empty()
        || provider_id.len() > 64
        || !provider_id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        bail!("federation-invalid-provider-id")
    }
    if name.is_empty()
        || name.len() > NAME_MAX
        || name.contains('/')
        || name.contains('\\')
        || name.starts_with('.')
        || name.chars().any(char::is_control)
    {
        bail!("federation-invalid-name")
    }
    if body.get("shareType").and_then(Value::as_str) != Some("user") {
        bail!("federation-unsupported-share-type")
    }
    let resource_type = body.get("resourceType").and_then(Value::as_str).unwrap_or_default();
    if !matches!(resource_type, "file" | "folder") {
        bail!("federation-unsupported-resource-type")
    }

    let (local_user, recipient_domain) =
        split_address(body.get("shareWith").and_then(Value::as_str).unwrap_or_default())?;
    if recipient_domain != local_domain(config)? {
        bail!("federation-wrong-recipient-domain")
    }
    let (_, owner_domain) = split_address(owner)?;
    let (_, sender_domain) = split_address(sender)?;
    if owner_domain != sender_domain {
        bail!("federation-owner-sender-domain-mismatch")
    }

    // OCM 1.1+ carries the credential under protocol.webdav; protocol.options is deprecated.
    let webdav = body.get("protocol").and_then(|p| p.get("webdav")).context("federation-protocol-unsupported")?;
    let uri = webdav.get("uri").and_then(Value::as_str).unwrap_or_default();
    let secret = webdav.get("sharedSecret").and_then(Value::as_str).unwrap_or_default();
    if secret.is_empty() || secret.len() > 512 {
        bail!("federation-shared-secret-missing")
    }
    let remote = endpoint(uri)?;
    let remote_host = remote.host_str().unwrap_or_default().to_ascii_lowercase();
    let sender_host = sender_domain.split(':').next().unwrap_or_default();
    if remote_host != sender_host {
        bail!("federation-uri-domain-mismatch")
    }
    let write = webdav
        .get("permissions")
        .and_then(Value::as_array)
        .is_some_and(|list| list.iter().any(|p| p.as_str() == Some("write")));

    let conn = db::open(&config.db)?;
    let found = peer(&conn, &sender_domain)?;
    if !found.inbound {
        bail!("federation-peer-inbound-disabled")
    }
    let recipient: String = conn
        .query_row("SELECT id FROM users WHERE username=? AND state<>'retired' AND guest=0", params![local_user], |r| {
            r.get(0)
        })
        .optional()?
        .context("federation-recipient-unknown")?;

    let now = auth::now();
    let (ciphertext, nonce) =
        security::aes_gcm_encrypt(&secret_key(config), provider_id.as_bytes(), secret.as_bytes())?;
    conn.execute(
        "INSERT INTO federation_incoming_shares(id,recipient_id,provider_id,peer_domain,owner_address,sender_address,name,resource_type,remote_uri,permissions,secret_cipher,secret_nonce,state,created,updated)
         VALUES(?,?,?,?,?,?,?,?,?,?,?,?,'pending',?,?)
         ON CONFLICT(peer_domain,provider_id) DO UPDATE SET name=excluded.name,remote_uri=excluded.remote_uri,
           permissions=excluded.permissions,secret_cipher=excluded.secret_cipher,secret_nonce=excluded.secret_nonce,updated=excluded.updated",
        params![security::random_token(16),recipient,provider_id,sender_domain,owner,sender,name,resource_type,remote.as_str(),
            if write{"write"}else{"read"},ciphertext,nonce.to_vec(),now,now],
    )?;
    audit(
        &conn,
        None,
        "federation.share.received",
        name,
        json!({"peer":sender_domain,"owner":owner,"resource_type":resource_type}),
    )?;
    Ok(json!({"recipientDisplayName":local_user}))
}

/// The secret of a received share, as `receive_share` put it away.
pub fn open_secret(config: &Config, provider_id: &str, cipher: &[u8], nonce: &[u8]) -> Result<String> {
    let plain = security::aes_gcm_decrypt(&secret_key(config), nonce, provider_id.as_bytes(), cipher)
        .context("federation-secret-invalid")?;
    Ok(String::from_utf8(plain)?)
}

fn secret_key(config: &Config) -> [u8; 32] {
    let mut data = b"shNAS-federation-secret-v1\0".to_vec();
    data.extend_from_slice(&config.secret);
    security::sha256(&data)
}

pub fn list_incoming(config: &Config, user: &SessionUser) -> Result<Value> {
    require_feature(config)?;
    let conn = db::open_readonly(&config.db)?;
    let mut stmt=conn.prepare("SELECT id,provider_id,peer_domain,owner_address,name,resource_type,permissions,state,remote_uri,created FROM federation_incoming_shares WHERE recipient_id=? AND state<>'declined' ORDER BY created DESC")?;
    let rows = stmt
        .query_map(params![user.id], |r| {
            Ok(json!({
                "id":r.get::<_,String>(0)?,"provider_id":r.get::<_,String>(1)?,"peer_domain":r.get::<_,String>(2)?,
                "owner":r.get::<_,String>(3)?,"name":r.get::<_,String>(4)?,"resource_type":r.get::<_,String>(5)?,
                "permissions":r.get::<_,String>(6)?,"state":r.get::<_,String>(7)?,"remote_uri":r.get::<_,String>(8)?,
                "created":r.get::<_,i64>(9)?
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(
        json!({"v":1,"enabled":feature_enabled(config)?,"address":local_address(config,&user.username).unwrap_or_default(),"shares":rows}),
    )
}

/// Accept or decline an inbound federated share. One that was accepted can be put away later.
pub fn respond_incoming(config: &Config, user: &SessionUser, id: &str, accept: bool) -> Result<Value> {
    require_feature(config)?;
    let conn = db::open(&config.db)?;
    let state = if accept { "accepted" } else { "declined" };
    let affected = conn.execute(
        "UPDATE federation_incoming_shares SET state=?1,updated=?2 WHERE id=?3 AND recipient_id=?4 AND (state='pending' OR (state='accepted' AND ?1='declined'))",
        params![state, auth::now(), id, user.id],
    )?;
    if affected == 0 {
        bail!("not-found")
    }
    audit(
        &conn,
        Some(&user.id),
        if accept { "federation.share.accepted" } else { "federation.share.declined" },
        id,
        json!({}),
    )?;
    Ok(json!({"v":1,"state":state}))
}

// ------------------------------------------------------------------ invites

/// Mint an invitation token for a user on a peer we allowlist.
pub fn create_invite(config: &Config, user: &SessionUser, body: &Value) -> Result<Value> {
    require_feature(config)?;
    if user.guest {
        bail!("forbidden")
    }
    let domain = normalize_domain(body.get("peer_domain").and_then(Value::as_str).unwrap_or_default())?;
    let conn = db::open(&config.db)?;
    let found = peer(&conn, &domain)?;
    if !found.outbound {
        bail!("federation-peer-outbound-disabled")
    }
    let token = security::random_token(32);
    let now = auth::now();
    conn.execute("INSERT INTO federation_invites(id,token_hash,creator_id,peer_domain,state,created,expires) VALUES(?,?,?,?,'open',?,?)",
        params![security::random_token(16),token_hash(config,&token).to_vec(),user.id,domain,now,now+INVITE_TTL])?;
    audit(&conn, Some(&user.id), "federation.invite.created", &domain, json!({}))?;
    Ok(json!({"v":1,"invite":{"token":token,"peer_domain":domain,"expires":now+INVITE_TTL,
        "sender":local_address(config,&user.username)?}}))
}

pub fn list_invites(config: &Config, user: &SessionUser) -> Result<Value> {
    require_feature(config)?;
    let conn = db::open_readonly(&config.db)?;
    let mut stmt=conn.prepare("SELECT id,peer_domain,state,created,expires,accepted_user,accepted FROM federation_invites WHERE creator_id=? ORDER BY created DESC")?;
    let rows = stmt
        .query_map(params![user.id], |r| {
            Ok(json!({
                "id":r.get::<_,String>(0)?,"peer_domain":r.get::<_,String>(1)?,"state":r.get::<_,String>(2)?,
                "created":r.get::<_,i64>(3)?,"expires":r.get::<_,i64>(4)?,
                "accepted_user":r.get::<_,Option<String>>(5)?,"accepted":r.get::<_,i64>(6)?
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({"v":1,"invites":rows}))
}

fn token_hash(config: &Config, token: &str) -> [u8; 32] {
    let mut data = b"shNAS-federation-invite-v1\0".to_vec();
    data.extend_from_slice(token.as_bytes());
    security::hmac_sha256(&config.secret, &data)
}

/// POST {endPoint}/invite-accepted - the invited peer telling us a user
/// accepted. Consumes the token exactly once.
pub fn invite_accepted(config: &Config, body: &Value, raw_len: usize) -> Result<Value> {
    require_feature(config)?;
    if raw_len > PAYLOAD_MAX {
        bail!("federation-payload-too-large")
    }
    let token = body.get("token").and_then(Value::as_str).unwrap_or_default();
    let user_id = body.get("userID").and_then(Value::as_str).unwrap_or_default();
    if token.is_empty() || token.len() > 256 {
        bail!("federation-invalid-token")
    }
    if user_id.is_empty() || user_id.len() > ADDRESS_MAX || user_id.chars().any(char::is_control) {
        bail!("federation-invalid-user-id")
    }
    let provider = normalize_domain(body.get("recipientProvider").and_then(Value::as_str).unwrap_or_default())?;
    let email = body.get("email").and_then(Value::as_str).unwrap_or_default();
    let name = body.get("name").and_then(Value::as_str).unwrap_or_default();
    if email.len() > ADDRESS_MAX || name.len() > NAME_MAX {
        bail!("federation-invalid-profile")
    }

    let mut conn = db::open(&config.db)?;
    let found = peer(&conn, &provider)?;
    if !found.inbound {
        bail!("federation-peer-inbound-disabled")
    }
    let hash = token_hash(config, token).to_vec();
    let tx = conn.transaction()?;
    let (invite_id, creator, invite_domain, state, expires) = tx
        .query_row(
            "SELECT id,creator_id,peer_domain,state,expires FROM federation_invites WHERE token_hash=?",
            params![hash],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            },
        )
        .optional()?
        .context("federation-invite-unknown")?;
    if state != "open" {
        bail!("federation-invite-consumed")
    }
    if expires <= auth::now() {
        bail!("federation-invite-expired")
    }
    if invite_domain != provider {
        bail!("federation-invite-domain-mismatch")
    }
    let creator_name: String = tx.query_row("SELECT username FROM users WHERE id=?", params![creator], |r| r.get(0))?;
    tx.execute(
        "UPDATE federation_invites SET state='accepted',accepted_user=?,accepted_provider=?,accepted=? WHERE id=?",
        params![user_id, provider, auth::now(), invite_id],
    )?;
    audit(&tx, Some(&creator), "federation.invite.accepted", &provider, json!({"remote_user":user_id}))?;
    tx.commit()?;
    Ok(json!({"userID":creator_name,"email":"","name":creator_name}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ocm_addresses_split_and_reject_malformed() {
        assert_eq!(split_address("Alice@Peer.Example").unwrap(), ("alice".into(), "peer.example".into()));
        for bad in ["", "alice", "@peer.example", "alice@", "al ice@peer.example", "alice@pe/er", "alice@10.0.0.1"] {
            assert!(split_address(bad).is_err(), "must reject {bad:?}");
        }
    }

    const PLAINTEXT: PeerPolicy = PeerPolicy { private: false, plaintext: true };
    const PRIVATE: PeerPolicy = PeerPolicy { private: true, plaintext: false };

    #[test]
    fn discovery_targets_refuse_private_and_literal_hosts() {
        // SSRF guard: internal ranges and bare IP literals are never valid providers.
        for bad in [
            "https://127.0.0.1/.well-known/ocm",
            "https://10.0.0.5/",
            "https://192.168.1.1/",
            "https://169.254.169.254/",
            "https://[::1]/",
            "https://user:pw@peer.example/",
            "https://peer.example/#frag",
            "https://nodot/",
        ] {
            assert!(endpoint_with(bad, PeerPolicy::STRICT).is_err(), "must refuse {bad}");
        }
        assert!(endpoint_with("https://peer.example/ocm", PeerPolicy::STRICT).is_ok());
        // Production default: plaintext is refused outright.
        assert!(endpoint_with("http://peer.example/", PeerPolicy::STRICT).is_err(), "plaintext refused by default");
    }

    /// The shipped default has to be the strict policy, otherwise every check
    /// above would be asserting a policy the deployment never uses. This is the
    /// only federation test that reads the process environment, so it takes the
    /// serialising lock instead of mutating anything.
    #[test]
    fn the_default_policy_is_strict_when_nothing_is_opted_in() {
        let _serial = ENV_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let private = std::env::var("NAS_FEDERATION_ALLOW_PRIVATE_PEERS").ok();
        let plaintext = std::env::var("NAS_FEDERATION_ALLOW_PLAINTEXT_PEERS").ok();
        assert_eq!(private, None, "private peers must not be opted in by default");
        assert_eq!(plaintext, None, "plaintext peers must not be opted in by default");
        assert_eq!(PeerPolicy::from_env(), PeerPolicy::STRICT, "env with no opt-ins must resolve to STRICT");
        assert!(!allow_plaintext_peers(), "plaintext must be opt-in, not a default");
        assert!(!allow_private_peers(), "private peers must be opt-in, not a default");
    }

    #[test]
    fn the_policy_reader_recognises_both_opt_ins() {
        let _serial = ENV_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let previous_private = std::env::var("NAS_FEDERATION_ALLOW_PRIVATE_PEERS").ok();
        let previous_plaintext = std::env::var("NAS_FEDERATION_ALLOW_PLAINTEXT_PEERS").ok();
        unsafe {
            std::env::set_var("NAS_FEDERATION_ALLOW_PRIVATE_PEERS", "1");
            std::env::set_var("NAS_FEDERATION_ALLOW_PLAINTEXT_PEERS", "1");
        }
        let both = PeerPolicy::from_env();
        unsafe {
            std::env::set_var("NAS_FEDERATION_ALLOW_PRIVATE_PEERS", "0");
            std::env::set_var("NAS_FEDERATION_ALLOW_PLAINTEXT_PEERS", "yes");
        }
        let neither = PeerPolicy::from_env();
        unsafe {
            match previous_private {
                Some(value) => std::env::set_var("NAS_FEDERATION_ALLOW_PRIVATE_PEERS", value),
                None => std::env::remove_var("NAS_FEDERATION_ALLOW_PRIVATE_PEERS"),
            }
            match previous_plaintext {
                Some(value) => std::env::set_var("NAS_FEDERATION_ALLOW_PLAINTEXT_PEERS", value),
                None => std::env::remove_var("NAS_FEDERATION_ALLOW_PLAINTEXT_PEERS"),
            }
        }
        assert_eq!(both, PeerPolicy { private: true, plaintext: true }, "exactly \"1\" enables each opt-in");
        assert_eq!(neither, PeerPolicy::STRICT, "any other value must not enable an opt-in");
    }

    #[test]
    fn plaintext_opt_in_still_refuses_non_loopback_literals() {
        // The opt-in enables http to a real domain or to loopback...
        assert!(endpoint_with("http://peer.example/ocm", PLAINTEXT).is_ok());
        assert!(endpoint_with("http://127.0.0.1:8080/ocm", PLAINTEXT).is_ok());
        // ...but never to a private, metadata or IPv6 literal.
        for still_bad in ["http://10.0.0.5/", "http://169.254.169.254/", "http://[::1]/", "http://192.168.1.1/"] {
            assert!(endpoint_with(still_bad, PLAINTEXT).is_err(), "must stay refused: {still_bad}");
        }
    }

    #[test]
    fn non_global_addresses_are_refused_for_connection() {
        for blocked in [
            "127.0.0.1",
            "10.1.2.3",
            "192.168.0.9",
            "172.16.5.4",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "224.0.0.1",
        ] {
            assert!(!global_address_with(blocked.parse().unwrap(), PeerPolicy::STRICT), "{blocked} must be blocked");
        }
        for blocked in ["::1", "fc00::1", "fe80::1", "::ffff:127.0.0.1"] {
            assert!(!global_address_with(blocked.parse().unwrap(), PeerPolicy::STRICT), "{blocked} must be blocked");
        }
        assert!(
            !global_address_with("203.0.113.9".parse::<IpAddr>().unwrap(), PeerPolicy::STRICT),
            "documentation range stays blocked"
        );
        assert!(global_address_with("8.8.8.8".parse().unwrap(), PeerPolicy::STRICT));
        assert!(global_address_with("2606:4700::1111".parse().unwrap(), PeerPolicy::STRICT));
    }

    #[test]
    fn metadata_and_loopback_stay_blocked_even_for_private_peers() {
        // The LAN/VPN escape hatch must not become a way to reach the cloud
        // metadata service or the host itself.
        for still_blocked in ["169.254.169.254", "127.0.0.1", "0.0.0.0", "224.0.0.1"] {
            assert!(!global_address_with(still_blocked.parse().unwrap(), PRIVATE), "{still_blocked} must stay blocked");
        }
        // ...while an ordinary private peer becomes reachable.
        assert!(global_address_with("192.168.4.7".parse().unwrap(), PRIVATE));
        assert!(global_address_with("10.8.0.3".parse().unwrap(), PRIVATE));
    }

    /// Serialises the two tests that read the real process environment, since
    /// std::env is global to the whole test binary.
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn peer_domains_normalize_and_reject_ip_literals() {
        assert_eq!(normalize_domain("HTTPS://Peer.Example/").unwrap(), "peer.example");
        for bad in ["", "10.0.0.1", "203.0.113.9", "peer example", "peer/example", "nodot", "a@b.example"] {
            assert!(normalize_domain(bad).is_err(), "must reject {bad:?}");
        }
    }

    #[test]
    fn grant_paths_cannot_escape_the_shared_subtree() {
        let folder = OutgoingGrant {
            scope_root: PathBuf::new(),
            namespace: String::new(),
            id: "share1".into(),
            name: "fedshare".into(),
            root: PathBuf::from("/data/homes/u1/fedshare"),
            resource_type: "folder".into(),
        };
        for escape in ["..", "../outside.txt", "nested/../../outside.txt", "a/../../b"] {
            assert!(resolve_in_grant(&folder, escape).is_err(), "must refuse {escape}");
        }
        // A file share exposes exactly itself and nothing addressable below it.
        let file = OutgoingGrant {
            scope_root: PathBuf::new(),
            namespace: String::new(),
            id: "share2".into(),
            name: "hello.txt".into(),
            root: PathBuf::from("/data/homes/u1/hello.txt"),
            resource_type: "file".into(),
        };
        assert_eq!(resolve_in_grant(&file, "").unwrap(), PathBuf::from("/data/homes/u1/hello.txt"));
        assert!(resolve_in_grant(&file, "anything").is_err(), "file share must not accept a sub-path");
    }

    #[test]
    fn discovery_requires_advertised_user_file_webdav() {
        let good = json!({"enabled":true,"apiVersion":"1.1.0","endPoint":"https://peer.example/ocm","provider":"Nextcloud",
            "resourceTypes":[{"name":"file","shareTypes":["user"],"protocols":{"webdav":"/remote.php/dav/"}}]});
        let parsed = parse_discovery(&good).expect("valid discovery");
        assert_eq!(parsed.end_point, "https://peer.example/ocm");
        assert_eq!(parsed.webdav_root, "/remote.php/dav/");
        // oCIS-style object form for the webdav protocol must also parse.
        let object_form = json!({"enabled":true,"endPoint":"https://peer.example/ocm",
            "resourceTypes":[{"name":"file","shareTypes":["user"],"protocols":{"webdav":{"uri":"/dav/"}}}]});
        assert_eq!(parse_discovery(&object_form).expect("object form").webdav_root, "/dav/");
        // A peer that does not advertise user+file+webdav must not be usable.
        for bad in [
            json!({"enabled":true,"endPoint":"https://peer.example/ocm",
                        "resourceTypes":[{"name":"file","shareTypes":["group"],"protocols":{"webdav":"/dav/"}}]}),
            json!({"enabled":true,"endPoint":"https://peer.example/ocm",
                        "resourceTypes":[{"name":"file","shareTypes":["user"],"protocols":{"webapp":"/app/"}}]}),
            json!({"enabled":true,"resourceTypes":[]}),
            json!({"enabled":true,"endPoint":"https://10.0.0.1/ocm",
                        "resourceTypes":[{"name":"file","shareTypes":["user"],"protocols":{"webdav":"/dav/"}}]}),
        ] {
            assert!(parse_discovery(&bad).is_err(), "must refuse {bad}");
        }
    }
}
