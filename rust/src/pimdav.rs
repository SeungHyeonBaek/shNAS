use crate::{
    auth::{self, SessionUser},
    config::Config,
    db, lifecycle, security,
};
use anyhow::{Context, Result, anyhow, bail};
use axum::{
    body::{Body, Bytes, to_bytes},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri},
    response::Response,
};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use once_cell::sync::Lazy;
use quick_xml::{NsReader, Reader, events::Event, name::ResolveResult};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
};
use uuid::Uuid;

const DAV_CLASSES: &str = "1, extended-mkcol, calendar-access, addressbook, sync-collection";
/// Where Apple keeps the colour of a calendar. Everybody else reads it there too.
const ICAL_NS: &str = "http://apple.com/ns/ical/";
const CALDAV_NS: &str = "urn:ietf:params:xml:ns:caldav";
const CARDDAV_NS: &str = "urn:ietf:params:xml:ns:carddav";
const MAX_DAV_XML: usize = 1024 * 1024;
const MAX_OBJECT_BYTES: usize = 5 * 1024 * 1024;
const MAX_REPORT_RESULTS: usize = 20_000;
const AUTH_LIMIT: usize = 12;
static AUTH_FAILURES: Lazy<Mutex<HashMap<IpAddr, Vec<i64>>>> = Lazy::new(|| Mutex::new(HashMap::new()));

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Calendar,
    Addressbook,
}
impl Kind {
    fn db(self) -> &'static str {
        match self {
            Self::Calendar => "calendar",
            Self::Addressbook => "addressbook",
        }
    }
    fn prefix(self) -> &'static str {
        match self {
            Self::Calendar => "caldav",
            Self::Addressbook => "carddav",
        }
    }
    fn content_type(self) -> &'static str {
        match self {
            Self::Calendar => "text/calendar",
            Self::Addressbook => "text/vcard",
        }
    }
    fn extension(self) -> &'static str {
        match self {
            Self::Calendar => ".ics",
            Self::Addressbook => ".vcf",
        }
    }
    fn from_db(value: &str) -> Result<Self> {
        match value {
            "calendar" => Ok(Self::Calendar),
            "addressbook" => Ok(Self::Addressbook),
            _ => bail!("invalid-pim-kind"),
        }
    }
}

#[derive(Clone, Debug)]
struct Collection {
    id: String,
    owner_id: String,
    kind: Kind,
    slug: String,
    display_name: String,
    description: String,
    color: String,
    sync_revision: i64,
}
#[derive(Clone, Debug)]
struct PimObject {
    id: String,
    collection_id: String,
    href: String,
    uid: String,
    component_type: String,
    content_type: String,
    payload: String,
    etag: String,
    start_ts: Option<i64>,
    end_ts: Option<i64>,
    revision: i64,
}
#[derive(Clone, Debug)]
struct ValidatedObject {
    payload: String,
    uid: String,
    component_type: String,
    start_ts: Option<i64>,
    end_ts: Option<i64>,
    etag: String,
}
#[derive(Clone, Debug)]
struct WriteResult {
    object: PimObject,
    created: bool,
}

#[derive(Debug)]
enum PimError {
    Status(StatusCode),
    Bad(&'static str),
    NotFound,
    Forbidden,
    Precondition,
    Conflict(&'static str),
    Internal(anyhow::Error),
}
impl From<anyhow::Error> for PimError {
    fn from(value: anyhow::Error) -> Self {
        Self::Internal(value)
    }
}
impl From<rusqlite::Error> for PimError {
    fn from(value: rusqlite::Error) -> Self {
        Self::Internal(value.into())
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CollectionRequest {
    pub v: i64,
    pub kind: String,
    pub slug: String,
    pub display_name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub color: String,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventRequest {
    pub v: i64,
    pub collection_id: String,
    #[serde(default)]
    pub id: Option<String>,
    pub title: String,
    pub start: i64,
    pub end: i64,
    #[serde(default)]
    pub all_day: bool,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub description: String,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContactRequest {
    pub v: i64,
    pub collection_id: String,
    #[serde(default)]
    pub id: Option<String>,
    pub full_name: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub phone: String,
    #[serde(default)]
    pub organization: String,
    #[serde(default)]
    pub note: String,
}

fn empty(status: StatusCode) -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = status;
    response
}
fn body_response(status: StatusCode, content_type: &'static str, body: impl Into<Body>) -> Response {
    let mut response = Response::new(body.into());
    *response.status_mut() = status;
    response.headers_mut().insert("content-type", HeaderValue::from_static(content_type));
    response.headers_mut().insert("cache-control", HeaderValue::from_static("no-store"));
    response.headers_mut().insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    response
}
fn challenge() -> Response {
    let mut response = empty(StatusCode::UNAUTHORIZED);
    response
        .headers_mut()
        .insert("www-authenticate", HeaderValue::from_static("Basic realm=\"shNAS PIM DAV\", charset=\"UTF-8\""));
    response.headers_mut().insert("dav", HeaderValue::from_static(DAV_CLASSES));
    response
}
fn error_response(error: PimError) -> Response {
    match error {
        PimError::Status(status) => empty(status),
        PimError::Bad(code) => body_response(StatusCode::BAD_REQUEST, "text/plain; charset=utf-8", format!("{code}\n")),
        PimError::NotFound => empty(StatusCode::NOT_FOUND),
        PimError::Forbidden => empty(StatusCode::FORBIDDEN),
        PimError::Precondition => empty(StatusCode::PRECONDITION_FAILED),
        PimError::Conflict(code) => {
            body_response(StatusCode::CONFLICT, "text/plain; charset=utf-8", format!("{code}\n"))
        }
        PimError::Internal(error) => {
            eprintln!("pim dav error: {error:#}");
            empty(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}
fn xml_response(status: StatusCode, body: String) -> Response {
    body_response(status, "application/xml; charset=utf-8", body)
}
fn now() -> i64 {
    auth::now()
}
fn xml_escape(value: &str) -> String {
    value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

fn feature_enabled(config: &Config) -> Result<bool> {
    let conn = db::open_readonly(&config.db)?;
    Ok(conn.query_row("SELECT COALESCE((SELECT enabled FROM feature_flags WHERE name='pim'),0)", [], |row| {
        row.get::<_, i64>(0)
    })? != 0)
}
fn require_feature(config: &Config) -> Result<()> {
    if !feature_enabled(config)? {
        bail!("pim-disabled")
    }
    Ok(())
}

fn trusted_https(config: &Config, peer: SocketAddr, headers: &HeaderMap) -> bool {
    let forwarded_https = headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("https"));
    if !forwarded_https {
        return false;
    }
    // One shared matcher, so the DAV surface and the session surface can never
    // disagree about which peers are allowed to assert a forwarded client address.
    auth::trusted_proxy(config, peer.ip())
}
fn rate_limited(ip: IpAddr, timestamp: i64) -> bool {
    let mut entries = AUTH_FAILURES.lock().unwrap();
    if entries.len() > 4096 {
        entries.retain(|_, values| values.last().is_some_and(|last| *last > timestamp - 60));
    }
    let values = entries.entry(ip).or_default();
    values.retain(|value| *value > timestamp - 60);
    values.len() >= AUTH_LIMIT
}
fn record_failure(ip: IpAddr, timestamp: i64) {
    let mut entries = AUTH_FAILURES.lock().unwrap();
    let values = entries.entry(ip).or_default();
    values.retain(|value| *value > timestamp - 60);
    if values.len() < AUTH_LIMIT + 1 {
        values.push(timestamp)
    }
}
fn clear_failures(ip: IpAddr) {
    AUTH_FAILURES.lock().unwrap().remove(&ip);
}

fn basic_auth(config: &Config, peer: SocketAddr, headers: &HeaderMap) -> std::result::Result<SessionUser, Response> {
    if !trusted_https(config, peer, headers) {
        return Err(empty(StatusCode::FORBIDDEN));
    }
    let ip = auth::remote_ip(peer, headers, config);
    let timestamp = now();
    if rate_limited(ip, timestamp) {
        return Err(empty(StatusCode::TOO_MANY_REQUESTS));
    }
    let fail = || {
        record_failure(ip, timestamp);
        challenge()
    };
    let raw = headers.get("authorization").and_then(|value| value.to_str().ok()).unwrap_or("");
    let Some(encoded) = raw.strip_prefix("Basic ") else { return Err(fail()) };
    let Some(decoded) = B64.decode(encoded).ok().and_then(|value| String::from_utf8(value).ok()) else {
        return Err(fail());
    };
    let Some((username, password)) = decoded.split_once(':') else { return Err(fail()) };
    if username.is_empty() || username.len() > 64 || password.is_empty() || password.len() > 4096 {
        return Err(fail());
    }
    let Some(budget) = auth::password_protocol_admission(config, peer, headers, username)
        .map_err(|_| empty(StatusCode::SERVICE_UNAVAILABLE))?
    else {
        return Err(empty(StatusCode::TOO_MANY_REQUESTS));
    };
    let conn = match db::open_readonly(&config.db) {
        Ok(conn) => conn,
        Err(_) => return Err(empty(StatusCode::INTERNAL_SERVER_ERROR)),
    };
    let row=conn.query_row("SELECT id,username,role,state,must_change_password,guest,COALESCE((SELECT enabled FROM feature_flags WHERE name='pim'),0),password_verifier FROM users WHERE username=? COLLATE NOCASE",params![username],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,String>(3)?,row.get::<_,i64>(4)?,row.get::<_,i64>(5)?,row.get::<_,i64>(6)?,row.get::<_,String>(7)?))).optional().ok().flatten();
    let Some((id, username, role, state, must_change, guest, enabled, primary)) = row else {
        let _ = security::password_hash(password);
        return Err(fail());
    };
    if enabled == 0 || guest != 0 || must_change != 0 || state != "active" {
        return Err(fail());
    }
    let credentials = conn
        .prepare("SELECT verifier FROM dav_passwords WHERE owner_id=? AND revoked=0")
        .and_then(|mut statement| {
            statement
                .query_map(params![id], |row| row.get::<_, String>(0))
                .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
        })
        .unwrap_or_default();
    let alone = auth::password_alone_allowed(&conn, &id).map_err(|_| empty(StatusCode::SERVICE_UNAVAILABLE))?;
    let accepted = alone && security::verify_account_password(password, &primary)
        || credentials.iter().any(|verifier| security::verify_password(password, verifier));
    if !accepted {
        return Err(fail());
    }
    budget.success().map_err(|_| empty(StatusCode::SERVICE_UNAVAILABLE))?;
    clear_failures(ip);
    Ok(SessionUser {
        id,
        username,
        role,
        state,
        quota_bytes: 0,
        must_change_password: false,
        session_epoch: 0,
        guest: false,
        created: 0,
        password_changed: 0,
        privacy_mode: false,
        display_name: String::new(),
        email: String::new(),
        timezone: String::new(),
        locale: String::new(),
        csrf: String::new(),
        sid: String::new(),
        restricted: false,
        device_id: String::new(),
    })
}

fn valid_slug(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_alphanumeric()
        && bytes.iter().all(|byte| byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'_'))
}
fn valid_name(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.chars().count() <= max && !value.chars().any(char::is_control)
}
fn valid_color(value: &str) -> bool {
    value.is_empty()
        || (value.len() == 7 && value.starts_with('#') && value[1..].bytes().all(|byte| byte.is_ascii_hexdigit()))
        || (value.len() == 9 && value.starts_with('#') && value[1..].bytes().all(|byte| byte.is_ascii_hexdigit()))
}
fn decode_segment(value: &str) -> std::result::Result<String, PimError> {
    let decoded = urlencoding::decode(value).map_err(|_| PimError::Bad("invalid-path"))?.into_owned();
    if decoded.is_empty()
        || decoded.len() > 512
        || decoded == "."
        || decoded == ".."
        || decoded.contains('/')
        || decoded.contains('\\')
        || decoded.chars().any(char::is_control)
    {
        return Err(PimError::Bad("invalid-path"));
    }
    Ok(decoded)
}
fn quote_segment(value: &str) -> String {
    percent_encoding::utf8_percent_encode(value, percent_encoding::NON_ALPHANUMERIC)
        .to_string()
        .replace("%2E", ".")
        .replace("%2D", "-")
        .replace("%5F", "_")
        .replace("%7E", "~")
}
fn valid_href(value: &str, kind: Kind) -> bool {
    value.len() <= 255 && value.ends_with(kind.extension()) && decode_segment(value).is_ok()
}

fn normalize_payload(bytes: &[u8]) -> Result<String> {
    if bytes.is_empty() || bytes.len() > MAX_OBJECT_BYTES || bytes.contains(&0) {
        bail!("invalid-pim-object")
    }
    let raw = std::str::from_utf8(bytes).context("invalid-pim-utf8")?;
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = normalized.split('\n').collect::<Vec<_>>().join("\r\n");
    while out.ends_with("\r\n\r\n") {
        out.truncate(out.len() - 2)
    }
    if !out.ends_with("\r\n") {
        out.push_str("\r\n")
    }
    if out.len() > MAX_OBJECT_BYTES {
        bail!("pim-object-too-large")
    }
    Ok(out)
}
fn unfolded_lines(payload: &str) -> Vec<String> {
    let mut lines = Vec::<String>::new();
    for raw in payload.split("\r\n") {
        if raw.starts_with([' ', '\t']) {
            if let Some(last) = lines.last_mut() {
                last.push_str(raw.trim_start_matches([' ', '\t']));
            }
        } else if !raw.is_empty() {
            lines.push(raw.to_owned())
        }
    }
    lines
}
fn property_name(line: &str) -> &str {
    line.split_once(':').map(|(left, _)| left.split(';').next().unwrap_or(left)).unwrap_or("")
}
fn property_value<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let (left, value) = line.split_once(':')?;
    if left.split(';').next()?.eq_ignore_ascii_case(name) { Some(value) } else { None }
}
fn parse_ical_time(value: &str) -> Option<i64> {
    use chrono::{NaiveDate, NaiveDateTime, TimeZone, Utc};
    if value.len() == 8 {
        let date = NaiveDate::parse_from_str(value, "%Y%m%d").ok()?;
        return Some(Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0)?).timestamp());
    }
    // A local/floating value, including a TZID-qualified value whose parameter
    // was stripped by property_value, must not be silently interpreted as UTC.
    // Keep its index time unknown so range queries include it conservatively.
    let raw = value.strip_suffix('Z')?;
    let date = NaiveDateTime::parse_from_str(raw, "%Y%m%dT%H%M%S").ok()?;
    Some(Utc.from_utc_datetime(&date).timestamp())
}
/// The time in a whole line, with the time zone it names. Without one, or with a name only the sender knows,
/// the time stays unknown.
fn property_time(line: &str) -> Option<i64> {
    let (head, value) = line.split_once(':')?;
    let zone = head.split(';').skip(1).find_map(|part| {
        let (name, value) = part.split_once('=')?;
        if name.eq_ignore_ascii_case("TZID") { jiff::tz::TimeZone::get(value.trim_matches('"')).ok() } else { None }
    });
    match zone {
        Some(zone) if !value.ends_with('Z') && value.len() > 8 => {
            let local = jiff::civil::DateTime::strptime("%Y%m%dT%H%M%S", value).ok()?;
            // An hour that a change of the clocks skips or repeats is read as RFC 5545 says.
            Some(zone.to_ambiguous_timestamp(local).compatible().ok()?.as_second())
        }
        _ => parse_ical_time(value),
    }
}
/// Only the first time of a repeating event is stored.
fn repeats(payload: &str) -> bool {
    unfolded_lines(payload)
        .iter()
        .any(|line| ["RRULE", "RDATE"].iter().any(|name| property_value(line, name).is_some()))
}
fn validate_calendar(bytes: &[u8]) -> Result<ValidatedObject> {
    let payload = normalize_payload(bytes)?;
    let lines = unfolded_lines(&payload);
    if lines.first().map(String::as_str) != Some("BEGIN:VCALENDAR")
        || lines.last().map(String::as_str) != Some("END:VCALENDAR")
        || !lines.iter().any(|line| line.eq_ignore_ascii_case("VERSION:2.0"))
    {
        bail!("invalid-calendar-object")
    }
    #[derive(Default)]
    struct Part {
        component: String,
        uid: Option<String>,
        start: Option<i64>,
        end: Option<i64>,
        /// One changed day of a repeating event.
        exception: bool,
    }
    let mut parts: Vec<Part> = Vec::new();
    let mut in_timezone = false;
    let mut depth = 0i32;
    for line in &lines {
        if let Some(value) = property_value(line, "BEGIN") {
            depth += 1;
            if depth == 2 {
                let component = value.to_ascii_uppercase();
                in_timezone = component == "VTIMEZONE";
                if in_timezone {
                    continue;
                }
                if !matches!(component.as_str(), "VEVENT" | "VTODO" | "VJOURNAL") {
                    bail!("unsupported-calendar-component")
                }
                parts.push(Part { component, ..Part::default() });
            }
            continue;
        }
        if property_name(line).eq_ignore_ascii_case("END") {
            depth -= 1;
            if depth < 0 {
                bail!("invalid-calendar-object")
            }
            continue;
        }
        if depth != 2 || in_timezone {
            continue;
        }
        let Some(part) = parts.last_mut() else { continue };
        if let Some(value) = property_value(line, "UID") {
            if part.uid.replace(value.trim().to_owned()).is_some() {
                bail!("duplicate-calendar-uid")
            }
        }
        part.exception |= property_value(line, "RECURRENCE-ID").is_some();
        if property_value(line, "DTSTART").is_some() {
            part.start = property_time(line)
        }
        if property_value(line, "DTEND").or_else(|| property_value(line, "DUE")).is_some() {
            part.end = property_time(line)
        }
    }
    // A repeating event comes with the days that were changed, all under one UID.
    if depth != 0
        || parts.is_empty()
        || parts.iter().filter(|part| !part.exception).count() > 1
        || parts.iter().any(|part| part.component != parts[0].component || part.uid != parts[0].uid)
    {
        bail!("calendar-object-must-contain-one-component")
    }
    if parts.iter().any(|part| part.start.zip(part.end).is_some_and(|(start, end)| end < start)) {
        bail!("calendar-time-range-invalid")
    }
    let main = parts.iter().position(|part| !part.exception).unwrap_or(0);
    let Part { component, uid, start, end, .. } = parts.swap_remove(main);
    let uid = uid.filter(|value| valid_name(value, 512)).context("calendar-uid-required")?;
    let etag = format!("\"{}\"", hex::encode(security::sha256(payload.as_bytes())));
    Ok(ValidatedObject { payload, uid, component_type: component, start_ts: start, end_ts: end, etag })
}
fn validate_vcard(bytes: &[u8]) -> Result<ValidatedObject> {
    let payload = normalize_payload(bytes)?;
    let lines = unfolded_lines(&payload);
    if lines.first().map(String::as_str) != Some("BEGIN:VCARD") || lines.last().map(String::as_str) != Some("END:VCARD")
    {
        bail!("invalid-vcard-object")
    }
    let versions = lines.iter().filter_map(|line| property_value(line, "VERSION")).collect::<Vec<_>>();
    if versions.len() != 1 || !matches!(versions[0], "3.0" | "4.0") {
        bail!("unsupported-vcard-version")
    }
    let uids = lines.iter().filter_map(|line| property_value(line, "UID")).collect::<Vec<_>>();
    if uids.len() != 1 || !valid_name(uids[0], 512) {
        bail!("vcard-uid-required")
    }
    if !lines.iter().any(|line| property_value(line, "FN").is_some_and(|value| valid_name(value, 256))) {
        bail!("vcard-fn-required")
    }
    if lines.iter().filter(|line| line.eq_ignore_ascii_case("BEGIN:VCARD")).count() != 1
        || lines.iter().filter(|line| line.eq_ignore_ascii_case("END:VCARD")).count() != 1
    {
        bail!("vcard-object-must-contain-one-card")
    }
    let etag = format!("\"{}\"", hex::encode(security::sha256(payload.as_bytes())));
    Ok(ValidatedObject {
        payload,
        uid: uids[0].trim().to_owned(),
        component_type: "VCARD".into(),
        start_ts: None,
        end_ts: None,
        etag,
    })
}
fn validate_object(kind: Kind, content_type: &str, bytes: &[u8]) -> Result<ValidatedObject> {
    let media = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    match kind {
        Kind::Calendar if media == "text/calendar" => validate_calendar(bytes),
        Kind::Addressbook if matches!(media.as_str(), "text/vcard" | "text/x-vcard") => validate_vcard(bytes),
        _ => bail!("unsupported-pim-content-type"),
    }
}

fn ensure_defaults(config: &Config, user: &SessionUser) -> Result<()> {
    require_feature(config)?;
    if user.guest || user.state != "active" {
        bail!("forbidden")
    }
    let timestamp = now();
    let conn = db::open(&config.db)?;
    for (kind, slug, name, color) in
        [("calendar", "personal", "Personal", "#4F7DFFFF"), ("addressbook", "contacts", "Contacts", "")]
    {
        conn.execute("INSERT OR IGNORE INTO pim_collections(id,owner_id,kind,slug,display_name,color,created,updated) VALUES(?,?,?,?,?,?,?,?)",params![Uuid::new_v4().to_string(),user.id,kind,slug,name,color,timestamp,timestamp])?;
    }
    Ok(())
}
fn collection_by_slug(config: &Config, user: &SessionUser, kind: Kind, slug: &str) -> Result<Option<Collection>> {
    let conn = db::open_readonly(&config.db)?;
    conn.query_row("SELECT id,owner_id,kind,slug,display_name,description,color,sync_revision FROM pim_collections WHERE owner_id=? AND kind=? AND slug=?",params![user.id,kind.db(),slug],|row|Ok(Collection{id:row.get(0)?,owner_id:row.get(1)?,kind:Kind::from_db(&row.get::<_,String>(2)?).map_err(|_|rusqlite::Error::InvalidQuery)?,slug:row.get(3)?,display_name:row.get(4)?,description:row.get(5)?,color:row.get(6)?,sync_revision:row.get(7)?})).optional().map_err(Into::into)
}
fn collection_by_id(config: &Config, user: &SessionUser, id: &str) -> Result<Option<Collection>> {
    let conn = db::open_readonly(&config.db)?;
    conn.query_row("SELECT id,owner_id,kind,slug,display_name,description,color,sync_revision FROM pim_collections WHERE id=? AND owner_id=?",params![id,user.id],|row|Ok(Collection{id:row.get(0)?,owner_id:row.get(1)?,kind:Kind::from_db(&row.get::<_,String>(2)?).map_err(|_|rusqlite::Error::InvalidQuery)?,slug:row.get(3)?,display_name:row.get(4)?,description:row.get(5)?,color:row.get(6)?,sync_revision:row.get(7)?})).optional().map_err(Into::into)
}
fn object_by_href(config: &Config, collection: &Collection, href: &str) -> Result<Option<PimObject>> {
    let conn = db::open_readonly(&config.db)?;
    conn.query_row("SELECT id,collection_id,href,uid,component_type,content_type,payload,etag,start_ts,end_ts,revision FROM pim_objects WHERE collection_id=? AND href=? AND deleted=0",params![collection.id,href],|row|Ok(PimObject{id:row.get(0)?,collection_id:row.get(1)?,href:row.get(2)?,uid:row.get(3)?,component_type:row.get(4)?,content_type:row.get(5)?,payload:row.get(6)?,etag:row.get(7)?,start_ts:row.get(8)?,end_ts:row.get(9)?,revision:row.get(10)?})).optional().map_err(Into::into)
}
fn object_by_id(config: &Config, user: &SessionUser, id: &str) -> Result<Option<(Collection, PimObject)>> {
    let conn = db::open_readonly(&config.db)?;
    conn.query_row("SELECT c.id,c.owner_id,c.kind,c.slug,c.display_name,c.description,c.color,c.sync_revision,o.id,o.collection_id,o.href,o.uid,o.component_type,o.content_type,o.payload,o.etag,o.start_ts,o.end_ts,o.revision FROM pim_objects o JOIN pim_collections c ON c.id=o.collection_id WHERE o.id=? AND o.deleted=0 AND c.owner_id=?",params![id,user.id],|row|Ok((Collection{id:row.get(0)?,owner_id:row.get(1)?,kind:Kind::from_db(&row.get::<_,String>(2)?).map_err(|_|rusqlite::Error::InvalidQuery)?,slug:row.get(3)?,display_name:row.get(4)?,description:row.get(5)?,color:row.get(6)?,sync_revision:row.get(7)?},PimObject{id:row.get(8)?,collection_id:row.get(9)?,href:row.get(10)?,uid:row.get(11)?,component_type:row.get(12)?,content_type:row.get(13)?,payload:row.get(14)?,etag:row.get(15)?,start_ts:row.get(16)?,end_ts:row.get(17)?,revision:row.get(18)?}))).optional().map_err(Into::into)
}
fn next_revision(tx: &Transaction<'_>, collection_id: &str, timestamp: i64) -> Result<i64> {
    tx.execute(
        "UPDATE pim_collections SET sync_revision=sync_revision+1,updated=? WHERE id=?",
        params![timestamp, collection_id],
    )?;
    Ok(tx.query_row("SELECT sync_revision FROM pim_collections WHERE id=?", params![collection_id], |row| row.get(0))?)
}
fn audit(tx: &Transaction<'_>, user: &SessionUser, action: &str, path: &str, detail: Value) -> Result<()> {
    tx.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,?,?,?,?)",
        params![user.id, action, path, detail.to_string(), now()],
    )?;
    Ok(())
}
fn sync_token_parts(collection_id: &str, revision: i64) -> String {
    format!("urn:shnas:pim:{collection_id}:{revision}")
}
fn sync_token(collection: &Collection) -> String {
    sync_token_parts(&collection.id, collection.sync_revision)
}
fn require_sync_if(
    tx: &Transaction<'_>,
    headers: &HeaderMap,
    collection_id: &str,
) -> std::result::Result<(), PimError> {
    let Some(raw) = headers.get("if").and_then(|value| value.to_str().ok()) else { return Ok(()) };
    let tokens = raw
        .split('<')
        .skip(1)
        .filter_map(|part| part.split_once('>').map(|pair| pair.0))
        .filter(|token| token.starts_with("urn:shnas:pim:"))
        .collect::<Vec<_>>();
    if tokens.is_empty() {
        return Ok(());
    }
    let revision = tx
        .query_row("SELECT sync_revision FROM pim_collections WHERE id=?", params![collection_id], |row| {
            row.get::<_, i64>(0)
        })
        .optional()
        .map_err(PimError::from)?
        .ok_or(PimError::NotFound)?;
    let current = sync_token_parts(collection_id, revision);
    if !tokens.iter().any(|token| *token == current) {
        return Err(PimError::Precondition);
    }
    Ok(())
}

fn write_object_inner(
    config: &Config,
    user: &SessionUser,
    collection: &Collection,
    href: &str,
    content_type: &str,
    bytes: &[u8],
    headers: Option<&HeaderMap>,
    object_id: Option<&str>,
    enqueue_external: bool,
) -> std::result::Result<WriteResult, PimError> {
    if !valid_href(href, collection.kind) {
        return Err(PimError::Bad("invalid-object-href"));
    }
    lifecycle::require_writable(config).map_err(PimError::Internal)?;
    let media = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if !matches!(
        (collection.kind, media.as_str()),
        (Kind::Calendar, "text/calendar") | (Kind::Addressbook, "text/vcard") | (Kind::Addressbook, "text/x-vcard")
    ) {
        return Err(PimError::Status(StatusCode::UNSUPPORTED_MEDIA_TYPE));
    }
    let validated =
        validate_object(collection.kind, content_type, bytes).map_err(|_| PimError::Conflict("invalid-pim-object"))?;
    let timestamp = now();
    let mut conn = db::open(&config.db).map_err(PimError::Internal)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(PimError::from)?;
    if enqueue_external && collection.kind == Kind::Calendar {
        crate::google_calendar::assert_local_write_tx(&tx, &collection.id).map_err(|error| {
            if error.to_string() == "pim-read-only-collection" {
                PimError::Conflict("pim-read-only-collection")
            } else {
                PimError::Internal(error)
            }
        })?;
    }
    let current = tx
        .query_row(
            "SELECT id,etag FROM pim_objects WHERE collection_id=? AND href=? AND deleted=0",
            params![collection.id, href],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(PimError::from)?;
    let created = current.is_none();
    if let Some(headers) = headers {
        require_sync_if(&tx, headers, &collection.id)?;
        if let Some(value) = headers.get("if-match").and_then(|value| value.to_str().ok()) {
            if current.as_ref().map(|row| row.1.as_str()) != Some(value) && !(value == "*" && current.is_some()) {
                return Err(PimError::Precondition);
            }
        }
        if headers.get("if-none-match").and_then(|value| value.to_str().ok()) == Some("*") && current.is_some() {
            return Err(PimError::Precondition);
        }
    }
    if object_id.is_some_and(|id| current.as_ref().is_none_or(|row| row.0 != id)) {
        return Err(PimError::NotFound);
    }
    let conflict: i64 = tx
        .query_row(
            "SELECT count(*) FROM pim_objects WHERE collection_id=? AND uid=? AND deleted=0 AND href<>?",
            params![collection.id, validated.uid, href],
            |row| row.get(0),
        )
        .map_err(PimError::from)?;
    if conflict != 0 {
        return Err(PimError::Conflict("pim-uid-conflict"));
    }
    let revision = next_revision(&tx, &collection.id, timestamp).map_err(PimError::Internal)?;
    let id = current
        .as_ref()
        .map(|row| row.0.clone())
        .unwrap_or_else(|| object_id.map(ToOwned::to_owned).unwrap_or_else(|| Uuid::new_v4().to_string()));
    if current.is_some() {
        tx.execute("UPDATE pim_objects SET uid=?,component_type=?,content_type=?,payload=?,etag=?,start_ts=?,end_ts=?,revision=?,deleted=0,updated=? WHERE id=?",params![validated.uid,validated.component_type,collection.kind.content_type(),validated.payload,validated.etag,validated.start_ts,validated.end_ts,revision,timestamp,id]).map_err(PimError::from)?;
    } else {
        tx.execute(
            "DELETE FROM pim_objects WHERE collection_id=? AND href=? AND deleted=1",
            params![collection.id, href],
        )
        .map_err(PimError::from)?;
        tx.execute("INSERT INTO pim_objects(id,collection_id,href,uid,component_type,content_type,payload,etag,start_ts,end_ts,revision,created,updated) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",params![id,collection.id,href,validated.uid,validated.component_type,collection.kind.content_type(),validated.payload,validated.etag,validated.start_ts,validated.end_ts,revision,timestamp,timestamp]).map_err(PimError::from)?;
    }
    tx.execute(
        "INSERT INTO pim_changes(collection_id,revision,href,deleted,etag,changed) VALUES(?,?,?,0,?,?)",
        params![collection.id, revision, href, validated.etag, timestamp],
    )
    .map_err(PimError::from)?;
    if enqueue_external && collection.kind == Kind::Calendar {
        crate::google_calendar::enqueue_change_tx(&tx, &collection.id, &id, revision, "upsert")
            .map_err(PimError::Internal)?;
    }
    audit(&tx,user,if current.is_some(){"pim.object.updated"}else{"pim.object.created"},href,json!({"collection_id":collection.id,"kind":collection.kind.db(),"uid_sha256":hex::encode(security::sha256(validated.uid.as_bytes()))})).map_err(PimError::Internal)?;
    tx.commit().map_err(PimError::from)?;
    Ok(WriteResult {
        object: PimObject {
            id,
            collection_id: collection.id.clone(),
            href: href.to_owned(),
            uid: validated.uid,
            component_type: validated.component_type,
            content_type: collection.kind.content_type().into(),
            payload: validated.payload,
            etag: validated.etag,
            start_ts: validated.start_ts,
            end_ts: validated.end_ts,
            revision,
        },
        created,
    })
}
fn write_object(
    config: &Config,
    user: &SessionUser,
    collection: &Collection,
    href: &str,
    content_type: &str,
    bytes: &[u8],
    headers: Option<&HeaderMap>,
    object_id: Option<&str>,
) -> std::result::Result<WriteResult, PimError> {
    write_object_inner(config, user, collection, href, content_type, bytes, headers, object_id, true)
}
fn delete_object_inner(
    config: &Config,
    user: &SessionUser,
    collection: &Collection,
    object: &PimObject,
    headers: Option<&HeaderMap>,
    enqueue_external: bool,
) -> std::result::Result<(), PimError> {
    lifecycle::require_writable(config).map_err(PimError::Internal)?;
    let timestamp = now();
    let mut conn = db::open(&config.db).map_err(PimError::Internal)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(PimError::from)?;
    if enqueue_external && collection.kind == Kind::Calendar {
        crate::google_calendar::assert_local_write_tx(&tx, &collection.id).map_err(|error| {
            if error.to_string() == "pim-read-only-collection" {
                PimError::Conflict("pim-read-only-collection")
            } else {
                PimError::Internal(error)
            }
        })?;
    }
    let current_etag = tx
        .query_row(
            "SELECT etag FROM pim_objects WHERE id=? AND collection_id=? AND deleted=0",
            params![object.id, collection.id],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(PimError::from)?
        .ok_or(PimError::NotFound)?;
    if let Some(headers) = headers {
        require_sync_if(&tx, headers, &collection.id)?;
        if let Some(value) = headers.get("if-match").and_then(|value| value.to_str().ok()) {
            if value != "*" && value != current_etag {
                return Err(PimError::Precondition);
            }
        }
    }
    let revision = next_revision(&tx, &collection.id, timestamp).map_err(PimError::Internal)?;
    let changed=tx.execute("UPDATE pim_objects SET payload='',etag='\"0000000000000000000000000000000000000000000000000000000000000000\"',deleted=1,revision=?,updated=? WHERE id=? AND collection_id=? AND deleted=0",params![revision,timestamp,object.id,collection.id]).map_err(PimError::from)?;
    if changed != 1 {
        return Err(PimError::NotFound);
    }
    tx.execute(
        "INSERT INTO pim_changes(collection_id,revision,href,deleted,changed) VALUES(?,?,?,1,?)",
        params![collection.id, revision, object.href, timestamp],
    )
    .map_err(PimError::from)?;
    if enqueue_external && collection.kind == Kind::Calendar {
        crate::google_calendar::enqueue_change_tx(&tx, &collection.id, &object.id, revision, "delete")
            .map_err(PimError::Internal)?;
    }
    audit(
        &tx,
        user,
        "pim.object.deleted",
        &object.href,
        json!({"collection_id":collection.id,"kind":collection.kind.db()}),
    )
    .map_err(PimError::Internal)?;
    tx.commit().map_err(PimError::from)?;
    Ok(())
}
fn delete_object(
    config: &Config,
    user: &SessionUser,
    collection: &Collection,
    object: &PimObject,
    headers: Option<&HeaderMap>,
) -> std::result::Result<(), PimError> {
    delete_object_inner(config, user, collection, object, headers, true)
}

pub struct SyncWriteResult {
    pub id: String,
    pub revision: i64,
}
pub fn sync_upsert_calendar_object(
    config: &Config,
    user: &SessionUser,
    collection_id: &str,
    href: &str,
    payload: &str,
    object_id: Option<&str>,
) -> Result<SyncWriteResult> {
    let collection = collection_by_id(config, user, collection_id)?.context("pim-collection-not-found")?;
    if collection.kind != Kind::Calendar {
        bail!("pim-kind-mismatch")
    };
    let result = write_object_inner(
        config,
        user,
        &collection,
        href,
        "text/calendar",
        payload.as_bytes(),
        None,
        object_id,
        false,
    )
    .map_err(|error| anyhow!("google-calendar-local-write:{error:?}"))?;
    Ok(SyncWriteResult { id: result.object.id, revision: result.object.revision })
}
pub fn sync_delete_calendar_object(config: &Config, user: &SessionUser, id: &str) -> Result<()> {
    let Some((collection, object)) = object_by_id(config, user, id)? else { return Ok(()) };
    if collection.kind != Kind::Calendar {
        return Ok(());
    };
    delete_object_inner(config, user, &collection, &object, None, false)
        .map_err(|error| anyhow!("google-calendar-local-delete:{error:?}"))
}

pub fn api_collections(config: &Config, user: &SessionUser, kind: Option<&str>) -> Result<Value> {
    ensure_defaults(config, user)?;
    let kind = match kind {
        Some("calendar") => Some(Kind::Calendar),
        Some("addressbook") => Some(Kind::Addressbook),
        Some(_) => bail!("invalid-pim-kind"),
        None => None,
    };
    let conn = db::open_readonly(&config.db)?;
    let mut statement=conn.prepare("SELECT id,kind,slug,display_name,description,color,sync_revision,created,updated FROM pim_collections WHERE owner_id=? AND (? IS NULL OR kind=?) ORDER BY kind,display_name,id")?;
    let kind_value = kind.map(Kind::db);
    let mut rows=statement.query_map(params![user.id,kind_value,kind_value],|row|Ok(json!({"id":row.get::<_,String>(0)?,"kind":row.get::<_,String>(1)?,"slug":row.get::<_,String>(2)?,"display_name":row.get::<_,String>(3)?,"description":row.get::<_,String>(4)?,"color":row.get::<_,String>(5)?,"sync_revision":row.get::<_,i64>(6)?,"created":row.get::<_,i64>(7)?,"updated":row.get::<_,i64>(8)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
    drop(statement);
    drop(conn);
    crate::google_calendar::decorate_collections(config, &user.id, &mut rows)?;
    Ok(json!({"v":1,"collections":rows}))
}
pub fn api_create_collection(config: &Config, user: &SessionUser, request: CollectionRequest) -> Result<Value> {
    ensure_defaults(config, user)?;
    if request.v != 1 {
        bail!("invalid-pim-request")
    }
    let kind = Kind::from_db(&request.kind)?;
    let slug = request.slug.trim();
    let name = request.display_name.trim();
    if !valid_slug(slug)
        || !valid_name(name, 128)
        || request.description.chars().count() > 1024
        || request.description.chars().any(char::is_control)
        || !valid_color(&request.color)
    {
        bail!("invalid-pim-collection")
    }
    lifecycle::require_writable(config)?;
    let id = Uuid::new_v4().to_string();
    let timestamp = now();
    let conn = db::open(&config.db)?;
    match conn.execute("INSERT INTO pim_collections(id,owner_id,kind,slug,display_name,description,color,created,updated) VALUES(?,?,?,?,?,?,?,?,?)",params![id,user.id,kind.db(),slug,name,request.description,request.color,timestamp,timestamp]){Ok(_)=>{},Err(rusqlite::Error::SqliteFailure(failure,_))if failure.code==rusqlite::ErrorCode::ConstraintViolation=>bail!("pim-collection-conflict"),Err(error)=>return Err(error.into())}
    conn.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'pim.collection.created',?,?,?)",
        params![user.id, slug, json!({"id":id,"kind":kind.db()}).to_string(), timestamp],
    )?;
    Ok(
        json!({"v":1,"id":id,"kind":kind.db(),"slug":slug,"display_name":name,"description":request.description,"color":request.color,"sync_revision":0}),
    )
}
pub fn api_delete_collection(config: &Config, user: &SessionUser, id: &str) -> Result<Value> {
    ensure_defaults(config, user)?;
    lifecycle::require_writable(config)?;
    let collection = collection_by_id(config, user, id)?.context("pim-collection-not-found")?;
    if crate::google_calendar::managed_collection(config, &user.id, id)? {
        bail!("pim-managed-collection-protected")
    }
    if matches!(
        (collection.kind, collection.slug.as_str()),
        (Kind::Calendar, "personal") | (Kind::Addressbook, "contacts")
    ) {
        bail!("pim-default-collection-protected")
    }
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let changed = tx.execute("DELETE FROM pim_collections WHERE id=? AND owner_id=?", params![id, user.id])?;
    if changed != 1 {
        bail!("pim-collection-not-found")
    }
    audit(&tx, user, "pim.collection.deleted", &collection.slug, json!({"id":id,"kind":collection.kind.db()}))?;
    tx.commit()?;
    Ok(json!({"v":1,"id":id,"deleted":true}))
}

fn escaped_ical_text(value: &str) -> String {
    value.replace('\\', "\\\\").replace('\n', "\\n").replace(';', "\\;").replace(',', "\\,")
}
fn escaped_vcard_text(value: &str) -> String {
    escaped_ical_text(value)
}
fn utc_ical(timestamp: i64, all_day: bool) -> Result<String> {
    use chrono::{DateTime, Utc};
    let value = DateTime::<Utc>::from_timestamp(timestamp, 0).context("invalid-pim-time")?;
    Ok(if all_day { value.format("%Y%m%d").to_string() } else { value.format("%Y%m%dT%H%M%SZ").to_string() })
}
fn clean_form(value: &str, max: usize, required: bool) -> Result<String> {
    let clean = value.trim();
    if (required && clean.is_empty()) || clean.chars().count() > max || clean.chars().any(|ch| ch == '\0' || ch == '\r')
    {
        bail!("invalid-pim-field")
    }
    Ok(clean.to_owned())
}
pub fn api_upsert_event(config: &Config, user: &SessionUser, request: EventRequest) -> Result<Value> {
    ensure_defaults(config, user)?;
    if request.v != 1 || request.end < request.start {
        bail!("invalid-pim-request")
    }
    let collection = collection_by_id(config, user, &request.collection_id)?.context("pim-collection-not-found")?;
    if collection.kind != Kind::Calendar {
        bail!("pim-kind-mismatch")
    }
    let title = clean_form(&request.title, 256, true)?;
    let location = clean_form(&request.location, 512, false)?;
    let description = clean_form(&request.description, 4096, false)?;
    let (existing, uid, href) = if let Some(id) = request.id.as_deref() {
        let (c, o) = object_by_id(config, user, id)?.context("pim-object-not-found")?;
        if c.id != collection.id {
            bail!("pim-kind-mismatch")
        }
        (Some(o.id), o.uid, o.href)
    } else {
        let uid = format!("{}@shnas", Uuid::new_v4());
        (None, uid.clone(), format!("{}.ics", Uuid::new_v4()))
    };
    let date_param = if request.all_day { ";VALUE=DATE" } else { "" };
    let payload = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//shNAS//Calendar 1.0//EN\r\nBEGIN:VEVENT\r\nUID:{}\r\nDTSTAMP:{}\r\nDTSTART{}:{}\r\nDTEND{}:{}\r\nSUMMARY:{}\r\nLOCATION:{}\r\nDESCRIPTION:{}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        uid,
        utc_ical(now(), false)?,
        date_param,
        utc_ical(request.start, request.all_day)?,
        date_param,
        utc_ical(request.end, request.all_day)?,
        escaped_ical_text(&title),
        escaped_ical_text(&location),
        escaped_ical_text(&description)
    );
    let result =
        write_object(config, user, &collection, &href, "text/calendar", payload.as_bytes(), None, existing.as_deref())
            .map_err(|error| {
                anyhow!(
                    "{}",
                    match error {
                        PimError::NotFound => "pim-object-not-found",
                        PimError::Conflict(code) | PimError::Bad(code) => code,
                        _ => "pim-object-write-failed",
                    }
                )
            })?;
    Ok(json!({"v":1,"object":object_json(&result.object)}))
}
pub fn api_upsert_contact(config: &Config, user: &SessionUser, request: ContactRequest) -> Result<Value> {
    ensure_defaults(config, user)?;
    if request.v != 1 {
        bail!("invalid-pim-request")
    }
    let collection = collection_by_id(config, user, &request.collection_id)?.context("pim-collection-not-found")?;
    if collection.kind != Kind::Addressbook {
        bail!("pim-kind-mismatch")
    }
    let full_name = clean_form(&request.full_name, 256, true)?;
    let email = clean_form(&request.email, 254, false)?;
    let phone = clean_form(&request.phone, 128, false)?;
    let organization = clean_form(&request.organization, 256, false)?;
    let note = clean_form(&request.note, 4096, false)?;
    let (existing, uid, href) = if let Some(id) = request.id.as_deref() {
        let (c, o) = object_by_id(config, user, id)?.context("pim-object-not-found")?;
        if c.id != collection.id {
            bail!("pim-kind-mismatch")
        }
        (Some(o.id), o.uid, o.href)
    } else {
        let uid = Uuid::new_v4().to_string();
        (None, uid.clone(), format!("{}.vcf", Uuid::new_v4()))
    };
    let payload = format!(
        "BEGIN:VCARD\r\nVERSION:4.0\r\nUID:{}\r\nFN:{}\r\nEMAIL:{}\r\nTEL:{}\r\nORG:{}\r\nNOTE:{}\r\nEND:VCARD\r\n",
        uid,
        escaped_vcard_text(&full_name),
        escaped_vcard_text(&email),
        escaped_vcard_text(&phone),
        escaped_vcard_text(&organization),
        escaped_vcard_text(&note)
    );
    let result =
        write_object(config, user, &collection, &href, "text/vcard", payload.as_bytes(), None, existing.as_deref())
            .map_err(|error| {
                anyhow!(
                    "{}",
                    match error {
                        PimError::NotFound => "pim-object-not-found",
                        PimError::Conflict(code) | PimError::Bad(code) => code,
                        _ => "pim-object-write-failed",
                    }
                )
            })?;
    Ok(json!({"v":1,"object":object_json(&result.object)}))
}
fn display_property(payload: &str, name: &str) -> String {
    unfolded_lines(payload)
        .iter()
        .find_map(|line| property_value(line, name))
        .unwrap_or("")
        .replace("\\n", "\n")
        .replace("\\,", ",")
        .replace("\\;", ";")
        .replace("\\\\", "\\")
}
fn calendar_all_day(payload: &str) -> bool {
    unfolded_lines(payload).iter().any(|line| {
        line.split_once(':').is_some_and(|(head, _)| {
            let mut parts = head.split(';');
            parts.next().is_some_and(|name| name.eq_ignore_ascii_case("DTSTART"))
                && parts.any(|part| part.eq_ignore_ascii_case("VALUE=DATE"))
        })
    })
}
fn object_json(object: &PimObject) -> Value {
    if object.component_type == "VCARD" {
        json!({"id":object.id,"collection_id":object.collection_id,"href":object.href,"uid":object.uid,"component_type":object.component_type,"etag":object.etag,"full_name":display_property(&object.payload,"FN"),"email":display_property(&object.payload,"EMAIL"),"phone":display_property(&object.payload,"TEL"),"organization":display_property(&object.payload,"ORG"),"note":display_property(&object.payload,"NOTE"),"updated_revision":object.revision})
    } else {
        json!({"id":object.id,"collection_id":object.collection_id,"href":object.href,"uid":object.uid,"component_type":object.component_type,"etag":object.etag,"title":display_property(&object.payload,"SUMMARY"),"location":display_property(&object.payload,"LOCATION"),"description":display_property(&object.payload,"DESCRIPTION"),"start":object.start_ts,"end":object.end_ts,"all_day":calendar_all_day(&object.payload),"updated_revision":object.revision})
    }
}
pub fn api_objects(
    config: &Config,
    user: &SessionUser,
    collection_id: &str,
    from: Option<i64>,
    to: Option<i64>,
    query: Option<&str>,
) -> Result<Value> {
    ensure_defaults(config, user)?;
    let collection = collection_by_id(config, user, collection_id)?.context("pim-collection-not-found")?;
    if let (Some(from), Some(to)) = (from, to) {
        if to < from {
            bail!("invalid-pim-range")
        }
    }
    let needle = query.unwrap_or("").trim().to_lowercase();
    if needle.chars().count() > 256 {
        bail!("invalid-pim-query")
    }
    let conn = db::open_readonly(&config.db)?;
    let mut statement=conn.prepare("SELECT id,collection_id,href,uid,component_type,content_type,payload,etag,start_ts,end_ts,revision FROM pim_objects WHERE collection_id=? AND deleted=0 AND (? IS NULL OR end_ts IS NULL OR end_ts>=?) AND (? IS NULL OR start_ts IS NULL OR start_ts<=?) ORDER BY COALESCE(start_ts,updated),href LIMIT 20001")?;
    let rows = statement
        .query_map(params![collection.id, from, from, to, to], |row| {
            Ok(PimObject {
                id: row.get(0)?,
                collection_id: row.get(1)?,
                href: row.get(2)?,
                uid: row.get(3)?,
                component_type: row.get(4)?,
                content_type: row.get(5)?,
                payload: row.get(6)?,
                etag: row.get(7)?,
                start_ts: row.get(8)?,
                end_ts: row.get(9)?,
                revision: row.get(10)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if rows.len() > MAX_REPORT_RESULTS {
        bail!("pim-result-limit")
    }
    let items = rows
        .into_iter()
        .filter(|object| needle.is_empty() || object.payload.to_lowercase().contains(&needle))
        .map(|object| object_json(&object))
        .collect::<Vec<_>>();
    Ok(
        json!({"v":1,"collection":{"id":collection.id,"kind":collection.kind.db(),"display_name":collection.display_name,"color":collection.color},"objects":items}),
    )
}
pub fn api_delete_object(config: &Config, user: &SessionUser, id: &str) -> Result<Value> {
    ensure_defaults(config, user)?;
    let (collection, object) = object_by_id(config, user, id)?.context("pim-object-not-found")?;
    delete_object(config, user, &collection, &object, None).map_err(|_| anyhow!("pim-object-delete-failed"))?;
    Ok(json!({"v":1,"id":id,"deleted":true}))
}

#[derive(Debug)]
enum DavTarget {
    Root(Kind),
    PrincipalsRoot,
    Principal(String),
    Home(Kind, String),
    Collection(Kind, String, String),
    Object(Kind, String, String, String),
}
fn split_path(path: &str) -> std::result::Result<Vec<String>, PimError> {
    path.trim_matches('/').split('/').filter(|segment| !segment.is_empty()).map(decode_segment).collect()
}
fn dav_target(uri: &Uri) -> std::result::Result<DavTarget, PimError> {
    let parts = split_path(uri.path())?;
    match parts.as_slice() {
        [root] if root == "caldav" => Ok(DavTarget::Root(Kind::Calendar)),
        [root] if root == "carddav" => Ok(DavTarget::Root(Kind::Addressbook)),
        [root, owner] if root == "caldav" => Ok(DavTarget::Home(Kind::Calendar, owner.clone())),
        [root, owner] if root == "carddav" => Ok(DavTarget::Home(Kind::Addressbook, owner.clone())),
        [root, owner, slug] if root == "caldav" => {
            Ok(DavTarget::Collection(Kind::Calendar, owner.clone(), slug.clone()))
        }
        [root, owner, slug] if root == "carddav" => {
            Ok(DavTarget::Collection(Kind::Addressbook, owner.clone(), slug.clone()))
        }
        [root, owner, slug, href] if root == "caldav" => {
            Ok(DavTarget::Object(Kind::Calendar, owner.clone(), slug.clone(), href.clone()))
        }
        [root, owner, slug, href] if root == "carddav" => {
            Ok(DavTarget::Object(Kind::Addressbook, owner.clone(), slug.clone(), href.clone()))
        }
        [pim, principals] if pim == "pim" && principals == "principals" => Ok(DavTarget::PrincipalsRoot),
        [pim, principals, owner] if pim == "pim" && principals == "principals" => {
            Ok(DavTarget::Principal(owner.clone()))
        }
        _ => Err(PimError::NotFound),
    }
}
fn principal_href(user: &SessionUser) -> String {
    format!("/pim/principals/{}/", quote_segment(&user.id))
}
fn home_href(kind: Kind, user: &SessionUser) -> String {
    format!("/{}/{}/", kind.prefix(), quote_segment(&user.id))
}
fn collection_href(collection: &Collection) -> String {
    format!(
        "/{}/{}/{}/",
        collection.kind.prefix(),
        quote_segment(&collection.owner_id),
        quote_segment(&collection.slug)
    )
}
fn object_href(collection: &Collection, href: &str) -> String {
    format!("{}{}", collection_href(collection), quote_segment(href))
}
fn propstat(href: &str, properties: &str) -> String {
    format!(
        "<D:response><D:href>{}</D:href><D:propstat><D:prop>{}</D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>",
        xml_escape(href),
        properties
    )
}
fn multistatus(responses: String, sync: Option<&str>) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><D:multistatus xmlns:D=\"DAV:\" xmlns:C=\"urn:ietf:params:xml:ns:caldav\" xmlns:A=\"urn:ietf:params:xml:ns:carddav\" xmlns:CS=\"http://calendarserver.org/ns/\" xmlns:I=\"{ICAL_NS}\">{}{}</D:multistatus>",
        responses,
        sync.map(|value| format!("<D:sync-token>{}</D:sync-token>", xml_escape(value))).unwrap_or_default()
    )
}
fn root_properties(kind: Kind, user: &SessionUser) -> String {
    format!(
        "<D:resourcetype><D:collection/></D:resourcetype><D:displayname>shNAS {}</D:displayname><D:current-user-principal><D:href>{}</D:href></D:current-user-principal><D:principal-collection-set><D:href>/pim/principals/</D:href></D:principal-collection-set>",
        if kind == Kind::Calendar { "CalDAV" } else { "CardDAV" },
        xml_escape(&principal_href(user))
    )
}
fn principal_properties(user: &SessionUser) -> String {
    format!(
        "<D:resourcetype><D:principal/></D:resourcetype><D:displayname>{1}</D:displayname><D:current-user-principal><D:href>{0}</D:href></D:current-user-principal><D:principal-URL><D:href>{0}</D:href></D:principal-URL><C:calendar-user-address-set><D:href>{0}</D:href></C:calendar-user-address-set><C:calendar-home-set><D:href>{2}</D:href></C:calendar-home-set><A:addressbook-home-set><D:href>{3}</D:href></A:addressbook-home-set><D:current-user-privilege-set><D:privilege><D:all/></D:privilege></D:current-user-privilege-set>",
        xml_escape(&principal_href(user)),
        xml_escape(&user.username),
        xml_escape(&home_href(Kind::Calendar, user)),
        xml_escape(&home_href(Kind::Addressbook, user))
    )
}
fn home_properties(kind: Kind, user: &SessionUser) -> String {
    format!(
        "<D:resourcetype><D:collection/></D:resourcetype><D:displayname>{}</D:displayname><D:owner><D:href>{}</D:href></D:owner><D:current-user-principal><D:href>{}</D:href></D:current-user-principal>",
        if kind == Kind::Calendar { "Calendars" } else { "Address Books" },
        xml_escape(&principal_href(user)),
        xml_escape(&principal_href(user))
    )
}
fn collection_properties(collection: &Collection, user: &SessionUser) -> String {
    let resource = if collection.kind == Kind::Calendar {
        "<D:collection/><C:calendar/>"
    } else {
        "<D:collection/><A:addressbook/>"
    };
    let color = match xml_escape(&collection.color) {
        color if color.is_empty() => color,
        color => format!("<I:calendar-color>{color}</I:calendar-color><CS:calendar-color>{color}</CS:calendar-color>"),
    };
    let specialized = if collection.kind == Kind::Calendar {
        format!(
            "<C:calendar-description>{}</C:calendar-description>{}<C:supported-calendar-component-set><C:comp name=\"VEVENT\"/><C:comp name=\"VTODO\"/><C:comp name=\"VJOURNAL\"/></C:supported-calendar-component-set>",
            xml_escape(&collection.description),
            color
        )
    } else {
        format!(
            "<A:addressbook-description>{}</A:addressbook-description><A:supported-address-data><A:address-data-type content-type=\"text/vcard\" version=\"3.0\"/><A:address-data-type content-type=\"text/vcard\" version=\"4.0\"/></A:supported-address-data><A:max-resource-size>{MAX_OBJECT_BYTES}</A:max-resource-size>",
            xml_escape(&collection.description)
        )
    };
    let reports = if collection.kind == Kind::Calendar {
        "<D:supported-report><D:report><C:calendar-query/></D:report></D:supported-report><D:supported-report><D:report><C:calendar-multiget/></D:report></D:supported-report>"
    } else {
        "<D:supported-report><D:report><A:addressbook-query/></D:report></D:supported-report><D:supported-report><D:report><A:addressbook-multiget/></D:report></D:supported-report>"
    };
    format!(
        "<D:resourcetype>{resource}</D:resourcetype><D:displayname>{}</D:displayname><D:owner><D:href>{}</D:href></D:owner><D:current-user-privilege-set><D:privilege><D:all/></D:privilege></D:current-user-privilege-set><D:sync-token>{}</D:sync-token><CS:getctag>{}</CS:getctag><D:supported-report-set>{reports}<D:supported-report><D:report><D:sync-collection/></D:report></D:supported-report></D:supported-report-set>{specialized}",
        xml_escape(&collection.display_name),
        xml_escape(&principal_href(user)),
        xml_escape(&sync_token(collection)),
        collection.sync_revision
    )
}
fn object_properties(object: &PimObject, include_data: bool) -> String {
    let data = if include_data {
        if object.component_type == "VCARD" {
            format!("<A:address-data content-type=\"text/vcard\">{}</A:address-data>", xml_escape(&object.payload))
        } else {
            format!("<C:calendar-data content-type=\"text/calendar\">{}</C:calendar-data>", xml_escape(&object.payload))
        }
    } else {
        String::new()
    };
    format!(
        "<D:resourcetype/><D:getetag>{}</D:getetag><D:getcontenttype>{}</D:getcontenttype><D:getcontentlength>{}</D:getcontentlength>{data}",
        xml_escape(&object.etag),
        xml_escape(&object.content_type),
        object.payload.len()
    )
}
fn list_collections(config: &Config, user: &SessionUser, kind: Kind) -> Result<Vec<Collection>> {
    let conn = db::open_readonly(&config.db)?;
    let mut statement=conn.prepare("SELECT id,owner_id,kind,slug,display_name,description,color,sync_revision FROM pim_collections WHERE owner_id=? AND kind=? ORDER BY display_name,id")?;
    statement
        .query_map(params![user.id, kind.db()], |row| {
            Ok(Collection {
                id: row.get(0)?,
                owner_id: row.get(1)?,
                kind: Kind::from_db(&row.get::<_, String>(2)?).map_err(|_| rusqlite::Error::InvalidQuery)?,
                slug: row.get(3)?,
                display_name: row.get(4)?,
                description: row.get(5)?,
                color: row.get(6)?,
                sync_revision: row.get(7)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(Into::into)
}
fn list_objects(config: &Config, collection: &Collection) -> Result<Vec<PimObject>> {
    let conn = db::open_readonly(&config.db)?;
    let mut statement=conn.prepare("SELECT id,collection_id,href,uid,component_type,content_type,payload,etag,start_ts,end_ts,revision FROM pim_objects WHERE collection_id=? AND deleted=0 ORDER BY href LIMIT 20001")?;
    let rows = statement
        .query_map(params![collection.id], |row| {
            Ok(PimObject {
                id: row.get(0)?,
                collection_id: row.get(1)?,
                href: row.get(2)?,
                uid: row.get(3)?,
                component_type: row.get(4)?,
                content_type: row.get(5)?,
                payload: row.get(6)?,
                etag: row.get(7)?,
                start_ts: row.get(8)?,
                end_ts: row.get(9)?,
                revision: row.get(10)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if rows.len() > MAX_REPORT_RESULTS {
        bail!("pim-result-limit")
    }
    Ok(rows)
}

fn propfind(
    config: &Config,
    user: &SessionUser,
    target: DavTarget,
    headers: &HeaderMap,
) -> std::result::Result<Response, PimError> {
    let depth = headers.get("depth").and_then(|value| value.to_str().ok()).unwrap_or("0");
    if !matches!(depth, "0" | "1") {
        return Err(PimError::Bad("invalid-depth"));
    }
    let one = depth == "1";
    let mut responses = String::new();
    match target {
        DavTarget::Root(kind) => {
            let href = format!("/{}/", kind.prefix());
            responses.push_str(&propstat(&href, &root_properties(kind, user)));
        }
        DavTarget::PrincipalsRoot => {
            responses.push_str(&propstat(
                "/pim/principals/",
                "<D:resourcetype><D:collection/></D:resourcetype><D:displayname>Principals</D:displayname>",
            ));
            if one {
                responses.push_str(&propstat(&principal_href(user), &principal_properties(user)));
            }
        }
        DavTarget::Principal(owner) => {
            if owner != user.id {
                return Err(PimError::Forbidden);
            }
            responses.push_str(&propstat(&principal_href(user), &principal_properties(user)));
        }
        DavTarget::Home(kind, owner) => {
            if owner != user.id {
                return Err(PimError::Forbidden);
            }
            let href = home_href(kind, user);
            responses.push_str(&propstat(&href, &home_properties(kind, user)));
            if one {
                for collection in list_collections(config, user, kind).map_err(PimError::Internal)? {
                    responses
                        .push_str(&propstat(&collection_href(&collection), &collection_properties(&collection, user)));
                }
            }
        }
        DavTarget::Collection(kind, owner, slug) => {
            if owner != user.id {
                return Err(PimError::Forbidden);
            }
            let collection =
                collection_by_slug(config, user, kind, &slug).map_err(PimError::Internal)?.ok_or(PimError::NotFound)?;
            responses.push_str(&propstat(&collection_href(&collection), &collection_properties(&collection, user)));
            if one {
                for object in list_objects(config, &collection).map_err(PimError::Internal)? {
                    responses.push_str(&propstat(
                        &object_href(&collection, &object.href),
                        &object_properties(&object, false),
                    ));
                }
            }
        }
        DavTarget::Object(kind, owner, slug, href) => {
            if owner != user.id {
                return Err(PimError::Forbidden);
            }
            let collection =
                collection_by_slug(config, user, kind, &slug).map_err(PimError::Internal)?.ok_or(PimError::NotFound)?;
            let object =
                object_by_href(config, &collection, &href).map_err(PimError::Internal)?.ok_or(PimError::NotFound)?;
            responses.push_str(&propstat(&object_href(&collection, &object.href), &object_properties(&object, false)));
        }
    }
    Ok(xml_response(StatusCode::MULTI_STATUS, multistatus(responses, None)))
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum ReportKind {
    CalendarQuery,
    CalendarMultiget,
    AddressbookQuery,
    AddressbookMultiget,
    SyncCollection,
}
#[derive(Clone, Debug)]
struct ReportRequest {
    kind: ReportKind,
    hrefs: Vec<String>,
    sync_token: Option<String>,
    component: Option<String>,
    start: Option<i64>,
    end: Option<i64>,
    text: Option<String>,
}
fn local_name(raw: &[u8]) -> &[u8] {
    raw.rsplit(|byte| *byte == b':').next().unwrap_or(raw)
}
fn decoded_xml_text(raw: &[u8]) -> std::result::Result<String, PimError> {
    let value = std::str::from_utf8(raw).map_err(|_| PimError::Bad("invalid-xml"))?;
    quick_xml::escape::unescape(value).map(|value| value.into_owned()).map_err(|_| PimError::Bad("invalid-xml"))
}
fn parse_report(xml: &[u8]) -> std::result::Result<ReportRequest, PimError> {
    if xml.is_empty()
        || xml.len() > MAX_DAV_XML
        || String::from_utf8_lossy(xml).to_ascii_lowercase().contains("<!doctype")
        || String::from_utf8_lossy(xml).to_ascii_lowercase().contains("<!entity")
    {
        return Err(PimError::Bad("invalid-report"));
    }
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut root = None::<String>;
    let mut root_namespaces = Vec::new();
    let mut capture = None::<String>;
    let mut hrefs = Vec::new();
    let mut sync_token = None;
    let mut component = None;
    let mut start = None;
    let mut end = None;
    let mut text = None;
    loop {
        match reader.read_event_into(&mut buffer) {
            Ok(event @ (Event::Start(_) | Event::Empty(_))) => {
                let is_empty = matches!(&event, Event::Empty(_));
                let event = match event {
                    Event::Start(event) | Event::Empty(event) => event,
                    _ => unreachable!(),
                };
                let name = String::from_utf8_lossy(local_name(event.name().as_ref())).to_string();
                if root.is_none() {
                    root = Some(name.clone());
                    for attr in event.attributes().with_checks(true) {
                        let attr = attr.map_err(|_| PimError::Bad("invalid-xml"))?;
                        let key = attr.key.as_ref();
                        if key == b"xmlns" || key.starts_with(b"xmlns:") {
                            root_namespaces.push(String::from_utf8_lossy(attr.value.as_ref()).to_string());
                        }
                    }
                }
                if matches!(name.as_str(), "href" | "sync-token" | "text-match") {
                    capture = Some(name.clone())
                }
                if name == "comp-filter" {
                    for attr in event.attributes().with_checks(true) {
                        let attr = attr.map_err(|_| PimError::Bad("invalid-xml"))?;
                        if local_name(attr.key.as_ref()).eq_ignore_ascii_case(b"name") {
                            let value = String::from_utf8_lossy(attr.value.as_ref()).to_ascii_uppercase();
                            if matches!(value.as_str(), "VEVENT" | "VTODO" | "VJOURNAL") {
                                component = Some(value)
                            }
                        }
                    }
                }
                if name == "time-range" {
                    for attr in event.attributes().with_checks(true) {
                        let attr = attr.map_err(|_| PimError::Bad("invalid-xml"))?;
                        let key = local_name(attr.key.as_ref());
                        let value = String::from_utf8_lossy(attr.value.as_ref());
                        if key.eq_ignore_ascii_case(b"start") {
                            start = parse_ical_time(&value)
                        } else if key.eq_ignore_ascii_case(b"end") {
                            end = parse_ical_time(&value)
                        }
                    }
                }
                if is_empty && capture.as_deref() == Some(name.as_str()) {
                    capture = None
                }
            }
            Ok(Event::Text(event)) => {
                if let Some(field) = capture.as_deref() {
                    let value = decoded_xml_text(event.as_ref())?;
                    match field {
                        "href" => {
                            if hrefs.len() >= MAX_REPORT_RESULTS {
                                return Err(PimError::Status(StatusCode::INSUFFICIENT_STORAGE));
                            }
                            hrefs.push(value)
                        }
                        "sync-token" => sync_token = Some(value),
                        "text-match" => text = Some(value),
                        _ => {}
                    }
                }
            }
            Ok(Event::End(event)) => {
                let name = String::from_utf8_lossy(local_name(event.name().as_ref())).to_string();
                if capture.as_deref() == Some(name.as_str()) {
                    capture = None
                }
            }
            Ok(Event::DocType(_)) => return Err(PimError::Bad("invalid-xml")),
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(_) => return Err(PimError::Bad("invalid-xml")),
        }
        buffer.clear()
    }
    let root = root.ok_or(PimError::Bad("invalid-report"))?;
    let (kind, namespace) = match root.as_str() {
        "calendar-query" => (ReportKind::CalendarQuery, "urn:ietf:params:xml:ns:caldav"),
        "calendar-multiget" => (ReportKind::CalendarMultiget, "urn:ietf:params:xml:ns:caldav"),
        "addressbook-query" => (ReportKind::AddressbookQuery, "urn:ietf:params:xml:ns:carddav"),
        "addressbook-multiget" => (ReportKind::AddressbookMultiget, "urn:ietf:params:xml:ns:carddav"),
        "sync-collection" => (ReportKind::SyncCollection, "DAV:"),
        _ => return Err(PimError::Bad("unsupported-report")),
    };
    if !root_namespaces.iter().any(|value| value == namespace) {
        return Err(PimError::Bad("report-namespace-mismatch"));
    }
    if text.as_ref().is_some_and(|value| value.chars().count() > 256) {
        return Err(PimError::Bad("report-filter-too-large"));
    }
    Ok(ReportRequest { kind, hrefs, sync_token, component, start, end, text })
}
fn href_member(raw: &str, collection: &Collection) -> Option<String> {
    let uri: Uri = raw.parse().ok()?;
    let target = dav_target(&uri).ok()?;
    match target {
        DavTarget::Object(kind, owner, slug, href)
            if kind == collection.kind && owner == collection.owner_id && slug == collection.slug =>
        {
            Some(href)
        }
        _ => None,
    }
}
fn report_object_response(collection: &Collection, object: &PimObject) -> String {
    propstat(&object_href(collection, &object.href), &object_properties(object, true))
}
fn report(
    config: &Config,
    user: &SessionUser,
    target: DavTarget,
    headers: &HeaderMap,
    xml: &[u8],
) -> std::result::Result<Response, PimError> {
    // RFC 4791 §7.1 and RFC 6578 §3.2 place calendar/addressbook and sync
    // reports on the collection itself, and real clients send Depth 0 or 1
    // interchangeably. Both are answered identically here; only "infinity" is
    // refused, because these reports never recurse into child collections.
    if headers.get("depth").and_then(|value| value.to_str().ok()).is_some_and(|value| !matches!(value, "0" | "1")) {
        return Err(PimError::Bad("report-depth-must-be-zero-or-one"));
    }
    let DavTarget::Collection(kind, owner, slug) = target else {
        return Err(PimError::Bad("report-target-must-be-collection"));
    };
    if owner != user.id {
        return Err(PimError::Forbidden);
    }
    let collection =
        collection_by_slug(config, user, kind, &slug).map_err(PimError::Internal)?.ok_or(PimError::NotFound)?;
    let request = parse_report(xml)?;
    if matches!(request.kind, ReportKind::CalendarQuery | ReportKind::CalendarMultiget) && kind != Kind::Calendar {
        return Err(PimError::Bad("calendar-report-on-addressbook"));
    }
    if matches!(request.kind, ReportKind::AddressbookQuery | ReportKind::AddressbookMultiget)
        && kind != Kind::Addressbook
    {
        return Err(PimError::Bad("addressbook-report-on-calendar"));
    }
    if request.kind == ReportKind::SyncCollection {
        return sync_report(config, &collection, request);
    }
    let mut objects = list_objects(config, &collection).map_err(PimError::Internal)?;
    match request.kind {
        ReportKind::CalendarQuery => {
            objects.retain(|object| {
                request.component.as_ref().is_none_or(|component| &object.component_type == component)
                    && (request.start.is_none() && request.end.is_none()
                        || object.start_ts.is_none()
                        || object.end_ts.is_none()
                        || repeats(&object.payload)
                        || request.start.is_none_or(|start| object.end_ts.unwrap_or(i64::MAX) > start)
                            && request.end.is_none_or(|end| object.start_ts.unwrap_or(i64::MIN) < end))
            });
        }
        ReportKind::AddressbookQuery => {
            let needle = request.text.unwrap_or_default().to_lowercase();
            if !needle.is_empty() {
                objects.retain(|object| object.payload.to_lowercase().contains(&needle));
            }
        }
        ReportKind::CalendarMultiget | ReportKind::AddressbookMultiget => {
            let wanted = request
                .hrefs
                .iter()
                .filter_map(|href| href_member(href, &collection))
                .collect::<std::collections::HashSet<_>>();
            objects.retain(|object| wanted.contains(&object.href));
        }
        ReportKind::SyncCollection => unreachable!(),
    }
    let mut responses = String::new();
    for object in &objects {
        responses.push_str(&report_object_response(&collection, object))
    }
    if matches!(request.kind, ReportKind::CalendarMultiget | ReportKind::AddressbookMultiget) {
        let found = objects.iter().map(|object| object.href.as_str()).collect::<std::collections::HashSet<_>>();
        for href in request
            .hrefs
            .iter()
            .filter_map(|href| href_member(href, &collection))
            .filter(|href| !found.contains(href.as_str()))
        {
            responses.push_str(&format!(
                "<D:response><D:href>{}</D:href><D:status>HTTP/1.1 404 Not Found</D:status></D:response>",
                xml_escape(&object_href(&collection, &href))
            ))
        }
    }
    Ok(xml_response(StatusCode::MULTI_STATUS, multistatus(responses, None)))
}
fn parse_sync_revision(token: &str, collection: &Collection) -> Option<i64> {
    let prefix = format!("urn:shnas:pim:{}:", collection.id);
    let revision = token.strip_prefix(&prefix)?.parse::<i64>().ok()?;
    if (0..=collection.sync_revision).contains(&revision) { Some(revision) } else { None }
}
fn sync_report(
    config: &Config,
    collection: &Collection,
    request: ReportRequest,
) -> std::result::Result<Response, PimError> {
    let initial = request.sync_token.as_deref().is_none_or(str::is_empty);
    let since = if initial {
        0
    } else {
        parse_sync_revision(request.sync_token.as_deref().unwrap_or(""), collection)
            .ok_or(PimError::Status(StatusCode::FORBIDDEN))?
    };
    let mut responses = String::new();
    if initial {
        for object in list_objects(config, collection).map_err(PimError::Internal)? {
            responses.push_str(&propstat(&object_href(collection, &object.href), &object_properties(&object, false)));
        }
    } else {
        let conn = db::open_readonly(&config.db).map_err(PimError::Internal)?;
        let mut statement=conn.prepare("SELECT c.href,c.deleted,c.etag FROM pim_changes c JOIN (SELECT href,MAX(revision) AS revision FROM pim_changes WHERE collection_id=? AND revision>? GROUP BY href) latest ON latest.href=c.href AND latest.revision=c.revision WHERE c.collection_id=? ORDER BY c.revision LIMIT 20001").map_err(PimError::from)?;
        let changes = statement
            .query_map(params![collection.id, since, collection.id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? != 0, row.get::<_, String>(2)?))
            })
            .map_err(PimError::from)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(PimError::from)?;
        if changes.len() > MAX_REPORT_RESULTS {
            return Err(PimError::Status(StatusCode::INSUFFICIENT_STORAGE));
        }
        for (href, deleted, _) in changes {
            if deleted {
                responses.push_str(&format!(
                    "<D:response><D:href>{}</D:href><D:status>HTTP/1.1 404 Not Found</D:status></D:response>",
                    xml_escape(&object_href(collection, &href))
                ))
            } else if let Some(object) = object_by_href(config, collection, &href).map_err(PimError::Internal)? {
                responses.push_str(&propstat(&object_href(collection, &href), &object_properties(&object, false)))
            }
        }
    }
    Ok(xml_response(StatusCode::MULTI_STATUS, multistatus(responses, Some(&sync_token(collection)))))
}

fn get_object(
    config: &Config,
    user: &SessionUser,
    target: DavTarget,
    headers: &HeaderMap,
    head: bool,
) -> std::result::Result<Response, PimError> {
    let DavTarget::Object(kind, owner, slug, href) = target else { return Err(PimError::NotFound) };
    if owner != user.id {
        return Err(PimError::Forbidden);
    }
    let collection =
        collection_by_slug(config, user, kind, &slug).map_err(PimError::Internal)?.ok_or(PimError::NotFound)?;
    let object = object_by_href(config, &collection, &href).map_err(PimError::Internal)?.ok_or(PimError::NotFound)?;
    if headers
        .get("if-none-match")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value == object.etag || value == "*")
    {
        let mut response = empty(StatusCode::NOT_MODIFIED);
        response.headers_mut().insert(
            "etag",
            HeaderValue::from_str(&object.etag).map_err(|_| PimError::Internal(anyhow!("invalid etag")))?,
        );
        return Ok(response);
    }
    let mut response = body_response(
        StatusCode::OK,
        if kind == Kind::Calendar { "text/calendar; charset=utf-8" } else { "text/vcard; charset=utf-8" },
        if head { Body::empty() } else { Body::from(object.payload.clone()) },
    );
    response
        .headers_mut()
        .insert("etag", HeaderValue::from_str(&object.etag).map_err(|_| PimError::Internal(anyhow!("invalid etag")))?);
    response.headers_mut().insert(
        "content-length",
        HeaderValue::from_str(&object.payload.len().to_string())
            .map_err(|_| PimError::Internal(anyhow!("invalid length")))?,
    );
    Ok(response)
}
/// One property an app wants to set, with the names it uses for it.
struct Wanted {
    space: String,
    name: String,
    value: String,
}
/// What is under `DAV:prop` in a PROPPATCH, MKCOL or MKCALENDAR. Every app has its own prefixes.
fn wanted_properties(xml: &[u8]) -> std::result::Result<Vec<Wanted>, PimError> {
    let bad = || PimError::Bad("invalid-xml");
    let mut reader = NsReader::from_reader(xml);
    let (mut found, mut current, mut inside, mut inner) = (Vec::new(), None::<Wanted>, false, 0usize);
    let mut buffer = Vec::new();
    loop {
        let (space, event) = reader.read_resolved_event_into(&mut buffer).map_err(|_| bad())?;
        let space = match space {
            ResolveResult::Bound(name) => {
                let name = std::str::from_utf8(name.as_ref()).map_err(|_| bad())?;
                quick_xml::escape::unescape(name).map_err(|_| bad())?.into_owned()
            }
            ResolveResult::Unbound => String::new(),
            ResolveResult::Unknown(_) => return Err(bad()),
        };
        let named = |name: &[u8]| Wanted {
            space: space.clone(),
            name: String::from_utf8_lossy(name).into_owned(),
            value: String::new(),
        };
        match event {
            Event::Start(_) if current.is_some() => inner += 1,
            Event::Start(tag) if inside => current = Some(named(tag.local_name().as_ref())),
            Event::Start(tag) => inside = space == "DAV:" && tag.local_name().as_ref() == b"prop",
            Event::Empty(tag) if inside && current.is_none() => found.push(named(tag.local_name().as_ref())),
            Event::Text(text) if inner == 0 => {
                if let Some(wanted) = &mut current {
                    wanted.value.push_str(&text.decode().map_err(|_| bad())?);
                }
            }
            Event::CData(text) if inner == 0 => {
                if let Some(wanted) = &mut current {
                    wanted.value.push_str(&text.decode().map_err(|_| bad())?);
                }
            }
            Event::GeneralRef(name) if inner == 0 => {
                if let Some(wanted) = &mut current {
                    let name = name.decode().map_err(|_| bad())?;
                    wanted.value.push_str(&quick_xml::escape::unescape(&format!("&{name};")).map_err(|_| bad())?);
                }
            }
            Event::End(_) if inner > 0 => inner -= 1,
            Event::End(_) => match current.take() {
                Some(wanted) => found.push(wanted),
                None => inside = false,
            },
            Event::DocType(_) => return Err(bad()),
            Event::Eof => break,
            _ => {}
        }
        if found.len() > 64 {
            return Err(bad());
        }
        buffer.clear();
    }
    Ok(found)
}
/// The three things a calendar or an address book can be told about itself.
#[derive(Default)]
struct Look {
    name: Option<String>,
    description: Option<String>,
    color: Option<String>,
}
impl Look {
    /// Takes the property if it is one of the three and its value can be kept.
    fn take(&mut self, kind: Kind, wanted: &Wanted) -> bool {
        let value = wanted.value.trim().to_owned();
        match (wanted.space.as_str(), wanted.name.as_str()) {
            ("DAV:", "displayname") if valid_name(&value, 128) => self.name = Some(value),
            (CALDAV_NS, "calendar-description") if kind == Kind::Calendar && valid_note(&value) => {
                self.description = Some(value)
            }
            (CARDDAV_NS, "addressbook-description") if kind == Kind::Addressbook && valid_note(&value) => {
                self.description = Some(value)
            }
            (_, "calendar-color") if kind == Kind::Calendar && valid_color(&value) => self.color = Some(value),
            _ => return false,
        }
        true
    }
}
fn valid_note(value: &str) -> bool {
    value.chars().count() <= 1024 && !value.chars().any(char::is_control)
}
fn update_collection(
    config: &Config,
    user: &SessionUser,
    collection: &Collection,
    xml: &[u8],
) -> std::result::Result<Response, PimError> {
    lifecycle::require_writable(config).map_err(PimError::Internal)?;
    let wanted = wanted_properties(xml)?;
    if wanted.is_empty() {
        return Err(PimError::Bad("unsupported-property-update"));
    }
    // An app sends what it keeps for itself, such as the place in its list, along with the rest. The rest counts.
    let mut look = Look::default();
    // What Google calls its calendar, and in which colour, comes back with the next look at Google.
    let google =
        crate::google_calendar::managed_collection(config, &user.id, &collection.id).map_err(PimError::Internal)?;
    let theirs = |wanted: &Wanted| google && matches!(wanted.name.as_str(), "displayname" | "calendar-color");
    let (kept, refused): (Vec<_>, Vec<_>) =
        wanted.iter().partition(|wanted| !theirs(wanted) && look.take(collection.kind, wanted));
    if !kept.is_empty() {
        let mut conn = db::open(&config.db).map_err(PimError::Internal)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(PimError::from)?;
        tx.execute("UPDATE pim_collections SET display_name=COALESCE(?,display_name),description=COALESCE(?,description),color=COALESCE(?,color),updated=? WHERE id=? AND owner_id=?",params![look.name,look.description,look.color,now(),collection.id,user.id]).map_err(PimError::from)?;
        audit(
            &tx,
            user,
            "pim.collection.updated",
            &collection.slug,
            json!({"id":collection.id,"kind":collection.kind.db()}),
        )
        .map_err(PimError::Internal)?;
        tx.commit().map_err(PimError::from)?;
    }
    let group = |list: &[&Wanted], status: &str| {
        if list.is_empty() {
            return String::new();
        }
        let names = list
            .iter()
            .map(|wanted| format!("<{} xmlns=\"{}\"/>", xml_escape(&wanted.name), xml_escape(&wanted.space)))
            .collect::<String>();
        format!("<D:propstat><D:prop>{names}</D:prop><D:status>HTTP/1.1 {status}</D:status></D:propstat>")
    };
    let answer = format!(
        "<D:response><D:href>{}</D:href>{}{}</D:response>",
        xml_escape(&collection_href(collection)),
        group(&kept, "200 OK"),
        group(&refused, "403 Forbidden")
    );
    Ok(xml_response(StatusCode::MULTI_STATUS, multistatus(answer, None)))
}
/// MKCOL and MKCALENDAR, with or without a name and a colour for the new one.
fn make_collection(
    config: &Config,
    user: &SessionUser,
    target: DavTarget,
    method: &Method,
    xml: &[u8],
) -> std::result::Result<Response, PimError> {
    let DavTarget::Collection(kind, owner, slug) = target else {
        return Err(PimError::Bad("mkcol-target-invalid"));
    };
    if owner != user.id || !valid_slug(&slug) || method.as_str() == "MKCALENDAR" && kind != Kind::Calendar {
        return Err(PimError::Forbidden);
    }
    if collection_by_slug(config, user, kind, &slug).map_err(PimError::Internal)?.is_some() {
        return Err(PimError::Status(StatusCode::METHOD_NOT_ALLOWED));
    }
    let mut look = Look::default();
    for wanted in wanted_properties(xml)? {
        look.take(kind, &wanted);
    }
    let request = CollectionRequest {
        v: 1,
        kind: kind.db().into(),
        display_name: look.name.unwrap_or_else(|| slug.clone()),
        slug,
        description: look.description.unwrap_or_default(),
        color: look.color.unwrap_or_default(),
    };
    api_create_collection(config, user, request).map_err(PimError::Internal)?;
    Ok(empty(StatusCode::CREATED))
}
fn delete_target(
    config: &Config,
    user: &SessionUser,
    target: DavTarget,
    headers: &HeaderMap,
) -> std::result::Result<Response, PimError> {
    match target {
        DavTarget::Object(kind, owner, slug, href) => {
            if owner != user.id {
                return Err(PimError::Forbidden);
            }
            let collection =
                collection_by_slug(config, user, kind, &slug).map_err(PimError::Internal)?.ok_or(PimError::NotFound)?;
            let object =
                object_by_href(config, &collection, &href).map_err(PimError::Internal)?.ok_or(PimError::NotFound)?;
            delete_object(config, user, &collection, &object, Some(headers))?;
            Ok(empty(StatusCode::NO_CONTENT))
        }
        DavTarget::Collection(kind, owner, slug) => {
            if owner != user.id {
                return Err(PimError::Forbidden);
            }
            let collection =
                collection_by_slug(config, user, kind, &slug).map_err(PimError::Internal)?.ok_or(PimError::NotFound)?;
            api_delete_collection(config, user, &collection.id).map_err(|error| {
                // The first two and those that come from Google stay.
                if error.to_string().ends_with("-protected") { PimError::Forbidden } else { PimError::Internal(error) }
            })?;
            Ok(empty(StatusCode::NO_CONTENT))
        }
        _ => Err(PimError::Forbidden),
    }
}

/// The routes take the body although nothing in it matters: see `handle`.
pub fn well_known(kind: &str) -> Response {
    let location = if kind == "caldav" { "/caldav/" } else { "/carddav/" };
    let mut response = empty(StatusCode::TEMPORARY_REDIRECT);
    response.headers_mut().insert("location", HeaderValue::from_static(location));
    response.headers_mut().insert("cache-control", HeaderValue::from_static("no-cache"));
    response
}
pub async fn handle(
    config: Arc<Config>,
    peer: SocketAddr,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    // Read before anything is answered, also when the answer is no. A connection with half a request left on it
    // is closed, and the app that sends its next request there loses it.
    let (body, xml) = if method == Method::PUT {
        (body, Bytes::new())
    } else {
        match to_bytes(body, MAX_DAV_XML).await {
            Ok(xml) => (Body::empty(), xml),
            Err(_) => return empty(StatusCode::PAYLOAD_TOO_LARGE),
        }
    };
    let user = match basic_auth(&config, peer, &headers) {
        Ok(user) => user,
        Err(response) => return response,
    };
    if let Err(error) = ensure_defaults(&config, &user) {
        return error_response(PimError::Internal(error));
    }
    let target = match dav_target(&uri) {
        Ok(target) => target,
        Err(error) => return error_response(error),
    };
    let result = match method.as_str() {
        "OPTIONS" => {
            let mut response = empty(StatusCode::NO_CONTENT);
            response.headers_mut().insert(
                "allow",
                HeaderValue::from_static(
                    "OPTIONS, PROPFIND, REPORT, GET, HEAD, PUT, DELETE, MKCOL, MKCALENDAR, PROPPATCH",
                ),
            );
            response.headers_mut().insert("dav", HeaderValue::from_static(DAV_CLASSES));
            Ok(response)
        }
        "PROPFIND" => propfind(&config, &user, target, &headers),
        "REPORT" => report(&config, &user, target, &headers, &xml),
        "GET" => get_object(&config, &user, target, &headers, false),
        "HEAD" => get_object(&config, &user, target, &headers, true),
        "PUT" => {
            let DavTarget::Object(kind, owner, slug, href) = target else {
                return error_response(PimError::Bad("put-target-must-be-object"));
            };
            if owner != user.id {
                return error_response(PimError::Forbidden);
            }
            let collection = match collection_by_slug(&config, &user, kind, &slug) {
                Ok(Some(collection)) => collection,
                Ok(None) => return error_response(PimError::NotFound),
                Err(error) => return error_response(PimError::Internal(error)),
            };
            let content_type =
                headers.get("content-type").and_then(|value| value.to_str().ok()).unwrap_or("").to_owned();
            match to_bytes(body, MAX_OBJECT_BYTES + 1).await {
                Ok(bytes) if bytes.len() <= MAX_OBJECT_BYTES => {
                    write_object(&config, &user, &collection, &href, &content_type, &bytes, Some(&headers), None).map(
                        |result| {
                            let mut response =
                                empty(if result.created { StatusCode::CREATED } else { StatusCode::NO_CONTENT });
                            response.headers_mut().insert("etag", HeaderValue::from_str(&result.object.etag).unwrap());
                            response
                        },
                    )
                }
                Ok(_) | Err(_) => Err(PimError::Status(StatusCode::PAYLOAD_TOO_LARGE)),
            }
        }
        "DELETE" => delete_target(&config, &user, target, &headers),
        "MKCOL" | "MKCALENDAR" => make_collection(&config, &user, target, &method, &xml),
        "PROPPATCH" => {
            let DavTarget::Collection(kind, owner, slug) = target else {
                return error_response(PimError::Bad("proppatch-target-invalid"));
            };
            if owner != user.id {
                return error_response(PimError::Forbidden);
            }
            let collection = match collection_by_slug(&config, &user, kind, &slug) {
                Ok(Some(collection)) => collection,
                Ok(None) => return error_response(PimError::NotFound),
                Err(error) => return error_response(PimError::Internal(error)),
            };
            update_collection(&config, &user, &collection, &xml)
        }
        "ACL" => Err(PimError::Forbidden),
        _ => Err(PimError::Status(StatusCode::METHOD_NOT_ALLOWED)),
    };
    match result {
        Ok(response) => response,
        Err(error) => error_response(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn test_user() -> SessionUser {
        SessionUser {
            id: "pim-user-1".into(),
            username: "pimtest".into(),
            role: "user".into(),
            state: "active".into(),
            quota_bytes: 0,
            must_change_password: false,
            session_epoch: 0,
            guest: false,
            created: 1,
            password_changed: 1,
            privacy_mode: false,
            display_name: "PIM Test".into(),
            email: "pim@example.test".into(),
            timezone: "UTC".into(),
            locale: "en".into(),
            csrf: String::new(),
            sid: String::new(),
            restricted: false,
            device_id: String::new(),
        }
    }
    fn setup() -> (tempfile::TempDir, Arc<Config>, SessionUser) {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("data");
        fs::create_dir(&root).unwrap();
        let mut config = Config::test(&root);
        config.trusted_proxies = Arc::new(vec!["127.0.0.1".into()]);
        db::initialize(&config).unwrap();
        let user = test_user();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,guest,created,password_changed) VALUES(?,?,?,?,0,'active',0,0,0,1,1)",params![user.id,user.username,user.role,security::password_hash("pim-test-password")]).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='pim'", []).unwrap();
        drop(conn);
        ensure_defaults(&config, &user).unwrap();
        (temporary, Arc::new(config), user)
    }
    fn calendar(uid: &str, summary: &str) -> Vec<u8> {
        format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART:20260828T010000Z\r\nDTEND:20260828T020000Z\r\nSUMMARY:{summary}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n").into_bytes()
    }
    fn auth_headers() -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        headers.insert(
            "authorization",
            HeaderValue::from_str(&format!("Basic {}", B64.encode("pimtest:pim-test-password"))).unwrap(),
        );
        headers
    }

    #[test]
    fn events_with_a_time_zone_and_changed_days_are_accepted() {
        let zone = "BEGIN:VTIMEZONE\r\nTZID:Asia/Seoul\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:+0900\r\nTZOFFSETTO:+0900\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n";
        let event = |uid: &str, extra: &str, hour: u32| {
            format!(
                "BEGIN:VEVENT\r\nUID:{uid}\r\n{extra}DTSTART;TZID=Asia/Seoul:20260828T{hour:02}0000\r\nDTEND;TZID=Asia/Seoul:20260828T{:02}0000\r\nEND:VEVENT\r\n",
                hour + 1
            )
        };
        let whole =
            |events: &str| format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{zone}{events}END:VCALENDAR\r\n").into_bytes();
        let changed = event("a", "RECURRENCE-ID;TZID=Asia/Seoul:20260904T100000\r\n", 15);
        let weekly = event("a", "RRULE:FREQ=WEEKLY\r\n", 10);
        let seen = validate_calendar(&whole(&format!("{changed}{weekly}"))).unwrap();
        // Ten in the morning in Seoul is one in the morning in UTC.
        assert_eq!(seen.start_ts, parse_ical_time("20260828T010000Z"));
        assert_eq!(seen.end_ts, parse_ical_time("20260828T020000Z"));
        assert!(repeats(&seen.payload));
        // In New York 02:30 does not exist on 8 March 2026 and 01:30 comes twice on 1 November.
        let at = |time: &str| property_time(&format!("DTSTART;TZID=America/New_York:{time}"));
        assert_eq!(at("20260308T023000"), parse_ical_time("20260308T073000Z"));
        assert_eq!(at("20261101T013000"), parse_ical_time("20261101T053000Z"));
        assert_eq!(property_time("DTSTART;TZID=Made/Up:20260828T100000"), None);
        assert!(validate_calendar(&whole(&format!("{weekly}{}", event("b", "", 12)))).is_err(), "two events");
        assert!(validate_calendar(&whole("")).is_err(), "no event");
    }
    #[test]
    fn payload_validation_is_bounded_and_floating_time_is_not_indexed_as_utc() {
        assert!(parse_ical_time("20260828T010000Z").is_some());
        assert!(parse_ical_time("20260828").is_some());
        assert_eq!(parse_ical_time("20260828T010000"), None);
        let valid=b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:event-1\r\nDTSTART:20260828T100000\r\nDTEND;TZID=Made/Up:20260828T110000\r\nSUMMARY:Local\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let parsed = validate_calendar(valid).unwrap();
        assert_eq!(parsed.start_ts, None);
        assert_eq!(parsed.end_ts, None);
        assert!(validate_calendar(b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nEND:VCALENDAR\r\n").is_err());
        assert!(validate_vcard(b"BEGIN:VCARD\r\nVERSION:4.0\r\nUID:u\r\nEND:VCARD\r\n").is_err());
        assert!(normalize_payload(&vec![b'x'; MAX_OBJECT_BYTES + 1]).is_err());
        assert!(normalize_payload(b"x\0y").is_err());
    }

    #[test]
    fn report_parser_rejects_entities_namespaces_and_empty_capture_leaks() {
        let request=parse_report(br#"<D:sync-collection xmlns:D="DAV:"><D:sync-token/><D:prop><D:href>/caldav/pim-user-1/personal/a.ics</D:href></D:prop></D:sync-collection>"#).unwrap();
        assert_eq!(request.kind, ReportKind::SyncCollection);
        assert!(request.sync_token.is_none());
        assert_eq!(request.hrefs, vec!["/caldav/pim-user-1/personal/a.ics"]);
        assert!(matches!(
            parse_report(br#"<C:calendar-query xmlns:C="wrong"/>"#),
            Err(PimError::Bad("report-namespace-mismatch"))
        ));
        assert!(matches!(
            parse_report(br#"<!DOCTYPE x [<!ENTITY y "z">]><D:sync-collection xmlns:D="DAV:"/>"#),
            Err(PimError::Bad("invalid-report"))
        ));
    }

    #[test]
    fn conditional_writes_use_transactional_etag_and_sync_revision() {
        let (_temporary, config, user) = setup();
        let collection = collection_by_slug(&config, &user, Kind::Calendar, "personal").unwrap().unwrap();
        let first = write_object(
            &config,
            &user,
            &collection,
            "event.ics",
            "text/calendar",
            &calendar("event-1", "First"),
            None,
            None,
        )
        .unwrap();
        assert!(first.created);
        assert_eq!(first.object.revision, 1);
        let stale_collection = collection.clone();
        let mut replace_headers = HeaderMap::new();
        replace_headers.insert("if-match", HeaderValue::from_str(&first.object.etag).unwrap());
        replace_headers
            .insert("if", HeaderValue::from_str(&format!("(<{}>)", sync_token_parts(&collection.id, 1))).unwrap());
        let second = write_object(
            &config,
            &user,
            &stale_collection,
            "event.ics",
            "text/calendar",
            &calendar("event-1", "Second"),
            Some(&replace_headers),
            None,
        )
        .unwrap();
        assert!(!second.created);
        assert_eq!(second.object.revision, 2);
        assert_ne!(first.object.etag, second.object.etag);
        let mut stale = HeaderMap::new();
        stale.insert("if", HeaderValue::from_str(&format!("(<{}>)", sync_token_parts(&collection.id, 1))).unwrap());
        assert!(matches!(
            write_object(
                &config,
                &user,
                &stale_collection,
                "other.ics",
                "text/calendar",
                &calendar("event-2", "Other"),
                Some(&stale),
                None
            ),
            Err(PimError::Precondition)
        ));
        let mut no_replace = HeaderMap::new();
        no_replace.insert("if-none-match", HeaderValue::from_static("*"));
        assert!(matches!(
            write_object(
                &config,
                &user,
                &collection,
                "event.ics",
                "text/calendar",
                &calendar("event-1", "Again"),
                Some(&no_replace),
                None
            ),
            Err(PimError::Precondition)
        ));
        assert!(matches!(
            write_object(&config, &user, &collection, "bad.ics", "application/json", b"{}", None, None),
            Err(PimError::Status(StatusCode::UNSUPPORTED_MEDIA_TYPE))
        ));
        assert!(matches!(
            write_object(&config, &user, &collection, "bad.ics", "text/calendar", b"not a calendar", None, None),
            Err(PimError::Conflict("invalid-pim-object"))
        ));
        let current = object_by_href(&config, &collection, "event.ics").unwrap().unwrap();
        let mut stale_delete = HeaderMap::new();
        stale_delete.insert("if-match", HeaderValue::from_str(&first.object.etag).unwrap());
        assert!(matches!(
            delete_object(&config, &user, &collection, &current, Some(&stale_delete)),
            Err(PimError::Precondition)
        ));
        let mut delete = HeaderMap::new();
        delete.insert("if-match", HeaderValue::from_str(&second.object.etag).unwrap());
        delete_object(&config, &user, &collection, &current, Some(&delete)).unwrap();
        assert!(object_by_href(&config, &collection, "event.ics").unwrap().is_none());
        let conn = db::open_readonly(&config.db).unwrap();
        assert_eq!(
            conn.query_row("SELECT count(*) FROM pim_changes WHERE collection_id=?", params![collection.id], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            3
        );
    }

    #[test]
    fn google_calendar_writes_queue_outbox_and_reader_links_are_rejected() {
        let (_temporary, config, user) = setup();
        let collection = collection_by_slug(&config, &user, Kind::Calendar, "personal").unwrap().unwrap();
        crate::apps::install_for_test(&config, "google-calendar", "").unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO google_calendar_links(id,owner_id,local_collection_id,remote_calendar_id,access_role,color,selected,sync_token,last_sync,last_error,created,updated) VALUES('google-link-writer-123456',?,?,?,'writer','#4285F4FF',1,'',0,'',1,1)",params![user.id,collection.id,"primary@example.test"]).unwrap();
        drop(conn);
        let first = write_object(
            &config,
            &user,
            &collection,
            "google-write.ics",
            "text/calendar",
            &calendar("google-write-1", "Queued"),
            None,
            None,
        )
        .unwrap();
        let conn = db::open_readonly(&config.db).unwrap();
        assert_eq!(
            conn.query_row(
                "SELECT operation FROM google_calendar_outbox WHERE local_object_id=?",
                params![first.object.id],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "upsert"
        );
        drop(conn);
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE app_installs SET state='disabled' WHERE app_id='google-calendar'", []).unwrap();
        drop(conn);
        assert!(matches!(
            write_object(
                &config,
                &user,
                &collection,
                "google-disabled.ics",
                "text/calendar",
                &calendar("google-disabled", "Blocked"),
                None,
                None
            ),
            Err(PimError::Conflict("pim-read-only-collection"))
        ));
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE app_installs SET state='installed' WHERE app_id='google-calendar'", []).unwrap();
        conn.execute(
            "UPDATE google_calendar_links SET access_role='reader' WHERE local_collection_id=?",
            params![collection.id],
        )
        .unwrap();
        drop(conn);
        assert!(matches!(
            write_object(
                &config,
                &user,
                &collection,
                "google-readonly.ics",
                "text/calendar",
                &calendar("google-write-2", "Blocked"),
                None,
                None
            ),
            Err(PimError::Conflict("pim-read-only-collection"))
        ));
    }

    #[tokio::test]
    async fn dav_handler_enforces_https_and_create_replace_get_conditions() {
        let (_temporary, config, user) = setup();
        let peer = "127.0.0.1:2048".parse::<SocketAddr>().unwrap();
        let uri: Uri = format!("/caldav/{}/personal/handler.ics", user.id).parse().unwrap();
        let payload = calendar("handler-1", "Handler");
        let insecure = handle(
            Arc::clone(&config),
            peer,
            Method::OPTIONS,
            "/caldav/".parse().unwrap(),
            HeaderMap::new(),
            Body::empty(),
        )
        .await;
        assert_eq!(insecure.status(), StatusCode::FORBIDDEN);
        let options = handle(
            Arc::clone(&config),
            peer,
            Method::OPTIONS,
            "/caldav/".parse().unwrap(),
            auth_headers(),
            Body::empty(),
        )
        .await;
        assert_eq!(options.status(), StatusCode::NO_CONTENT);
        let advertised = options.headers().get("dav").unwrap().to_str().unwrap();
        assert!(!advertised.split(',').any(|value| value.trim() == "2"));
        let mut create_headers = auth_headers();
        create_headers.insert("content-type", HeaderValue::from_static("text/calendar"));
        create_headers.insert("if-none-match", HeaderValue::from_static("*"));
        let created =
            handle(Arc::clone(&config), peer, Method::PUT, uri.clone(), create_headers, Body::from(payload.clone()))
                .await;
        assert_eq!(created.status(), StatusCode::CREATED);
        let etag = created.headers().get("etag").unwrap().clone();
        let mut replace_headers = auth_headers();
        replace_headers.insert("content-type", HeaderValue::from_static("text/calendar"));
        replace_headers.insert("if-match", etag.clone());
        let replaced =
            handle(Arc::clone(&config), peer, Method::PUT, uri.clone(), replace_headers, Body::from(payload)).await;
        assert_eq!(replaced.status(), StatusCode::NO_CONTENT);
        let fetched = handle(Arc::clone(&config), peer, Method::GET, uri.clone(), auth_headers(), Body::empty()).await;
        assert_eq!(fetched.status(), StatusCode::OK);
        let current_etag = fetched.headers().get("etag").unwrap().clone();
        let body = to_bytes(fetched.into_body(), MAX_OBJECT_BYTES).await.unwrap();
        assert!(String::from_utf8_lossy(&body).contains("UID:handler-1"));
        let mut cached_headers = auth_headers();
        cached_headers.insert("if-none-match", current_etag);
        let cached = handle(config, peer, Method::GET, uri, cached_headers, Body::empty()).await;
        assert_eq!(cached.status(), StatusCode::NOT_MODIFIED);
    }

    #[tokio::test]
    async fn apps_make_name_and_colour_calendars_with_their_own_prefixes() {
        let (_temporary, config, user) = setup();
        let peer = "127.0.0.1:2050".parse::<SocketAddr>().unwrap();
        let send = |method: &str, path: String, body: &str| {
            let (config, method, body) = (Arc::clone(&config), method.parse::<Method>().unwrap(), body.to_owned());
            async move {
                let answer = handle(config, peer, method, path.parse().unwrap(), auth_headers(), body.into()).await;
                let status = answer.status().as_u16();
                (status, String::from_utf8(to_bytes(answer.into_body(), MAX_DAV_XML).await.unwrap().to_vec()).unwrap())
            }
        };
        let home = format!("/caldav/{}", user.id);
        let named = r##"<x0:mkcalendar xmlns:x0="urn:ietf:params:xml:ns:caldav" xmlns:x1="DAV:" xmlns:x2="http://apple.com/ns/ical/"><x1:set><x1:prop><x1:displayname>Work &amp; home</x1:displayname><x2:calendar-color symbolic-color="custom">#FF2968FF</x2:calendar-color><x2:calendar-order>3</x2:calendar-order><x0:supported-calendar-component-set><x0:comp name="VEVENT"/></x0:supported-calendar-component-set></x1:prop></x1:set></x0:mkcalendar>"##;
        let place = format!("{home}/8A1B0C9D-1111-4222-8333-444455556666/");
        assert_eq!(send("MKCALENDAR", place.clone(), named).await.0, 201);
        assert_eq!(send("MKCALENDAR", place.clone(), "").await.0, 405);
        assert_eq!(send("MKCALENDAR", format!("/carddav/{}/more/", user.id), "").await.0, 403);
        assert_eq!(send("MKCOL", format!("/carddav/{}/more/", user.id), "").await.0, 201);
        assert_eq!(send("MKCALENDAR", format!("{home}/a%20b/"), "").await.0, 403);
        let (_, seen) = send("PROPFIND", place.clone(), "").await;
        assert!(seen.contains("<D:displayname>Work &amp; home</D:displayname>"), "{seen}");
        assert!(seen.contains("<I:calendar-color>#FF2968FF</I:calendar-color>"), "{seen}");
        let change = r##"<propertyupdate xmlns="DAV:"><set><prop><displayname>Mine</displayname><c xmlns="urn:x">1</c></prop></set><set><prop><calendar-color xmlns="http://apple.com/ns/ical/">#112233</calendar-color></prop></set></propertyupdate>"##;
        let (status, told) = send("PROPPATCH", place.clone(), change).await;
        assert_eq!(status, 207);
        let (kept, refused) = told.split_once("200 OK").unwrap();
        assert!(kept.contains("<displayname xmlns=\"DAV:\"/>") && kept.contains("<calendar-color xmlns="), "{told}");
        assert!(refused.contains("<c xmlns=\"urn:x\"/>") && refused.contains("403 Forbidden"), "{told}");
        let (_, seen) = send("PROPFIND", place.clone(), "").await;
        assert!(seen.contains(">Mine<") && seen.contains(">#112233<"), "{seen}");
        let bare = r#"<propertyupdate xmlns="DAV:"><set><prop><c xmlns="">1</c><d xmlns="urn:a&amp;b"/></prop></set></propertyupdate>"#;
        let (_, told) = send("PROPPATCH", place.clone(), bare).await;
        assert!(told.contains("<c xmlns=\"\"/><d xmlns=\"urn:a&amp;b\"/>") && !told.contains("200 OK"), "{told}");
        assert_eq!(send("PROPPATCH", place.clone(), "<a:b xmlns=\"DAV:\"/>").await.0, 400);
        assert_eq!(send("PROPPATCH", place.clone(), "<!DOCTYPE a [<!ENTITY b \"c\">]><a>&b;</a>").await.0, 400);
        assert_eq!(send("DELETE", format!("{home}/personal/"), "").await.0, 403);
        // One that comes from Google keeps the name and the colour it has there.
        db::open(&config.db).unwrap().execute("INSERT INTO google_calendar_links(id,owner_id,local_collection_id,remote_calendar_id,access_role,color,selected,sync_token,last_sync,last_error,created,updated) SELECT 'google-link-named-123456',owner_id,id,'primary@example.test','writer','#4285F4FF',1,'',0,'',1,1 FROM pim_collections WHERE slug='personal' AND owner_id=?", params![user.id]).unwrap();
        let (_, told) = send("PROPPATCH", format!("{home}/personal/"), change).await;
        assert!(!told.contains("200 OK") && told.contains("<displayname"), "{told}");
        assert_eq!(send("DELETE", place, "").await.0, 204);
    }

    #[tokio::test]
    async fn report_accepts_client_depth_zero_and_one_but_refuses_infinity() {
        // Real CalDAV clients (Thunderbird, Evolution, the caldav Python
        // library) address collection reports with Depth 1. Rejecting that
        // header made shNAS unusable from a standard client even though every
        // hand-written request in the E2E gate passed.
        let (_temporary, config, user) = setup();
        let peer = "127.0.0.1:2048".parse::<SocketAddr>().unwrap();
        let collection_uri: Uri = format!("/caldav/{}/personal/", user.id).parse().unwrap();
        let object_uri: Uri = format!("/caldav/{}/personal/depth.ics", user.id).parse().unwrap();
        let mut create = auth_headers();
        create.insert("content-type", HeaderValue::from_static("text/calendar"));
        assert_eq!(
            handle(
                Arc::clone(&config),
                peer,
                Method::PUT,
                object_uri,
                create,
                Body::from(calendar("depth-1", "Depth probe"))
            )
            .await
            .status(),
            StatusCode::CREATED
        );
        let query=br#"<?xml version="1.0" encoding="utf-8"?><C:calendar-query xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav"><D:prop><D:getetag/><C:calendar-data/></D:prop><C:filter><C:comp-filter name="VCALENDAR"><C:comp-filter name="VEVENT"/></C:comp-filter></C:filter></C:calendar-query>"#;
        let report_method = Method::from_bytes(b"REPORT").unwrap();
        for depth in ["0", "1"] {
            let mut headers = auth_headers();
            headers.insert("content-type", HeaderValue::from_static("application/xml"));
            headers.insert("depth", HeaderValue::from_str(depth).unwrap());
            let response = handle(
                Arc::clone(&config),
                peer,
                report_method.clone(),
                collection_uri.clone(),
                headers,
                Body::from(query.to_vec()),
            )
            .await;
            assert_eq!(response.status(), StatusCode::MULTI_STATUS, "depth {depth} must be accepted");
            let body = to_bytes(response.into_body(), MAX_DAV_XML).await.unwrap();
            assert!(String::from_utf8_lossy(&body).contains("Depth probe"), "depth {depth} must return members");
        }
        let mut absent = auth_headers();
        absent.insert("content-type", HeaderValue::from_static("application/xml"));
        assert_eq!(
            handle(
                Arc::clone(&config),
                peer,
                report_method.clone(),
                collection_uri.clone(),
                absent,
                Body::from(query.to_vec())
            )
            .await
            .status(),
            StatusCode::MULTI_STATUS
        );
        let mut infinite = auth_headers();
        infinite.insert("content-type", HeaderValue::from_static("application/xml"));
        infinite.insert("depth", HeaderValue::from_static("infinity"));
        assert_eq!(
            handle(config, peer, report_method, collection_uri, infinite, Body::from(query.to_vec())).await.status(),
            StatusCode::BAD_REQUEST
        );
    }
}

#[cfg(test)]
mod password_protocol_security_tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, Config, HeaderMap) {
        let temporary = tempfile::tempdir().unwrap();
        let mut config = Config::test(temporary.path());
        config.trusted_proxies = Arc::new(vec!["127.0.0.1".into()]);
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        let verifier = security::password_hash("Synthetic-Protocol-Test!782");
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES('protocol-security-user','protocol-security-user','user',?,0,'active',0,0,1)",params![verifier]).unwrap();
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name=?", params!["pim"]).unwrap();
        drop(conn);
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        headers.insert("cf-connecting-ip", HeaderValue::from_static("198.51.100.230"));
        headers.insert(
            "authorization",
            HeaderValue::from_str(&format!(
                "Basic {}",
                B64.encode("protocol-security-user:Synthetic-Protocol-Test!782")
            ))
            .unwrap(),
        );
        (temporary, config, headers)
    }
    #[test]
    fn a_second_factor_closes_calendars_to_the_account_password() {
        let (_temporary, config, headers) = fixture();
        let peer = "127.0.0.1:4000".parse().unwrap();
        assert!(basic_auth(&config, peer, &headers).is_ok());
        // With a second factor only a password made for this protocol opens it.
        let conn = db::open(&config.db).unwrap();
        conn.execute(
            "INSERT INTO security_credentials(user_id,totp_secret,created) VALUES('protocol-security-user',x'00',1)",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO dav_passwords(id,owner_id,verifier,created,revoked) VALUES('app','protocol-security-user',?,1,0)", params![security::password_hash("Synthetic-App-Password!")]).unwrap();
        assert_eq!(basic_auth(&config, peer, &headers).unwrap_err().status(), StatusCode::UNAUTHORIZED);
        let mut app = headers.clone();
        let basic = format!("Basic {}", B64.encode("protocol-security-user:Synthetic-App-Password!"));
        app.insert("authorization", HeaderValue::from_str(&basic).unwrap());
        assert!(basic_auth(&config, peer, &app).is_ok());
        conn.execute("DELETE FROM security_credentials", []).unwrap();
        drop(conn);
    }
    #[test]
    fn valid_sync_is_not_charged_and_failed_passwords_share_the_web_budget() {
        let (_temporary, config, headers) = fixture();
        let peer = "127.0.0.1:4000".parse().unwrap();

        for _ in 0..40 {
            assert!(basic_auth(&config, peer, &headers).is_ok());
        }
        let mut bad = headers.clone();
        bad.insert(
            "authorization",
            HeaderValue::from_str(&format!("Basic {}", B64.encode("protocol-security-user:Synthetic-Wrong-Only!")))
                .unwrap(),
        );
        for n in 1..=10 {
            bad.insert("cf-connecting-ip", HeaderValue::from_str(&format!("203.0.113.{n}")).unwrap());
            assert_eq!(basic_auth(&config, peer, &bad).unwrap_err().status(), StatusCode::UNAUTHORIZED);
        }
        bad.insert("cf-connecting-ip", HeaderValue::from_static("203.0.113.99"));
        assert_eq!(basic_auth(&config, peer, &bad).unwrap_err().status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(!auth::password_login_allowed(&config, peer, &bad, "PROTOCOL-SECURITY-USER").unwrap());
    }
}
