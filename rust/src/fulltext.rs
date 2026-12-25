use crate::{
    auth, catalog,
    config::Config,
    content_identity, db,
    document_extract::{OcrOptions, TextBuilder, TextExtraction},
    documents, jobs, paths,
};
use anyhow::{Context, Result, bail};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::Read,
    os::unix::fs::MetadataExt,
    path::Path,
};

#[derive(Clone, Debug)]
struct CatalogRow {
    namespace: String,
    path: String,
    name: String,
    size: i64,
    modified_ns: i64,
    ctime_ns: i64,
    device: i64,
    inode: i64,
    mime: String,
    content_version: i64,
    file_id: String,
}
#[derive(Clone, Debug)]
pub struct Hit {
    pub path: String,
    pub snippet: String,
    pub score: f64,
    pub file_id: String,
    pub content_version: i64,
    pub locations: Vec<Value>,
    pub language: String,
    pub method: String,
}
#[derive(Clone, Debug)]
struct ScopePolicy {
    options: OcrOptions,
    version: i64,
}
fn source_max() -> u64 {
    std::env::var("NAS_FULLTEXT_SOURCE_MAX_BYTES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(64 * 1024 * 1024)
        .clamp(1024 * 1024, 256 * 1024 * 1024)
}
fn result_max() -> usize {
    std::env::var("NAS_FULLTEXT_RESULT_MAX_BYTES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(4 * 1024 * 1024)
        .clamp(64 * 1024, 16 * 1024 * 1024)
}
fn queue_batch() -> usize {
    std::env::var("NAS_FULLTEXT_QUEUE_BATCH").ok().and_then(|v| v.parse().ok()).unwrap_or(2048).clamp(32, 20_000)
}
/// Most of a library may be photos that need no job, so more is looked up than may be queued.
fn lookup_batch() -> usize {
    queue_batch() * 4
}
fn job_lease() -> i64 {
    std::env::var("NAS_DOCRENDER_TIMEOUT")
        .ok()
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(120)
        .clamp(1, 600)
        .saturating_add(60)
        .max(300)
}
fn suffix(path: &str) -> &str {
    Path::new(path).extension().and_then(|v| v.to_str()).unwrap_or("")
}
const PLAIN_SUFFIXES: &[&str] = &[
    "txt", "md", "log", "csv", "tsv", "json", "yml", "yaml", "xml", "ini", "conf", "toml", "sql", "js", "mjs", "ts",
    "py", "java", "c", "cc", "cpp", "h", "hpp", "go", "rs", "rb", "php", "sh", "bash", "css", "html", "htm", "tex",
];
const OFFICE_SUFFIXES: &[&str] = &[
    "pdf", "doc", "docx", "odt", "rtf", "dot", "dotx", "wps", "pages", "xls", "xlsx", "ods", "xlsm", "numbers", "ppt",
    "pptx", "odp", "pps", "ppsx", "key",
];
const NATIVE_SUFFIXES: &[&str] = &["hwp", "hwpx"];
const IMAGE_SUFFIXES: &[&str] = &["png", "jpg", "jpeg", "webp", "tif", "tiff", "bmp"];
const TERMINAL_ERRORS: &str =
    "'ocr-disabled','document-encrypted','document-format-unsupported','document-invalid','document-budget-exceeded'";
fn plain_suffix(value: &str) -> bool {
    PLAIN_SUFFIXES.contains(&value.to_ascii_lowercase().as_str())
}
fn image_suffix(value: &str) -> bool {
    IMAGE_SUFFIXES.contains(&value.to_ascii_lowercase().as_str())
}
fn policy_sensitive(path: &str) -> bool {
    let ext = suffix(path).to_ascii_lowercase();
    OFFICE_SUFFIXES.contains(&ext.as_str()) || image_suffix(&ext)
}
fn supported(path: &str) -> bool {
    let ext = suffix(path).to_ascii_lowercase();
    PLAIN_SUFFIXES.iter().chain(OFFICE_SUFFIXES).chain(NATIVE_SUFFIXES).chain(IMAGE_SUFFIXES).any(|value| *value == ext)
}
fn suffix_sql(column: &str, suffixes: impl Iterator<Item = &'static str>) -> String {
    format!("file_suffix({column}) IN ({})", suffixes.map(|ext| format!("'{ext}'")).collect::<Vec<_>>().join(","))
}
/// `converter`: without the document service only plain text can be read. The rest waits for it and
/// is not tried in vain, because a file that failed too often is left alone for weeks.
fn readable_sql(column: &str, converter: bool) -> String {
    if converter { supported_sql(column) } else { suffix_sql(column, PLAIN_SUFFIXES.iter().copied()) }
}
fn supported_sql(column: &str) -> String {
    suffix_sql(
        column,
        PLAIN_SUFFIXES.iter().chain(OFFICE_SUFFIXES).chain(NATIVE_SUFFIXES).chain(IMAGE_SUFFIXES).copied(),
    )
}
fn sensitive_sql(column: &str) -> String {
    suffix_sql(column, OFFICE_SUFFIXES.iter().chain(IMAGE_SUFFIXES).copied())
}
fn expected_policy_sql() -> String {
    format!(
        "CASE WHEN ({}) THEN COALESCE((SELECT policy.version FROM fulltext_scope_policy policy WHERE policy.namespace=f.namespace),1) ELSE 0 END",
        sensitive_sql("f.path")
    )
}
fn valid_namespace(namespace: &str) -> bool {
    namespace == "shared"
        || namespace.strip_prefix("home:").or_else(|| namespace.strip_prefix("team:")).is_some_and(|id| {
            !id.is_empty()
                && id.len() <= 256
                && !id.contains(['/', '\\', ':'])
                && !id.chars().any(char::is_control)
                && !matches!(id, "." | "..")
        })
}
fn policy_in(conn: &rusqlite::Connection, namespace: &str) -> Result<ScopePolicy> {
    if !valid_namespace(namespace) {
        bail!("fulltext-namespace-forbidden")
    }
    Ok(conn
        .query_row(
            "SELECT ocr_enabled,languages,version FROM fulltext_scope_policy WHERE namespace=?",
            params![namespace],
            |row| {
                Ok(ScopePolicy {
                    options: OcrOptions { enabled: row.get(0)?, languages: row.get(1)? },
                    version: row.get(2)?,
                })
            },
        )
        .optional()?
        .unwrap_or(ScopePolicy { options: OcrOptions::default(), version: 1 }))
}
fn version_for(policy: &ScopePolicy, path: &str) -> i64 {
    if policy_sensitive(path) { policy.version } else { 0 }
}
fn policy_manager(conn: &rusqlite::Connection, config: &Config, user: &auth::SessionUser, scope: &str) -> Result<bool> {
    auth::scope_root_checked(conn, config, user, scope, false)?;
    if user.guest {
        return Ok(false);
    }
    let role: String = conn.query_row("SELECT role FROM users WHERE id=?", params![user.id], |row| row.get(0))?;
    if scope == "home" {
        return Ok(true);
    }
    if scope == "shared" || scope.starts_with("home:") {
        return Ok(role == "admin");
    }
    if let Some(team) = scope.strip_prefix("team:") {
        return Ok(conn.query_row("SELECT EXISTS(SELECT 1 FROM team_folders f WHERE f.id=? AND (f.created_by=? OR EXISTS(SELECT 1 FROM folder_grants grant_row WHERE grant_row.folder_id=f.id AND grant_row.access='manage' AND ((grant_row.subject_kind='user' AND grant_row.subject_id=?) OR (grant_row.subject_kind='group' AND EXISTS(SELECT 1 FROM group_members member WHERE member.group_id=grant_row.subject_id AND member.user_id=?))))))",params![team,user.id,user.id,user.id],|row|row.get(0))?);
    }
    Ok(false)
}
pub fn policy(config: &Config, user: &auth::SessionUser, scope: &str) -> Result<Value> {
    let conn = db::open_readonly(&config.db)?;
    auth::scope_root_checked(&conn, config, user, scope, false)?;
    let namespace = catalog::namespace(user, scope);
    let value = policy_in(&conn, &namespace)?;
    Ok(
        json!({"v":1,"scope":scope,"ocr_enabled":value.options.enabled,"languages":value.options.languages,"version":value.version,"can_manage":policy_manager(&conn,config,user,scope)?,"processing":"local-docrender","external_ai":false,"vault_plaintext_index":false}),
    )
}
pub fn update_policy(
    config: &Config,
    user: &auth::SessionUser,
    scope: &str,
    options: OcrOptions,
    expected: i64,
) -> Result<Value> {
    options.validate()?;
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if !policy_manager(&tx, config, user, scope)? {
        bail!("forbidden")
    }
    let namespace = catalog::namespace(user, scope);
    let old = policy_in(&tx, &namespace)?;
    if expected != old.version {
        bail!("search-policy-changed")
    }
    if old.options == options {
        tx.commit()?;
        return policy(config, user, scope);
    }
    let version = old.version.checked_add(1).context("search-policy-version-exhausted")?;
    let now = auth::now();
    tx.execute("INSERT INTO fulltext_scope_policy(namespace,ocr_enabled,languages,version,updated,updated_by) VALUES(?,?,?,?,?,?) ON CONFLICT(namespace) DO UPDATE SET ocr_enabled=excluded.ocr_enabled,languages=excluded.languages,version=excluded.version,updated=excluded.updated,updated_by=excluded.updated_by",params![namespace,options.enabled,options.languages,version,now,user.id])?;
    // Remove body, term positions and locations in the policy transaction. A
    // retained running worker must match this version again before publication.
    let sensitive = sensitive_sql("path");
    let with_text = tx
        .prepare(&format!(
            "SELECT path FROM file_catalog WHERE namespace=? AND directory=0 AND search_text<>'' AND ({sensitive})"
        ))?
        .query_map(params![namespace], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for path in with_text {
        catalog::keep_name_words(&tx, &namespace, &path)?;
    }
    tx.execute(&format!("UPDATE file_catalog SET search_text='',search_text_state='unread' WHERE namespace=? AND directory=0 AND ({sensitive})"),params![namespace])?;
    tx.execute(&format!("DELETE FROM fulltext_documents WHERE namespace=? AND ({sensitive})"), params![namespace])?;
    tx.execute("UPDATE core_jobs SET state='cancelled',owner=NULL,lease_expires=0,updated=? WHERE kind='fulltext.extract' AND state='queued' AND json_extract(CASE WHEN json_valid(payload) THEN payload ELSE '{}' END,'$.namespace')=? AND COALESCE(json_extract(CASE WHEN json_valid(payload) THEN payload ELSE '{}' END,'$.policy_version'),0)>0",params![now,namespace])?;
    tx.execute("INSERT INTO fulltext_schedule_state(namespace,pending,updated) VALUES(?,1,?) ON CONFLICT(namespace) DO UPDATE SET pending=1,updated=excluded.updated",params![namespace,now])?;
    tx.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'search.ocr-policy',?,?,?)",
        params![
            user.id,
            scope,
            json!({"ocr_enabled":options.enabled,"languages":options.languages,"version":version}).to_string(),
            now
        ],
    )?;
    tx.commit()?;
    jobs::wake(config);
    policy(config, user, scope)
}
pub fn capabilities() -> Value {
    json!({"protocol":2,"formats":{"plain":PLAIN_SUFFIXES,"office_pdf":OFFICE_SUFFIXES,"native":NATIVE_SUFFIXES,"ocr_images":IMAGE_SUFFIXES},"converter_configured":documents::docrender_enabled(),"converter_readiness":"reported-by-docrender-health","ocr_default":false,"ocr_languages":["kor","eng","kor+eng","eng+kor"],"source_max_bytes":source_max(),"text_max_bytes":result_max(),"max_segments":crate::document_extract::MAX_SEGMENTS,"max_pages_hard":500,"vault_plaintext_index":false,"external_ai":false,"hwp_notice":"본 제품은 한글과컴퓨터의 한글 문서 파일(.hwp) 공개 문서를 참고하여 개발하였습니다."})
}

fn ns_time(sec: i64, nsec: i64) -> i64 {
    sec.saturating_mul(1_000_000_000).saturating_add(nsec)
}
fn same(row: &CatalogRow, meta: &fs::Metadata) -> bool {
    meta.is_file()
        && !meta.file_type().is_symlink()
        && i64::try_from(meta.len()).ok() == Some(row.size)
        && i64::try_from(meta.dev()).ok() == Some(row.device)
        && i64::try_from(meta.ino()).ok() == Some(row.inode)
        && ns_time(meta.mtime(), meta.mtime_nsec()) == row.modified_ns
        && ns_time(meta.ctime(), meta.ctime_nsec()) == row.ctime_ns
}
fn read_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CatalogRow> {
    Ok(CatalogRow {
        namespace: row.get(0)?,
        path: row.get(1)?,
        name: row.get(2)?,
        size: row.get(3)?,
        modified_ns: row.get(4)?,
        ctime_ns: row.get(5)?,
        device: row.get(6)?,
        inode: row.get(7)?,
        mime: row.get(8)?,
        content_version: row.get(9)?,
        file_id: row.get(10)?,
    })
}
fn catalog_row(config: &Config, namespace: &str, path: &str) -> Result<Option<CatalogRow>> {
    let conn = db::open_readonly(&config.db)?;
    Ok(conn.query_row("SELECT namespace,path,name,size,modified_ns,ctime_ns,device,inode,mime,content_version,file_id FROM file_catalog WHERE namespace=? AND path=? AND deleted=0 AND directory=0 AND content_pending=0",params![namespace,path],read_row).optional()?)
}
fn clean_text(raw: &[u8], max: usize) -> (String, bool) {
    let decoded = String::from_utf8_lossy(raw);
    let (text, truncated) = crate::document_extract::normalize_text(&decoded, max);
    (text, truncated || raw.len() > max)
}
fn plain_text(mut file: File) -> Result<(String, bool)> {
    let max = result_max();
    let mut raw = Vec::with_capacity(max.saturating_add(1));
    file.by_ref().take(max.saturating_add(1) as u64).read_to_end(&mut raw)?;
    Ok(clean_text(&raw, max))
}

fn store_record_in(
    conn: &rusqlite::Connection,
    row: &CatalogRow,
    status: &str,
    body: &str,
    truncated: bool,
    error: Option<&str>,
    policy_version: i64,
    extraction: Option<&TextExtraction>,
    now: i64,
) -> Result<()> {
    let current=conn.prepare_cached("SELECT size,modified_ns,ctime_ns,device,inode,content_version,file_id FROM file_catalog WHERE namespace=? AND path=? AND deleted=0 AND directory=0 AND content_pending=0")?.query_row(params![row.namespace,row.path],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?,r.get::<_,i64>(5)?,r.get::<_,String>(6)?))).optional()?;
    if current
        != Some((
            row.size,
            row.modified_ns,
            row.ctime_ns,
            row.device,
            row.inode,
            row.content_version,
            row.file_id.clone(),
        ))
    {
        bail!("fulltext-source-changed")
    }
    if version_for(&policy_in(conn, &row.namespace)?, &row.path) != policy_version {
        bail!("fulltext-policy-changed")
    }
    let (body, normalized_truncated) =
        if status == "ready" { clean_text(body.as_bytes(), result_max()) } else { (String::new(), false) };
    let name = icu_normalizer::ComposingNormalizer::new_nfc().normalize(&row.name).into_owned();
    let (method, language, metadata) = if let Some(extracted) = extraction {
        extracted.validate(result_max())?;
        if extracted.text != body || status != "ready" {
            bail!("fulltext-invalid-response")
        }
        (extracted.method.as_str(),extracted.language.as_str(),json!({"v":2,"pages_total":extracted.pages_total,"pages_indexed":extracted.pages_indexed,"warnings":extracted.warnings}).to_string())
    } else {
        ("", "und", "{}".to_owned())
    };
    conn.prepare_cached("INSERT INTO fulltext_documents(namespace,path,name,size,modified_ns,ctime_ns,device,inode,mime,status,body,truncated,error_code,updated,content_version,file_id,policy_version,extraction_method,language,extraction_metadata) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(namespace,path) DO UPDATE SET name=excluded.name,size=excluded.size,modified_ns=excluded.modified_ns,ctime_ns=excluded.ctime_ns,device=excluded.device,inode=excluded.inode,mime=excluded.mime,status=excluded.status,body=excluded.body,truncated=excluded.truncated,error_code=excluded.error_code,updated=excluded.updated,content_version=excluded.content_version,file_id=excluded.file_id,policy_version=excluded.policy_version,extraction_method=excluded.extraction_method,language=excluded.language,extraction_metadata=excluded.extraction_metadata")?.execute(params![row.namespace,row.path,name,row.size,row.modified_ns,row.ctime_ns,row.device,row.inode,row.mime,status,body,truncated||normalized_truncated,error.map(|value|value.chars().take(64).collect::<String>()),now,row.content_version,row.file_id,policy_version,method,language,metadata])?;
    let id: i64 = conn
        .prepare_cached("SELECT id FROM fulltext_documents WHERE namespace=? AND path=?")?
        .query_row(params![row.namespace, row.path], |value| value.get(0))?;
    conn.prepare_cached("DELETE FROM fulltext_segments WHERE document_id=?")?.execute(params![id])?;
    if let Some(extracted) = extraction {
        for (ordinal, segment) in extracted.segments.iter().enumerate() {
            conn.execute("INSERT INTO fulltext_segments(document_id,ordinal,start_byte,end_byte,page,section,paragraph,page_kind,method) VALUES(?,?,?,?,?,?,?,?,?)",params![id,ordinal as i64,segment.start_byte as i64,segment.end_byte as i64,segment.page,segment.section,segment.paragraph,segment.page_kind,segment.method])?;
            let segment_id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO fulltext_segment_fts(rowid,body) VALUES(?,?)",
                params![segment_id, &body[segment.start_byte..segment.end_byte]],
            )?;
        }
    }
    if status == "failed" || status == "too_large" || (status == "ready" && body.is_empty()) {
        let had_text = conn
            .prepare_cached("SELECT search_text<>'' FROM file_catalog WHERE namespace=? AND path=?")?
            .query_row(params![row.namespace, row.path], |value| value.get::<_, bool>(0))?;
        conn.prepare_cached("UPDATE file_catalog SET search_text='',search_text_state=? WHERE namespace=? AND path=? AND content_version=?")?.execute(params![if status=="ready"{"empty"}else{"error"},row.namespace,row.path,row.content_version])?;
        // The words of a text that is gone go with it. Those of the name stay.
        if had_text {
            catalog::keep_name_words(conn, &row.namespace, &row.path)?;
        }
    }
    Ok(())
}
#[cfg(test)]
fn store_in(
    conn: &rusqlite::Connection,
    row: &CatalogRow,
    status: &str,
    body: &str,
    truncated: bool,
    error: Option<&str>,
    now: i64,
) -> Result<()> {
    let version = version_for(&policy_in(conn, &row.namespace)?, &row.path);
    store_record_in(conn, row, status, body, truncated, error, version, None, now)
}
#[cfg(test)]
fn store(
    config: &Config,
    row: &CatalogRow,
    status: &str,
    body: &str,
    truncated: bool,
    error: Option<&str>,
) -> Result<()> {
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    store_in(&tx, row, status, body, truncated, error, auth::now())?;
    tx.commit()?;
    Ok(())
}
fn store_job_result(
    config: &Config,
    row: &CatalogRow,
    status: &str,
    body: &str,
    truncated: bool,
    error: Option<&str>,
    extraction: Option<&TextExtraction>,
    job: &jobs::Job,
    owner: &str,
) -> Result<()> {
    let (_, _, version, policy_version) = payload(&job.payload)?;
    if version != Some(row.content_version) {
        bail!("fulltext-source-changed")
    }
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let now = auth::now();
    let owns:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM core_jobs WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>MAX(?,CAST(strftime('%s','now') AS INTEGER)))",params![job.id,owner,job.fence,now],|r|r.get(0))?;
    if !owns {
        bail!("fulltext-job-lease-lost")
    }
    store_record_in(&tx, row, status, body, truncated, error, policy_version, extraction, now)?;
    tx.commit()?;
    Ok(())
}
fn store_for_job(
    config: &Config,
    row: &CatalogRow,
    status: &str,
    body: &str,
    truncated: bool,
    error: Option<&str>,
    job: &jobs::Job,
    owner: &str,
) -> Result<()> {
    store_job_result(config, row, status, body, truncated, error, None, job, owner)
}

/// Records what cannot be read and queues what can. What to do is looked up before anything is locked,
/// and recorded in short transactions, so a large library does not keep an upload waiting.
pub fn schedule_namespace(config: &Config, namespace: &str) -> Result<usize> {
    schedule_with(config, namespace, !crate::components::left_out("docrender"))
}
fn schedule_with(config: &Config, namespace: &str, converter: bool) -> Result<usize> {
    let supported = readable_sql("f.path", converter);
    let expected = expected_policy_sql();
    let mut conn = db::open(&config.db)?;
    let policy = policy_in(&conn, namespace)?;
    let mut orphans = conn
        .prepare("SELECT d.id FROM fulltext_documents d WHERE d.namespace=? AND NOT EXISTS(SELECT 1 FROM file_catalog f WHERE f.namespace=d.namespace AND f.path=d.path AND f.deleted=0 AND f.directory=0 AND f.content_pending=0)")?
        .query_map(params![namespace], |row| row.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter();
    let sql = format!(
        "SELECT f.namespace,f.path,f.name,f.size,f.modified_ns,f.ctime_ns,f.device,f.inode,f.mime,f.content_version,f.file_id FROM file_catalog f LEFT JOIN fulltext_documents d ON d.namespace=f.namespace AND d.path=f.path WHERE f.namespace=? AND f.deleted=0 AND f.directory=0 AND f.content_pending=0 AND ({supported}) AND (d.id IS NULL OR d.file_id<>f.file_id OR d.content_version<>f.content_version OR d.policy_version<>({expected}) OR d.size<>f.size OR d.modified_ns<>f.modified_ns OR d.ctime_ns<>f.ctime_ns OR d.device<>f.device OR d.inode<>f.inode OR ((d.status='queued' OR (d.status='failed' AND COALESCE(d.error_code,'') NOT IN ({TERMINAL_ERRORS}))) AND NOT EXISTS(SELECT 1 FROM core_jobs j WHERE j.kind='fulltext.extract' AND (j.state IN ('queued','running') OR (d.status='failed' AND j.state='failed')) AND json_extract(CASE WHEN json_valid(j.payload) THEN j.payload ELSE '{{}}' END,'$.namespace')=f.namespace AND json_extract(CASE WHEN json_valid(j.payload) THEN j.payload ELSE '{{}}' END,'$.path')=f.path AND json_extract(CASE WHEN json_valid(j.payload) THEN j.payload ELSE '{{}}' END,'$.content_version')=f.content_version AND COALESCE(json_extract(CASE WHEN json_valid(j.payload) THEN j.payload ELSE '{{}}' END,'$.policy_version'),0)=({expected})))) ORDER BY (d.id IS NOT NULL),f.path LIMIT ?"
    );
    let most = lookup_batch();
    let rows = conn
        .prepare(&sql)?
        .query_map(params![namespace, i64::try_from(most)?], read_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut pending = rows.len() == most;
    let mut rows = rows.into_iter();
    let mut queued = 0;
    let mut finished = false;
    while !finished {
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let began = std::time::Instant::now();
        let now = auth::now();
        if policy_in(&tx, namespace)?.version != policy.version {
            // Everything looked up is out of date; the next round starts again.
            (pending, finished) = (true, true);
        }
        while !finished && began.elapsed() < catalog::WRITER_TURN {
            if let Some(id) = orphans.next() {
                tx.prepare_cached("DELETE FROM fulltext_documents WHERE id=? AND NOT EXISTS(SELECT 1 FROM file_catalog f WHERE f.namespace=fulltext_documents.namespace AND f.path=fulltext_documents.path AND f.deleted=0 AND f.directory=0 AND f.content_pending=0)")?.execute(params![id])?;
                continue;
            }
            let Some(row) = rows.next() else {
                finished = true;
                break;
            };
            match schedule_row(&tx, &policy, &row, now) {
                Ok(job) => queued += usize::from(job),
                // Changed since it was looked up.
                Err(error) if error.to_string() == "fulltext-source-changed" => pending = true,
                Err(error) => return Err(error),
            }
            if queued == queue_batch() {
                (pending, finished) = (true, true);
            }
        }
        if finished {
            tx.execute("INSERT INTO fulltext_schedule_state(namespace,pending,updated) VALUES(?,?,?) ON CONFLICT(namespace) DO UPDATE SET pending=excluded.pending,updated=excluded.updated",params![namespace,pending,now])?;
        }
        tx.commit()?;
        if !finished {
            std::thread::sleep(catalog::WRITER_PAUSE);
        }
    }
    if queued > 0 || pending {
        jobs::wake(config);
    }
    for _ in 0..queued {
        crate::perf::job_enqueued();
    }
    Ok(queued)
}
/// Whether a job was queued for this file.
fn schedule_row(tx: &rusqlite::Transaction<'_>, policy: &ScopePolicy, row: &CatalogRow, now: i64) -> Result<bool> {
    let version = version_for(policy, &row.path);
    let refused = if row.size < 0 || u64::try_from(row.size).unwrap_or(u64::MAX) > source_max() {
        Some(("too_large", "source-too-large"))
    } else if image_suffix(suffix(&row.path)) && !policy.options.enabled {
        Some(("failed", "ocr-disabled"))
    } else {
        None
    };
    if let Some((status, reason)) = refused {
        store_record_in(tx, row, status, "", false, Some(reason), version, None, now)?;
        return Ok(false);
    }
    let key = format!(
        "{}:{}:{}:{}",
        row.namespace,
        hex::encode(crate::security::sha256(row.path.as_bytes())),
        row.content_version,
        version
    );
    store_record_in(tx, row, "queued", "", false, None, version, None, now)?;
    jobs::enqueue_in(
        tx,
        "fulltext.extract",
        Some(&key),
        &json!({"v":3,"namespace":row.namespace,"path":row.path,"content_version":row.content_version,"policy_version":version}),
        6,
    )
}
const CONVERTER: &str = "fulltext:converter";
/// Run once when the worker starts: a document service that was added since then gets everything
/// that waited for it, also what had failed for want of it.
pub fn follow_converter(config: &Config) -> Result<()> {
    follow_with(config, !crate::components::left_out("docrender"))
}
fn follow_with(config: &Config, converter: bool) -> Result<()> {
    let now = if converter { "1" } else { "0" };
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let before: Option<String> =
        tx.query_row("SELECT value FROM settings WHERE name=?", [CONVERTER], |row| row.get(0)).optional()?;
    if before.as_deref() == Some(now) {
        return Ok(());
    }
    if converter && before.is_some() {
        tx.execute("DELETE FROM core_jobs WHERE kind='fulltext.extract' AND state='failed' AND last_error='extractor-unavailable'", [])?;
        tx.execute("UPDATE fulltext_schedule_state SET pending=1", [])?;
    }
    tx.execute(
        "INSERT INTO settings(name,value) VALUES(?,?) ON CONFLICT(name) DO UPDATE SET value=excluded.value",
        params![CONVERTER, now],
    )?;
    tx.commit()?;
    Ok(())
}
fn refill_one(config: &Config) -> Result<bool> {
    let conn = db::open_readonly(&config.db)?;
    let namespace:Option<String>=conn.query_row("SELECT s.namespace FROM fulltext_schedule_state s WHERE s.pending=1 AND (SELECT count(*) FROM (SELECT 1 FROM core_jobs j WHERE j.kind='fulltext.extract' AND j.state IN ('queued','running') AND json_extract(CASE WHEN json_valid(j.payload) THEN j.payload ELSE '{}' END,'$.namespace')=s.namespace LIMIT ?))<? ORDER BY s.updated,s.namespace LIMIT 1",params![queue_batch() as i64/2,queue_batch() as i64/2],|row|row.get(0)).optional()?;
    drop(conn);
    if let Some(namespace) = namespace {
        schedule_namespace(config, &namespace)?;
        return Ok(true);
    }
    Ok(false)
}
fn payload(value: &Value) -> Result<(&str, &str, Option<i64>, i64)> {
    let object = value.as_object().context("invalid-fulltext-job")?;
    let version = object.get("v").and_then(Value::as_i64);
    let expected = match version {
        Some(1) => 3,
        Some(2) => 4,
        Some(3) => 5,
        _ => bail!("invalid-fulltext-job"),
    };
    if object.len() != expected
        || object
            .keys()
            .any(|key| !matches!(key.as_str(), "v" | "namespace" | "path" | "content_version" | "policy_version"))
    {
        bail!("invalid-fulltext-job")
    }
    let namespace = object
        .get("namespace")
        .and_then(Value::as_str)
        .filter(|v| valid_namespace(v))
        .context("invalid-fulltext-job")?;
    let path = object
        .get("path")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty() && v.len() <= 4096)
        .context("invalid-fulltext-job")?;
    let content_version = if version != Some(1) {
        Some(object.get("content_version").and_then(Value::as_i64).filter(|v| *v > 0).context("invalid-fulltext-job")?)
    } else {
        None
    };
    let policy_version = if version == Some(3) {
        object.get("policy_version").and_then(Value::as_i64).filter(|v| *v >= 0).context("invalid-fulltext-job")?
    } else {
        0
    };
    Ok((namespace, path, content_version, policy_version))
}
fn stable_error(error: &anyhow::Error) -> &'static str {
    let text = error.to_string();
    if text.contains("timeout") {
        "extract-timeout"
    } else if text.contains("unavailable") {
        "extractor-unavailable"
    } else if text.contains("encrypted") {
        "document-encrypted"
    } else if text.contains("ocr-disabled") {
        "ocr-disabled"
    } else if text.contains("unsupported") {
        "document-format-unsupported"
    } else if text.contains("budget") || text.contains("too-large") {
        "document-budget-exceeded"
    } else if text.contains("document-invalid") || text.contains("invalid-response") {
        "document-invalid"
    } else if text.contains("policy-changed") {
        "policy-changed"
    } else if text.contains("changed") {
        "source-changed"
    } else if text.contains("unsafe") || text.contains("symlink") {
        "unsafe-source"
    } else if text.starts_with("ocr-") {
        "ocr-extract-failed"
    } else {
        "extract-failed"
    }
}
fn terminal_error(code: &str) -> bool {
    matches!(
        code,
        "ocr-disabled"
            | "document-encrypted"
            | "document-format-unsupported"
            | "document-invalid"
            | "document-budget-exceeded"
    )
}
async fn extract(config: &Config, job: &jobs::Job, owner: &str) -> Result<Value> {
    let (namespace, path, version, policy_version) = payload(&job.payload)?;
    let Some(version) = version else { return Ok(json!({"state":"obsolete-version"})) };
    let Some(row) = catalog_row(config, namespace, path)?.filter(|row| row.content_version == version) else {
        return Ok(json!({"state":"obsolete-version"}));
    };
    let conn = db::open_readonly(&config.db)?;
    let policy = policy_in(&conn, namespace)?;
    drop(conn);
    if version_for(&policy, &row.path) != policy_version {
        return Ok(json!({"state":"obsolete-policy"}));
    }
    if !supported(&row.path) {
        return Ok(json!({"state":"unsupported"}));
    }
    if row.size < 0 || u64::try_from(row.size).unwrap_or(u64::MAX) > source_max() {
        store_for_job(config, &row, "too_large", "", false, Some("source-too-large"), job, owner)?;
        return Ok(json!({"state":"too_large"}));
    }
    if image_suffix(suffix(&row.path)) && !policy.options.enabled {
        bail!("ocr-disabled")
    }
    let root = catalog::namespace_root(config, namespace)?;
    let source = paths::user_path(&root, path)?;
    let retained = content_identity::open_nofollow(&source).map_err(|_| anyhow::anyhow!("fulltext-unsafe-source"))?;
    let before = retained.metadata()?;
    if !same(&row, &before) {
        bail!("fulltext-source-changed")
    }
    let ext = suffix(&row.path).to_ascii_lowercase();
    let extracted = if plain_suffix(&ext) {
        let clone = retained.try_clone()?;
        let (text, truncated) = tokio::task::spawn_blocking(move || plain_text(clone)).await??;
        let mut builder = TextBuilder::new("plain", result_max());
        builder.push(&text, "plain", None, None, None, None);
        builder.result.truncated |= truncated;
        builder.finish()?
    } else {
        documents::extract_text_from_open_file(retained.try_clone()?, &ext, u64::try_from(row.size)?, &policy.options)
            .await?
    };
    if !jobs::heartbeat(config, job, owner, job_lease())? {
        bail!("fulltext-job-lease-lost")
    }
    let after = retained.metadata()?;
    let visible =
        content_identity::open_nofollow(&source).map_err(|_| anyhow::anyhow!("fulltext-source-changed"))?.metadata()?;
    if !same(&row, &after) || !same(&row, &visible) {
        bail!("fulltext-source-changed")
    }
    store_job_result(config, &row, "ready", &extracted.text, extracted.truncated, None, Some(&extracted), job, owner)?;
    Ok(
        json!({"state":if extracted.text.is_empty(){"empty"}else{"ready"},"bytes":extracted.text.len(),"truncated":extracted.truncated,"content_version":version,"policy_version":policy_version,"method":extracted.method,"pages_indexed":extracted.pages_indexed,"warnings":extracted.warnings}),
    )
}
pub async fn process_one(config: &Config, owner: &str) -> Result<Option<String>> {
    let _ = jobs::recover(config)?;
    let replenished = refill_one(config)?;
    let Some(job) = jobs::claim(config, "fulltext.extract", owner, job_lease())? else {
        return Ok(replenished.then(|| "scheduled".into()));
    };
    let original = payload(&job.payload).ok().and_then(|(ns, path, version, _)| {
        catalog_row(config, ns, path).ok().flatten().filter(|row| Some(row.content_version) == version)
    });
    match extract(config, &job, owner).await {
        Ok(value) => Ok(Some(
            if jobs::succeed_with_result(config, &job, owner, Some(&value))? { "succeeded" } else { "lost" }.into(),
        )),
        Err(error) => {
            let code = stable_error(&error);
            if let Some(row) = original.as_ref() {
                let _ = store_for_job(config, row, "failed", "", false, Some(code), &job, owner);
            }
            let terminal = json!({"state":"failed","error":code});
            if terminal_error(code) {
                return Ok(Some(
                    if jobs::succeed_with_result(config, &job, owner, Some(&terminal))? { "succeeded" } else { "lost" }
                        .into(),
                ));
            }
            Ok(Some(jobs::fail_with_result(config, &job, owner, code, Some(&terminal))?))
        }
    }
}

fn match_query(query: &str) -> Option<String> {
    let normalized = catalog::fold_text(query);
    let tokens = normalized
        .split(|c: char| !c.is_alphanumeric())
        .filter(|v| !v.is_empty())
        .map(|v| format!("\"{}\"*", v.replace('"', "\"\"")))
        .collect::<Vec<_>>();
    (!tokens.is_empty() && tokens.len() <= 32).then(|| tokens.join(" AND "))
}
fn safe_snippet(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(320).collect()
}
fn locations_in(conn: &rusqlite::Connection, document: i64, expression: &str) -> Result<Vec<Value>> {
    // Contentless paragraph FTS provides positions without re-reading every
    // megabyte of each winning document. If the query spans paragraphs, show
    // the first relevant source locations, never a fabricated document page.
    let sql = "SELECT s.page,s.section,s.paragraph,s.page_kind,s.method FROM fulltext_segment_fts JOIN fulltext_segments s ON s.id=fulltext_segment_fts.rowid WHERE fulltext_segment_fts MATCH ? AND s.document_id=? ORDER BY bm25(fulltext_segment_fts),s.ordinal LIMIT 3";
    for expression in [expression.to_owned(), expression.replace(" AND ", " OR ")] {
        let found=conn.prepare_cached(sql)?.query_map(params![expression,document],|row|Ok(json!({"page":row.get::<_,Option<i64>>(0)?,"section":row.get::<_,Option<i64>>(1)?,"paragraph":row.get::<_,Option<i64>>(2)?,"page_kind":row.get::<_,Option<String>>(3)?,"method":row.get::<_,String>(4)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
        if !found.is_empty() {
            return Ok(found);
        }
    }
    Ok(Vec::new())
}
fn current_document_sql() -> String {
    format!(
        "d.file_id=f.file_id AND d.content_version=f.content_version AND d.policy_version=({}) AND d.size=f.size AND d.modified_ns=f.modified_ns AND d.ctime_ns=f.ctime_ns AND d.device=f.device AND d.inode=f.inode",
        expected_policy_sql()
    )
}
pub(crate) fn search_in(
    conn: &rusqlite::Connection,
    namespace: &str,
    query: &str,
    filter: Option<&catalog::SearchFilter<'_>>,
    limit: usize,
    offset: usize,
) -> Result<Vec<Hit>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    if query.len() > 4096 {
        bail!("invalid-search-query")
    }
    let Some(expression) = match_query(query) else { return Ok(Vec::new()) };
    let mut sql = format!(
        "SELECT d.path,snippet(fulltext_fts,2,'','',' … ',28),bm25(fulltext_fts,2.0,1.0,5.0),f.file_id,f.content_version,d.id,d.language,d.extraction_method FROM fulltext_fts JOIN fulltext_documents d ON d.id=fulltext_fts.rowid JOIN file_catalog f ON f.namespace=d.namespace AND f.path=d.path WHERE fulltext_fts MATCH ? AND d.namespace=? AND d.status='ready' AND f.deleted=0 AND f.directory=0 AND f.content_pending=0 AND {}",
        current_document_sql()
    );
    let mut values = vec![expression.clone().into(), namespace.to_owned().into()];
    catalog::append_search_filter(&mut sql, &mut values, filter)?;
    sql.push_str(" ORDER BY bm25(fulltext_fts,2.0,1.0,5.0),d.name,d.path LIMIT ? OFFSET ?");
    values.extend([i64::try_from(limit)?.into(), i64::try_from(offset)?.into()]);
    let rows = conn
        .prepare_cached(&sql)?
        .query_map(rusqlite::params_from_iter(values), |r| {
            Ok((
                Hit {
                    path: r.get(0)?,
                    snippet: safe_snippet(&r.get::<_, String>(1)?),
                    score: r.get(2)?,
                    file_id: r.get(3)?,
                    content_version: r.get(4)?,
                    locations: Vec::new(),
                    language: r.get(6)?,
                    method: r.get(7)?,
                },
                r.get::<_, i64>(5)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter()
        .map(|(mut hit, id)| {
            hit.locations = locations_in(conn, id, &expression)?;
            Ok(hit)
        })
        .collect()
}
#[cfg(test)]
pub fn search(config: &Config, namespace: &str, query: &str, limit: usize) -> Result<Vec<Hit>> {
    let conn = db::open_readonly(&config.db)?;
    search_in(&conn, namespace, query, None, limit, 0)
}
pub(crate) fn status_filtered(
    config: &Config,
    namespace: &str,
    filter: Option<&catalog::SearchFilter<'_>>,
) -> Result<Value> {
    let mut sql = format!(
        "SELECT d.status,count(*) FROM fulltext_documents d JOIN file_catalog f ON f.namespace=d.namespace AND f.path=d.path WHERE d.namespace=? AND f.deleted=0 AND f.directory=0 AND f.content_pending=0 AND {}",
        current_document_sql()
    );
    let mut values = vec![namespace.to_owned().into()];
    catalog::append_search_filter(&mut sql, &mut values, filter)?;
    sql.push_str(" GROUP BY d.status ORDER BY d.status");
    let conn = db::open_readonly(&config.db)?;
    let mut counts = serde_json::Map::new();
    let mut statement = conn.prepare(&sql)?;
    for result in statement
        .query_map(rusqlite::params_from_iter(values), |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?
    {
        let (status, count) = result?;
        counts.insert(status, json!(count));
    }
    Ok(Value::Object(counts))
}
#[cfg(test)]
pub fn status(config: &Config, namespace: &str) -> Result<Value> {
    status_filtered(config, namespace, None)
}
pub fn status_report(config: &Config, filter: &catalog::SearchFilter<'_>) -> Result<Value> {
    catalog::search_authorized(config, filter)?;
    let namespace = catalog::namespace(filter.user, filter.scope);
    let state = format!(
        "CASE WHEN NOT ({}) THEN 'unsupported' WHEN f.content_pending=1 OR d.id IS NULL OR NOT ({}) THEN 'pending' WHEN d.error_code='ocr-disabled' THEN 'ocr_disabled' WHEN d.error_code='document-encrypted' THEN 'encrypted' WHEN d.error_code='document-format-unsupported' THEN 'unsupported' WHEN d.status='ready' AND length(d.body)=0 THEN 'empty' ELSE d.status END",
        supported_sql("f.path"),
        current_document_sql()
    );
    let mut sql = format!(
        "SELECT {state} AS state,count(*) FROM file_catalog f LEFT JOIN fulltext_documents d ON d.namespace=f.namespace AND d.path=f.path WHERE f.namespace=? AND f.deleted=0 AND f.directory=0"
    );
    let mut values = vec![namespace.clone().into()];
    catalog::append_search_filter(&mut sql, &mut values, Some(filter))?;
    sql.push_str(" GROUP BY state ORDER BY state");
    let conn = db::open_readonly(&config.db)?;
    let mut states = serde_json::Map::new();
    for result in conn
        .prepare(&sql)?
        .query_map(rusqlite::params_from_iter(values), |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?
    {
        let (state, count) = result?;
        states.insert(state, json!(count));
    }
    let mut sql = format!(
        "SELECT f.path,d.error_code,d.extraction_method,d.language,d.truncated,d.extraction_metadata FROM fulltext_documents d JOIN file_catalog f ON f.namespace=d.namespace AND f.path=d.path WHERE f.namespace=? AND f.deleted=0 AND f.directory=0 AND f.content_pending=0 AND {} AND (d.error_code IS NOT NULL OR d.truncated=1 OR json_array_length(json_extract(d.extraction_metadata,'$.warnings'))>0)",
        current_document_sql()
    );
    let mut values = vec![namespace.clone().into()];
    catalog::append_search_filter(&mut sql, &mut values, Some(filter))?;
    sql.push_str(" ORDER BY d.updated DESC,d.path LIMIT 50");
    let exclusions=conn.prepare(&sql)?.query_map(rusqlite::params_from_iter(values),|row|Ok(json!({"path":row.get::<_,String>(0)?,"reason":row.get::<_,Option<String>>(1)?,"method":row.get::<_,String>(2)?,"language":row.get::<_,String>(3)?,"truncated":row.get::<_,bool>(4)?,"metadata":serde_json::from_str::<Value>(&row.get::<_,String>(5)?).unwrap_or(Value::Null)})))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let response = json!({"counts":status_filtered(config,&namespace,Some(filter))?,"states":states,"exclusions":exclusions,"policy":policy(config,filter.user,filter.scope)?,"capabilities":capabilities()});
    catalog::search_authorized(config, filter)?;
    Ok(response)
}

#[cfg(test)]
fn register_test_owner(config: &Config, id: &str) {
    db::open(&config.db).unwrap().execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES(?,?,'user','fixture',10485760,'active',0,0,1)",params![id,id]).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, Config, String) {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::test(dir.path());
        db::initialize(&config).unwrap();
        register_test_owner(&config, "u1");
        let namespace = "home:u1".to_owned();
        let root = config.root.join("homes/u1");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("보고서.txt"), "분기별 복구 훈련 needle phrase").unwrap();
        catalog::reconcile_namespace(&config, &namespace, &root).unwrap();
        (dir, config, namespace)
    }
    #[test]
    fn fts_search_is_ranked_scoped_and_query_syntax_is_not_exposed() {
        let (_dir, config, namespace) = fixture();
        let row = catalog_row(&config, &namespace, "보고서.txt").unwrap().unwrap();
        store(&config, &row, "ready", "분기별 복구 훈련 needle phrase", false, None).unwrap();
        let found = search(&config, &namespace, "needle", 10).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, "보고서.txt");
        assert!(found[0].snippet.contains("needle"));
        assert!(search(&config, "home:other", "needle", 10).unwrap().is_empty());
        assert!(search(&config, &namespace, "\" OR * -", 10).unwrap().is_empty());
    }
    #[test]
    fn identity_change_rejects_stale_text_and_ready_only_is_searchable() {
        let (_dir, config, namespace) = fixture();
        let row = catalog_row(&config, &namespace, "보고서.txt").unwrap().unwrap();
        store(&config, &row, "queued", "secret needle", false, None).unwrap();
        assert!(search(&config, &namespace, "needle", 10).unwrap().is_empty());
        let conn = db::open(&config.db).unwrap();
        conn.execute(
            "UPDATE file_catalog SET size=size+1 WHERE namespace=? AND path=?",
            params![namespace, "보고서.txt"],
        )
        .unwrap();
        drop(conn);
        assert!(
            store(&config, &row, "ready", "secret needle", false, None)
                .unwrap_err()
                .to_string()
                .contains("source-changed")
        );
    }
    #[tokio::test]
    async fn plain_text_job_indexes_from_retained_nofollow_handle() {
        let (_dir, config, namespace) = fixture();
        assert_eq!(process_one(&config, "fulltext-test").await.unwrap().as_deref(), Some("succeeded"));
        let found = search(&config, &namespace, "복구", 10).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, "보고서.txt");
        let counts = status(&config, &namespace).unwrap();
        assert_eq!(counts["ready"], 1);
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn symlink_swap_never_publishes_external_text() {
        use std::os::unix::fs::symlink;
        let (dir, config, namespace) = fixture();
        let source = config.root.join("homes/u1/보고서.txt");
        let outside = dir.path().join("outside.txt");
        fs::write(&outside, "external disclosure needle").unwrap();
        fs::remove_file(&source).unwrap();
        symlink(&outside, &source).unwrap();
        let state = process_one(&config, "fulltext-test").await.unwrap().unwrap();
        assert_eq!(state, "queued");
        assert!(search(&config, &namespace, "disclosure", 10).unwrap().is_empty());
        let counts = status(&config, &namespace).unwrap();
        assert_eq!(counts["failed"], 1);
    }
}

#[cfg(test)]
mod qa6_tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, Config, String) {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::test(dir.path());
        db::initialize(&config).unwrap();
        register_test_owner(&config, "qa6-user");
        let namespace = "home:qa6-user".to_owned();
        let root = config.root.join("homes/qa6-user");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("z-report.txt"), "current searchable content").unwrap();
        catalog::reconcile_namespace(&config, &namespace, &root).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("DELETE FROM core_jobs WHERE kind='fulltext.extract'", []).unwrap();
        conn.execute("DELETE FROM fulltext_documents", []).unwrap();
        (dir, config, namespace)
    }
    #[test]
    fn stale_revision_text_is_not_returned_from_search() {
        let (_dir, config, ns) = fixture();
        let row = catalog_row(&config, &ns, "z-report.txt").unwrap().unwrap();
        store(&config, &row, "ready", "old confidential needle", false, None).unwrap();
        assert_eq!(search(&config, &ns, "needle", 10).unwrap().len(), 1);
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE file_catalog SET modified_ns=modified_ns+1 WHERE namespace=?", params![ns]).unwrap();
        assert!(
            search(&config, &ns, "needle", 10).unwrap().is_empty(),
            "an old extracted body must not describe a newer catalog revision"
        );
    }
    #[test]
    fn unsupported_prefix_cannot_starve_supported_files() {
        let (_dir, config, ns) = fixture();
        let mut conn = db::open(&config.db).unwrap();
        let tx = conn.transaction().unwrap();
        for n in 0..queue_batch() + 8 {
            let name = format!("a-{n:05}.bin");
            tx.execute("INSERT INTO file_catalog(namespace,path,parent,name,name_fold,directory,size,modified_ns,ctime_ns,device,inode,mime,search_text,deleted,updated) VALUES(?,? ,'.',?,?,0,1,0,0,0,0,'application/octet-stream','',0,0)",params![ns,name,name,name]).unwrap();
        }
        tx.commit().unwrap();
        drop(conn);
        for _ in 0..3 {
            schedule_namespace(&config, &ns).unwrap();
        }
        let conn = db::open_readonly(&config.db).unwrap();
        let count: i64 = conn
            .query_row(
                "SELECT count(*) FROM fulltext_documents WHERE namespace=? AND path='z-report.txt' AND status='queued'",
                params![ns],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1, "unsupported files before LIMIT must not permanently hide a supported document");
    }
    #[test]
    fn queued_job_and_document_are_published_together() {
        let (_dir, config, ns) = fixture();
        let conn = db::open(&config.db).unwrap();
        conn.execute_batch("CREATE TRIGGER qa6_job_publication_guard BEFORE INSERT ON core_jobs WHEN new.kind='fulltext.extract' BEGIN SELECT CASE WHEN NOT EXISTS(SELECT 1 FROM fulltext_documents d WHERE d.namespace=json_extract(new.payload,'$.namespace') AND d.path=json_extract(new.payload,'$.path') AND d.status='queued') THEN RAISE(ABORT,'document-not-queued-with-job') END; END;").unwrap();
        drop(conn);
        assert_eq!(schedule_namespace(&config, &ns).unwrap(), 1);
    }
    #[test]
    fn a_photo_is_found_by_the_words_of_its_name_while_its_text_is_not_read() {
        let (_dir, config, ns) = fixture();
        let root = config.root.join("homes").join(ns.strip_prefix("home:").unwrap());
        fs::write(root.join("2024 summer beach.jpg"), b"picture").unwrap();
        catalog::reconcile_namespace(&config, &ns, &root).unwrap();
        schedule_namespace(&config, &ns).unwrap();
        let find = || catalog::search_paths(&config, &ns, &root, "beach 2024", 10).unwrap();
        assert_eq!(find(), ["2024 summer beach.jpg"]);
        // Older versions took these words away; the next scan puts them back.
        let conn = db::open(&config.db).unwrap();
        assert!(conn.execute("DELETE FROM catalog_terms WHERE path LIKE '%.jpg'", []).unwrap() > 0);
        catalog::reconcile_namespace(&config, &ns, &root).unwrap();
        let words: i64 =
            conn.query_row("SELECT count(*) FROM catalog_terms WHERE path LIKE '%.jpg'", [], |r| r.get(0)).unwrap();
        assert!(words > 0);
        assert_eq!(find(), ["2024 summer beach.jpg"]);
        assert_eq!(schedule_namespace(&config, &ns).unwrap(), 0, "nothing is read again");
    }
    #[test]
    fn ready_current_document_is_not_reset_by_scheduler() {
        let (_dir, config, ns) = fixture();
        let row = catalog_row(&config, &ns, "z-report.txt").unwrap().unwrap();
        store(&config, &row, "ready", "valid needle", false, None).unwrap();
        assert_eq!(schedule_namespace(&config, &ns).unwrap(), 0);
        assert_eq!(search(&config, &ns, "needle", 10).unwrap().len(), 1);
    }

    #[test]
    fn lost_worker_cannot_overwrite_a_new_ready_result() {
        let (_dir, config, ns) = fixture();
        schedule_namespace(&config, &ns).unwrap();
        let job = jobs::claim(&config, "fulltext.extract", "old", 300).unwrap().unwrap();
        let row = catalog_row(&config, &ns, "z-report.txt").unwrap().unwrap();
        store_for_job(&config, &row, "ready", "valid needle", false, None, &job, "old").unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE core_jobs SET lease_expires=0 WHERE id=?", params![job.id]).unwrap();
        assert!(store_for_job(&config, &row, "failed", "", false, Some("old-error"), &job, "old").is_err());
        assert_eq!(search(&config, &ns, "needle", 10).unwrap().len(), 1);
    }
    #[test]
    fn publication_failure_rolls_back_document_and_job() {
        let (_dir, config, ns) = fixture();
        let conn = db::open(&config.db).unwrap();
        conn.execute_batch("CREATE TRIGGER qa6_fail_job BEFORE INSERT ON core_jobs WHEN new.kind='fulltext.extract' BEGIN SELECT RAISE(ABORT,'synthetic-queue-error'); END;").unwrap();
        drop(conn);
        assert!(schedule_namespace(&config, &ns).is_err());
        let conn = db::open_readonly(&config.db).unwrap();
        assert_eq!(conn.query_row("SELECT count(*) FROM fulltext_documents", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert_eq!(
            conn.query_row("SELECT count(*) FROM core_jobs WHERE kind='fulltext.extract'", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    #[test]
    fn orphan_queued_state_is_repaired_but_live_job_is_not_duplicated() {
        let (_dir, config, ns) = fixture();
        let row = catalog_row(&config, &ns, "z-report.txt").unwrap().unwrap();
        store(&config, &row, "queued", "", false, None).unwrap();
        assert_eq!(schedule_namespace(&config, &ns).unwrap(), 1);
        assert_eq!(schedule_namespace(&config, &ns).unwrap(), 0);
    }
    #[test]
    fn documents_wait_for_the_service_that_reads_them() {
        let (_dir, config, ns) = fixture();
        let root = config.root.join("homes/qa6-user");
        fs::write(root.join("letter.pdf"), "%PDF").unwrap();
        fs::write(root.join("old.docx"), "PK").unwrap();
        catalog::reconcile_namespace(&config, &ns, &root).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute_batch("DELETE FROM core_jobs WHERE kind='fulltext.extract'; DELETE FROM fulltext_documents;")
            .unwrap();
        follow_with(&config, false).unwrap();
        assert_eq!(schedule_with(&config, &ns, false).unwrap(), 1, "only the plain text");
        assert_eq!(schedule_with(&config, &ns, false).unwrap(), 0);
        // One that had failed before the service was left out.
        let row = catalog_row(&config, &ns, "old.docx").unwrap().unwrap();
        store(&config, &row, "failed", "", false, Some("extractor-unavailable")).unwrap();
        conn.execute("INSERT INTO core_jobs(id,kind,payload,state,attempts,max_attempts,last_error,created,updated) VALUES('x','fulltext.extract',json_object('v',3,'namespace',?1,'path','old.docx','content_version',?2,'policy_version',1),'failed',6,6,'extractor-unavailable',1,1)", params![ns, row.content_version]).unwrap();
        conn.execute("UPDATE fulltext_schedule_state SET pending=0", []).unwrap();
        follow_with(&config, true).unwrap();
        assert!(refill_one(&config).unwrap(), "the worker looks again by itself");
        let queued = |path: &str| -> String {
            conn.query_row("SELECT status FROM fulltext_documents WHERE path=?", [path], |row| row.get(0)).unwrap()
        };
        assert_eq!([queued("letter.pdf"), queued("old.docx")], ["queued", "queued"]);
    }
    #[test]
    fn exhausted_extraction_is_not_silently_restarted_without_a_source_change() {
        let (_dir, config, ns) = fixture();
        schedule_namespace(&config, &ns).unwrap();
        let row = catalog_row(&config, &ns, "z-report.txt").unwrap().unwrap();
        store(&config, &row, "failed", "", false, Some("extractor-unavailable")).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE core_jobs SET state='failed',attempts=max_attempts WHERE kind='fulltext.extract'", [])
            .unwrap();
        drop(conn);
        assert_eq!(schedule_namespace(&config, &ns).unwrap(), 0);
    }
}

#[cfg(test)]
mod version_tests {
    use super::*;
    #[test]
    fn namespace_cutover_rejects_text_from_the_previous_root_in_the_same_transaction() {
        let (_temporary, config, _user) = crate::namespace_move::test_api_fixture();
        let namespace = "home:move-admin";
        let source = config.root.join("homes/move-admin");
        fs::write(source.join("before-cutover.txt"), b"old private needle").unwrap();
        catalog::reconcile_namespace(&config, namespace, &source).unwrap();
        let old = catalog_row(&config, namespace, "before-cutover.txt").unwrap().unwrap();
        store(&config, &old, "ready", "old private needle", false, None).unwrap();
        let conn = db::open_readonly(&config.db).unwrap();
        let encoded: String = conn
            .query_row(
                "SELECT target_identity_json FROM namespace_move_targets WHERE namespace=?",
                params![namespace],
                |row| row.get(0),
            )
            .unwrap();
        drop(conn);
        let target: crate::storage_backend::native::TargetIdentity = serde_json::from_str(&encoded).unwrap();
        fs::write(target.path.join("before-cutover.txt"), b"new destination contents").unwrap();
        crate::namespace_move::test_publish_root(&config, namespace, &target).unwrap();
        assert_eq!(
            store(&config, &old, "ready", "late old private needle", false, None).unwrap_err().to_string(),
            "fulltext-source-changed"
        );
        assert!(search(&config, namespace, "needle", 10).unwrap().is_empty());
        assert_eq!(crate::namespace_move::namespace_root(&config, namespace, false).unwrap(), target.path);
    }
    fn fixture() -> (tempfile::TempDir, Config, std::path::PathBuf) {
        let temporary = tempfile::tempdir().unwrap();
        let config = Config::test(temporary.path());
        db::initialize(&config).unwrap();
        register_test_owner(&config, "u1");
        let root = config.root.join("homes/u1");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("note.txt"), b"old needle").unwrap();
        catalog::reconcile_namespace(&config, "home:u1", &root).unwrap();
        (temporary, config, root)
    }
    #[test]
    fn superseded_job_cannot_record_failure_or_delete_the_newer_body() {
        let (_temporary, config, root) = fixture();
        let old = jobs::claim(&config, "fulltext.extract", "old", 300).unwrap().unwrap();
        let old_row = catalog_row(&config, "home:u1", "note.txt").unwrap().unwrap();
        fs::write(root.join("note.txt"), b"new needle longer").unwrap();
        catalog::mark_dirty(&config, "home:u1", "note.txt", "file.updated", None).unwrap();
        assert!(store_for_job(&config, &old_row, "ready", "old body", false, None, &old, "old").is_err());
        catalog::process_jobs(&config, "catalog", 4).unwrap();
        let new = jobs::claim(&config, "fulltext.extract", "new", 300).unwrap().unwrap();
        let new_row = catalog_row(&config, "home:u1", "note.txt").unwrap().unwrap();
        assert!(new_row.content_version > old_row.content_version);
        store_for_job(&config, &new_row, "ready", "current needle", false, None, &new, "new").unwrap();
        assert!(store_for_job(&config, &old_row, "failed", "", false, Some("late-failure"), &old, "old").is_err());
        assert!(search(&config, "home:u1", "current", 10).unwrap()[0].snippet.contains("current"));
    }
    #[tokio::test]
    async fn legacy_versionless_job_is_retired_without_publishing_its_body() {
        let (_temporary, config, _root) = fixture();
        let conn = db::open(&config.db).unwrap();
        conn.execute("DELETE FROM core_jobs WHERE kind='fulltext.extract'", []).unwrap();
        conn.execute("DELETE FROM fulltext_documents", []).unwrap();
        drop(conn);
        let id = jobs::enqueue(
            &config,
            "fulltext.extract",
            None,
            &json!({"v":1,"namespace":"home:u1","path":"note.txt"}),
            2,
        )
        .unwrap();
        assert_eq!(process_one(&config, "legacy").await.unwrap().as_deref(), Some("succeeded"));
        let conn = db::open_readonly(&config.db).unwrap();
        assert_eq!(
            conn.query_row("SELECT count(*) FROM fulltext_documents", [], |row| row.get::<_, i64>(0)).unwrap(),
            0
        );
        let result: String =
            conn.query_row("SELECT result FROM core_jobs WHERE id=?", params![id], |row| row.get(0)).unwrap();
        assert!(result.contains("obsolete-version"));
        assert_eq!(schedule_namespace(&config, "home:u1").unwrap(), 1);
    }
    #[test]
    fn normalized_korean_body_and_zero_limit_have_defined_semantics() {
        let (_temporary, config, _root) = fixture();
        let row = catalog_row(&config, "home:u1", "note.txt").unwrap().unwrap();
        store(&config, &row, "ready", "한글 복구 needle", false, None).unwrap();
        assert_eq!(search(&config, "home:u1", "한글", 10).unwrap().len(), 1);
        assert_eq!(search(&config, "home:u1", "한글", 10).unwrap().len(), 1);
        assert!(search(&config, "home:u1", "needle", 0).unwrap().is_empty());
        store(&config, &row, "ready", "", false, None).unwrap();
        assert!(search(&config, "home:u1", "needle", 10).unwrap().is_empty());
        assert!(
            catalog::search_paths(&config, "home:u1", &config.root.join("homes/u1"), "needle", 10).unwrap().is_empty()
        );
    }
}

#[cfg(test)]
mod extraction_policy_tests {
    use super::*;
    fn fixture(name: &str) -> (tempfile::TempDir, Config, auth::SessionUser) {
        let temporary = tempfile::tempdir().unwrap();
        let config = Config::test(temporary.path());
        db::initialize(&config).unwrap();
        db::open(&config.db).unwrap().execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES('u1','extract-owner','user','x',10485760,'active',0,0,1)",[]).unwrap();
        let user = crate::public_files::principal(&config, "u1", Some(0)).unwrap();
        let root = config.root.join("homes/u1");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join(name), b"controlled source fixture").unwrap();
        catalog::reconcile_namespace(&config, "home:u1", &root).unwrap();
        (temporary, config, user)
    }
    fn ocr_result() -> TextExtraction {
        let mut builder = TextBuilder::new("ocr", result_max());
        builder.result.language = "kor+eng".into();
        builder.result.pages_total = Some(3);
        builder.result.pages_indexed = 3;
        builder.push("2026년 국어 복구 needle 보고서", "ocr", Some(2), Some("image"), None, None);
        builder.finish().unwrap()
    }
    #[test]
    fn image_ocr_is_disabled_until_current_scope_owner_explicitly_opts_in() {
        let (_temporary, config, user) = fixture("scan.png");
        let conn = db::open(&config.db).unwrap();
        assert_eq!(
            conn.query_row("SELECT count(*) FROM core_jobs WHERE kind='fulltext.extract'", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        let filter = catalog::SearchFilter { user: &user, scope: "home", tag: "", favorite: false };
        let report = status_report(&config, &filter).unwrap();
        assert_eq!(report["states"]["ocr_disabled"], 1);
        assert_eq!(report["policy"]["ocr_enabled"], false);
        assert_eq!(schedule_namespace(&config, "home:u1").unwrap(), 0);
        let updated =
            update_policy(&config, &user, "home", OcrOptions { enabled: true, languages: "kor+eng".into() }, 1)
                .unwrap();
        assert_eq!(updated["version"], 2);
        assert!(refill_one(&config).unwrap());
        let job = jobs::claim(&config, "fulltext.extract", "ocr", job_lease()).unwrap().unwrap();
        assert_eq!(job.payload["policy_version"], 2);
        assert_eq!(job.payload["v"], 3);
    }
    #[test]
    fn page_locations_match_the_body_and_opt_out_erases_terms_locations_and_late_publication() {
        let (_temporary, config, user) = fixture("scan.png");
        update_policy(&config, &user, "home", OcrOptions { enabled: true, languages: "kor+eng".into() }, 1).unwrap();
        schedule_namespace(&config, "home:u1").unwrap();
        let job = jobs::claim(&config, "fulltext.extract", "ocr", job_lease()).unwrap().unwrap();
        let row = catalog_row(&config, "home:u1", "scan.png").unwrap().unwrap();
        let result = ocr_result();
        store_job_result(&config, &row, "ready", &result.text, false, None, Some(&result), &job, "ocr").unwrap();
        let hits = search(&config, "home:u1", "국어", 20).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].locations[0]["page"], 2);
        assert_eq!(hits[0].locations[0]["page_kind"], "image");
        assert_eq!(hits[0].language, "kor+eng");
        assert_eq!(hits[0].method, "ocr");
        update_policy(&config, &user, "home", OcrOptions::default(), 2).unwrap();
        assert!(search(&config, "home:u1", "국어", 20).unwrap().is_empty());
        assert!(
            store_job_result(&config, &row, "ready", &result.text, false, None, Some(&result), &job, "ocr")
                .unwrap_err()
                .to_string()
                .contains("policy-changed")
        );
        schedule_namespace(&config, "home:u1").unwrap();
        assert!(store_for_job(&config, &row, "failed", "", false, Some("late-old-failure"), &job, "ocr").is_err());
        let conn = db::open_readonly(&config.db).unwrap();
        assert_eq!(
            conn.query_row("SELECT count(*) FROM fulltext_segments", [], |row| row.get::<_, i64>(0)).unwrap(),
            0
        );
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM fulltext_segment_fts WHERE fulltext_segment_fts MATCH 'needle'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        assert_eq!(
            conn.query_row("SELECT error_code FROM fulltext_documents WHERE path='scan.png'", [], |row| row
                .get::<_, String>(0))
                .unwrap(),
            "ocr-disabled"
        );
    }
    #[test]
    fn hwp_location_metadata_cannot_outlive_failure_empty_body_or_file_identity_change() {
        let (_temporary, config, _user) = fixture("업무.hwp");
        let job = jobs::claim(&config, "fulltext.extract", "hwp", job_lease()).unwrap().unwrap();
        let row = catalog_row(&config, "home:u1", "업무.hwp").unwrap().unwrap();
        let mut builder = TextBuilder::new("hwp5", result_max());
        builder.push("분기별 needle 복구", "hwp5", None, None, Some(3), Some(7));
        let result = builder.finish().unwrap();
        store_job_result(&config, &row, "ready", &result.text, false, None, Some(&result), &job, "hwp").unwrap();
        let hits = search(&config, "home:u1", "needle", 20).unwrap();
        assert_eq!(hits[0].locations[0]["section"], 3);
        assert_eq!(hits[0].locations[0]["paragraph"], 7);
        assert!(hits[0].locations[0]["page"].is_null());
        let mut invalid = result.clone();
        invalid.segments[0].start_byte = 1;
        assert!(
            store_job_result(&config, &row, "ready", &invalid.text, false, None, Some(&invalid), &job, "hwp").is_err()
        );
        assert_eq!(search(&config, "home:u1", "needle", 20).unwrap().len(), 1);
        store_for_job(&config, &row, "failed", "", false, Some("extract-failed"), &job, "hwp").unwrap();
        assert!(search(&config, "home:u1", "needle", 20).unwrap().is_empty());
        let conn = db::open(&config.db).unwrap();
        assert_eq!(
            conn.query_row("SELECT count(*) FROM fulltext_segments", [], |row| row.get::<_, i64>(0)).unwrap(),
            0
        );
        store_job_result(&config, &row, "ready", &result.text, false, None, Some(&result), &job, "hwp").unwrap();
        conn.execute("UPDATE file_catalog SET file_id='replacement' WHERE namespace='home:u1' AND path='업무.hwp'", [])
            .unwrap();
        assert!(search(&config, "home:u1", "needle", 20).unwrap().is_empty());
        assert!(store_for_job(&config, &row, "ready", "old needle", false, None, &job, "hwp").is_err());
    }
    #[test]
    fn changing_ocr_scope_policy_requires_live_manage_grants_and_a_matching_policy_version() {
        let (_temporary, config, user) = fixture("scan.png");
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,must_change_password,session_epoch,created) VALUES('u2','team-owner','user','x',1,'active',0,0,1)",[]).unwrap();
        conn.execute(
            "INSERT INTO team_folders(id,name,storage,created,created_by) VALUES('t1','ocr-team','t1',1,'u2')",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO folder_grants(folder_id,subject_kind,subject_id,access,granted) VALUES('t1','user','u1','read',1)",[]).unwrap();
        let options = OcrOptions { enabled: true, languages: "kor".into() };
        assert_eq!(policy(&config, &user, "team:t1").unwrap()["can_manage"], false);
        assert!(update_policy(&config, &user, "team:t1", options.clone(), 1).is_err());
        conn.execute("UPDATE folder_grants SET access='write'", []).unwrap();
        assert!(update_policy(&config, &user, "team:t1", options.clone(), 1).is_err());
        conn.execute("UPDATE folder_grants SET access='manage'", []).unwrap();
        assert_eq!(update_policy(&config, &user, "team:t1", options.clone(), 1).unwrap()["ocr_enabled"], true);
        assert!(
            update_policy(&config, &user, "team:t1", OcrOptions::default(), 1)
                .unwrap_err()
                .to_string()
                .contains("policy-changed")
        );
        assert!(update_policy(&config, &user, "vault", options.clone(), 1).is_err());
        assert!(update_policy(&config, &user, "home:u1", options.clone(), 1).is_err());
        conn.execute("DELETE FROM folder_grants", []).unwrap();
        assert!(policy(&config, &user, "team:t1").is_err());
        conn.execute("UPDATE users SET session_epoch=1 WHERE id='u1'", []).unwrap();
        assert!(update_policy(&config, &user, "home", options, 1).is_err());
    }
    #[tokio::test]
    async fn a_full_batch_of_disabled_images_refills_durably_without_opening_source_files() {
        let (_temporary, config, _user) = fixture("scan.png");
        let mut conn = db::open(&config.db).unwrap();
        let tx = conn.transaction().unwrap();
        for index in 0..lookup_batch() + 3 {
            let name = format!("image-{index:05}.png");
            tx.execute("INSERT INTO file_catalog(namespace,path,parent,name,name_fold,directory,size,modified_ns,ctime_ns,device,inode,mime,search_text,deleted,updated) VALUES('home:u1',?,'.',?,?,0,1,0,0,0,0,'image/png','',0,0)",params![name,name,name]).unwrap();
        }
        tx.commit().unwrap();
        drop(conn);
        assert_eq!(schedule_namespace(&config, "home:u1").unwrap(), 0);
        assert_eq!(process_one(&config, "disabled-images").await.unwrap().as_deref(), Some("scheduled"));
        assert!(process_one(&config, "disabled-images").await.unwrap().is_none());
        let conn = db::open_readonly(&config.db).unwrap();
        assert_eq!(
            conn.query_row("SELECT count(*) FROM fulltext_documents WHERE error_code='ocr-disabled'", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            lookup_batch() as i64 + 4
        );
    }
    #[test]
    fn an_encrypted_document_is_not_retried_without_content_or_policy_change() {
        let (_temporary, config, _user) = fixture("protected.pdf");
        let job = jobs::claim(&config, "fulltext.extract", "pdf", job_lease()).unwrap().unwrap();
        let row = catalog_row(&config, "home:u1", "protected.pdf").unwrap().unwrap();
        store_for_job(&config, &row, "failed", "", false, Some("document-encrypted"), &job, "pdf").unwrap();
        jobs::succeed(&config, &job, "pdf").unwrap();
        assert_eq!(schedule_namespace(&config, "home:u1").unwrap(), 0);
        assert!(matches!(
            payload(&json!({"v":3,"namespace":"vault:u1","path":"x.pdf","content_version":1,"policy_version":1})),
            Err(_)
        ));
    }
    #[test]
    fn file_types_are_recognised_like_the_former_patterns() {
        let (_dir, config, _) = fixture("types");
        let conn = db::open_readonly(&config.db).unwrap();
        let types = PLAIN_SUFFIXES.iter().chain(OFFICE_SUFFIXES).chain(NATIVE_SUFFIXES).chain(IMAGE_SUFFIXES);
        let patterns = types.map(|ext| format!("LOWER(?1) GLOB '*.{ext}'")).collect::<Vec<_>>().join(" OR ");
        let sql = format!("SELECT ({}),({patterns})", supported_sql("?1"));
        for path in [
            "a.txt",
            "A.TXT",
            "폴더/보고서.PDF",
            "archive.tar.gz",
            "x.txt/readme",
            "x/.md",
            "none",
            "trailing.",
            "",
            "a.b.HWPX",
            "사진.JPeG",
            "weird.txt ",
            "new\nline.csv",
        ] {
            let (now, before): (bool, bool) =
                conn.query_row(&sql, params![path], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
            assert_eq!(now, before, "{path:?}");
        }
    }
}
