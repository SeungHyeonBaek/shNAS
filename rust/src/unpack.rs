//! Unpacks an archive into a folder next to it. ZIP files are read here. Everything else is read by bsdtar in
//! the sandbox of the converters, which sees nothing but the open archive and answers with a tar stream, so
//! that names, sizes and the space of the person are judged in one place for all kinds.
use crate::{
    auth::{self, SessionUser},
    config::Config,
    documents, files, mutations, names, paths, render_process, security,
    server::AppState,
};
use anyhow::{Context, Result, bail};
use axum::{
    Json,
    extract::{Path as AxumPath, State},
    http::{HeaderMap, Method, StatusCode},
    response::Response,
};
use once_cell::sync::Lazy;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{Read, Write},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, SystemTime},
};

const ENTRIES_MAX: u64 = 200_000;
const BYTES_MAX: u64 = 200 * 1024 * 1024 * 1024;
/// Space is taken in steps, because only a ZIP file says how much there is, and may lie.
const STEP: std::ops::RangeInclusive<u64> = 1024 * 1024..=256 * 1024 * 1024;
const UNFINISHED: &str = "extract-";
const LONGEST: Duration = Duration::from_secs(6 * 3600);

#[derive(Default)]
struct Progress {
    files: AtomicU64,
    bytes: AtomicU64,
    skipped: AtomicU64,
    cancel: AtomicBool,
}

/// The folder in which it is put together. It is gone if nothing comes of it.
struct Stage<'a> {
    config: &'a Config,
    user: &'a SessionUser,
    scope: &'a str,
    root: &'a Path,
    folder: PathBuf,
    held: Vec<String>,
    room: u64,
    progress: &'a Progress,
}
impl Drop for Stage<'_> {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
        self.held.iter().for_each(|id| mutations::release_quota(self.config, Some(id)));
    }
}
impl Stage<'_> {
    fn hold(&mut self, bytes: u64) -> Result<()> {
        mutations::require_disk_capacity(self.root, bytes, 0)?;
        let owner = mutations::quota_owner_id(self.user, self.scope);
        self.held.extend(mutations::check_quota(self.config, owner.as_deref(), self.root, self.scope, bytes)?);
        self.room += bytes;
        Ok(())
    }
    fn grow(&mut self, bytes: u64) -> Result<()> {
        let all = self.progress.bytes.fetch_add(bytes, Relaxed) + bytes;
        if all > BYTES_MAX {
            bail!("archive-too-large")
        }
        while all > self.room {
            let step = self.room.clamp(*STEP.start(), *STEP.end());
            if self.hold(step).is_err() {
                self.hold((all - self.room).max(*STEP.start()))?
            }
        }
        Ok(())
    }
    fn next(&self) -> Result<()> {
        if self.progress.cancel.load(Relaxed) {
            bail!("archive-cancelled")
        }
        if self.progress.files.fetch_add(1, Relaxed) >= ENTRIES_MAX {
            bail!("archive-too-many-entries")
        }
        Ok(())
    }
    fn directory(&self, name: &Path) -> Result<()> {
        fs::create_dir_all(self.folder.join(name)).map_err(|_| anyhow::anyhow!("invalid-archive"))
    }
    /// A later file with the same name wins, as with tar.
    fn file(&mut self, name: &Path, from: &mut dyn Read, modified: Option<SystemTime>) -> Result<()> {
        self.next()?;
        if let Some(parent) = name.parent() {
            self.directory(parent)?
        }
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true).mode(0o660).custom_flags(libc::O_NOFOLLOW);
        let mut out = options.open(self.folder.join(name)).map_err(|_| anyhow::anyhow!("invalid-archive"))?;
        let mut buffer = vec![0; 256 * 1024];
        loop {
            let length = from.read(&mut buffer).map_err(|_| anyhow::anyhow!("archive-read-failed"))?;
            if length == 0 {
                break;
            }
            if self.progress.cancel.load(Relaxed) {
                bail!("archive-cancelled")
            }
            self.grow(length as u64)?;
            out.write_all(&buffer[..length])?;
        }
        if let Some(modified) = modified {
            let _ = out.set_modified(modified);
        }
        Ok(())
    }
    fn skip(&self) {
        self.progress.skipped.fetch_add(1, Relaxed);
    }
}

/// Where a file of an archive goes. What a Mac puts into every ZIP file for itself goes nowhere.
fn place(name: &str) -> Result<Option<PathBuf>> {
    let mut path = PathBuf::new();
    for part in name.split('/').filter(|part| !matches!(*part, "" | ".")) {
        path.push(paths::valid_name(part).map_err(|_| anyhow::anyhow!("invalid-archive-member"))?)
    }
    if path.as_os_str().is_empty()
        || path.starts_with("__MACOSX")
        || path.file_name().is_some_and(|name| name == ".DS_Store")
    {
        return Ok(None);
    }
    if paths::reserved_scope_path(&path) {
        bail!("invalid-archive-member")
    }
    Ok(Some(path))
}

/// The bytes of the password that opens this file. Old Windows programs took them from its Korean code page.
fn key(archive: &mut zip::ZipArchive<File>, locked: usize, password: &str) -> Result<Vec<u8>> {
    if password.is_empty() {
        bail!("archive-password-required")
    }
    for key in [password.as_bytes().to_vec(), encoding_rs::EUC_KR.encode(password).0.into_owned()] {
        match archive.by_index_decrypt(locked, &key) {
            Ok(_) => return Ok(key),
            Err(zip::result::ZipError::InvalidPassword) => {}
            Err(_) => bail!("invalid-archive"),
        }
    }
    bail!("archive-password-wrong")
}

fn from_zip(source: File, password: &str, stage: &mut Stage) -> Result<()> {
    let mut archive = zip::ZipArchive::new(source).map_err(|_| anyhow::anyhow!("invalid-archive"))?;
    let (mut total, mut locked) = (0u64, None);
    for at in 0..archive.len() {
        let file = archive.by_index_raw(at)?;
        if file.encrypted() && !file.is_dir() {
            locked = locked.or(Some(at))
        }
        total = total.saturating_add(file.size());
    }
    let key = locked.map(|locked| key(&mut archive, locked, password)).transpose()?;
    if total > BYTES_MAX {
        bail!("archive-too-large")
    }
    // Said to be this much: when it does not fit, nothing needs to be written to find out.
    stage.hold(total)?;
    for at in 0..archive.len() {
        let file = match &key {
            Some(key) => archive.by_index_decrypt(at, key),
            None => archive.by_index(at),
        };
        let mut file = file.map_err(|error| match error {
            zip::result::ZipError::InvalidPassword => anyhow::anyhow!("archive-password-wrong"),
            _ => anyhow::anyhow!("invalid-archive"),
        })?;
        let encrypted = file.encrypted();
        let name = names::in_zip(&file).map_err(|_| anyhow::anyhow!("invalid-archive-member"))?;
        let Some(name) = place(&name)? else { continue };
        if file.unix_mode().is_some_and(|mode| mode & 0o170000 == 0o120000) {
            stage.skip()
        } else if file.is_dir() {
            stage.directory(&name)?
        } else {
            // The old kind of encryption lets one wrong password in 256 pass; then the content is nonsense.
            stage.file(&name, &mut file, None).map_err(|error| match error.to_string().as_str() {
                "archive-read-failed" if encrypted => anyhow::anyhow!("archive-password-wrong"),
                _ => error,
            })?
        }
    }
    Ok(())
}

fn from_tar(stream: impl Read, stage: &mut Stage) -> Result<()> {
    let broken = |_| anyhow::anyhow!("archive-read-failed");
    let mut archive = tar::Archive::new(stream);
    for entry in archive.entries().map_err(broken)? {
        let mut entry = entry.map_err(broken)?;
        let Some(name) = place(&names::from_bytes(&entry.path_bytes()))? else { continue };
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            stage.directory(&name)?
        } else if kind.is_hard_link() {
            // The same content under a second name.
            let first = entry.link_name_bytes().and_then(|first| place(&names::from_bytes(&first)).ok().flatten());
            match first.and_then(|first| File::open(stage.folder.join(first)).ok()) {
                Some(mut first) => stage.file(&name, &mut first, None)?,
                None => stage.skip(),
            }
        } else if kind.is_file() || kind.is_contiguous() || kind.is_gnu_sparse() {
            let modified = entry.header().mtime().ok().map(|at| SystemTime::UNIX_EPOCH + Duration::from_secs(at));
            stage.file(&name, &mut entry, modified)?
        } else {
            stage.skip()
        }
    }
    std::io::copy(&mut archive.into_inner(), &mut std::io::sink()).map_err(broken)?;
    Ok(())
}

fn from_others(source: File, stage: &mut Stage) -> Result<()> {
    let private = crate::renderer_sandbox::private_workspace()?;
    let tree = fs::canonicalize(private.path())?;
    let work = tree.join("work");
    fs::create_dir(&work)?;
    let mut command = std::process::Command::new("bsdtar");
    command.current_dir(&work).args(["-c", "-f", "-", "--format=pax", "@-"]);
    if !cfg!(test) {
        render_process::isolate_blocking_command(&mut command, &tree)
    }
    let (reader, writer) = std::io::pipe()?;
    let program = render_process::run_into_pipe(command, source, writer, LONGEST)?;
    // Whoever stops reading ends the program as well.
    let result = from_tar(reader, stage);
    let ended = program.join().map_err(|_| anyhow::anyhow!("render-runner-failed"))?;
    match result {
        Err(error) if error.to_string() != "archive-read-failed" => return Err(error),
        Ok(()) if ended.as_ref().is_ok_and(|ended| ended.status.success()) => return Ok(()),
        _ => {}
    }
    let said = String::from_utf8_lossy(&ended?.stderr).to_lowercase();
    bail!(if said.contains("passphrase") || said.contains("encrypt") {
        "archive-encrypted"
    } else if said.contains("unrecognized archive format") {
        "unsupported-archive"
    } else {
        "invalid-archive"
    })
}

/// `photos.tar.gz` becomes the folder `photos`.
fn title(source: &Path) -> &str {
    let stem = source.file_stem().and_then(|name| name.to_str()).unwrap_or("archive");
    let cut = stem.len().saturating_sub(4);
    if stem.is_char_boundary(cut) && cut > 0 && stem[cut..].eq_ignore_ascii_case(".tar") { &stem[..cut] } else { stem }
}

/// What was on its way when the server stopped. Only this program unpacks, and it has just started.
pub(crate) fn clear_unfinished(data: &Path) {
    let left: Vec<_> = mutations::unfinished(data, UNFINISHED, 22).collect();
    let clearing = std::thread::spawn(move || {
        for path in left {
            if let Err(error) = fs::remove_dir_all(&path) {
                eprintln!("an unfinished folder could not be removed: {error}")
            }
        }
    });
    if cfg!(test) {
        clearing.join().unwrap()
    }
}

fn unpack(
    config: &Config,
    user: &SessionUser,
    scope: &str,
    raw: &str,
    password: &str,
    progress: &Progress,
) -> Result<Value> {
    let root = auth::scope_root(config, user, scope)?;
    mutations::require_scope_write(config, user, scope)?;
    let source = paths::user_path(&root, raw)?;
    let kind = documents::archive_kind(&source).context("unsupported-archive")?;
    let archive = documents::open_regular_nofollow(&source)?;
    let base = source.parent().context("invalid-path")?;
    let title = names::composed(paths::valid_name(title(&source))?).into_owned();
    if paths::reserved_scope_path(&base.strip_prefix(&root)?.join(&title)) {
        bail!("reserved-path")
    }
    let unfinished = mutations::internal_dir(&root, ".uploads")?;
    let folder = unfinished.join(format!("{UNFINISHED}{}", security::random_token(16)));
    fs::create_dir(&folder)?;
    let mut stage = Stage { config, user, scope, root: &root, folder, held: Vec::new(), room: 0, progress };
    match kind {
        documents::ArchiveKind::Zip => from_zip(archive, password, &mut stage).map_err(|error| {
            let broken = error.to_string() == "archive-read-failed";
            if broken { anyhow::anyhow!("invalid-archive") } else { error }
        })?,
        documents::ArchiveKind::Other => from_others(archive, &mut stage)?,
    }
    // All of it at once is much faster than file by file.
    if unsafe { libc::syncfs(File::open(&stage.folder)?.as_raw_fd()) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // An archive of one folder with the same name does not become a folder in a folder.
    let mut inside = fs::read_dir(&stage.folder)?.flatten();
    let only = inside.next().filter(|_| inside.next().is_none()).map(|entry| entry.path());
    let made = only.filter(|only| only.is_dir() && only.file_name().is_some_and(|name| *name == *title));
    let made = made.unwrap_or_else(|| stage.folder.clone());
    mutations::require_scope_write(config, user, scope)?;
    if progress.cancel.load(Relaxed) {
        bail!("archive-cancelled") // Writing it all to the disk may have taken a while.
    }
    let mut destination = base.join(&title);
    for number in 1.. {
        match mutations::rename_noreplace(&made, &destination) {
            Ok(()) => break,
            Err(error) if mutations::is_exists_error(&error) && number < 1000 => {
                destination = base.join(format!("{title} ({number})"))
            }
            Err(error) => return Err(error),
        }
    }
    drop(stage);
    documents::finish_unpacked(config, user, scope, &root, &destination)?;
    let count = |number: &AtomicU64| number.load(Relaxed);
    let relative = files::rel(&destination, &root)?;
    let (entries, bytes) = (count(&progress.files), count(&progress.bytes));
    mutations::audit_event(
        config,
        &user.id,
        "file.extract",
        &relative,
        json!({"scope":scope,"entries":entries,"bytes":bytes}),
    )?;
    Ok(json!({"path":relative,"entries":entries,"bytes":bytes,"skipped":count(&progress.skipped)}))
}

/// One archive on its way. In memory only: when the server stops, so does the unpacking.
struct Job {
    owner: String,
    session: String,
    since: i64,
    progress: Progress,
    result: Mutex<Option<Result<Value, String>>>,
}
static JOBS: Lazy<Mutex<HashMap<String, Arc<Job>>>> = Lazy::new(Default::default);
const AT_ONCE: usize = 2;
const KEPT: i64 = 15 * 60;
/// Most are done by then, and the answer is the result. A proxy would give up after about 100 seconds.
const PATIENCE: Duration = Duration::from_secs(8);

fn shown(id: &str, job: &Job) -> Value {
    let mut value = json!({"v":1,"id":id});
    let more = match &*job.result.lock().unwrap() {
        None => {
            json!({"state":"running","entries":job.progress.files.load(Relaxed),"bytes":job.progress.bytes.load(Relaxed)})
        }
        Some(Ok(done)) => {
            value["state"] = json!("done");
            done.clone()
        }
        Some(Err(code)) => json!({"state":"failed","error":code}),
    };
    value.as_object_mut().unwrap().extend(more.as_object().cloned().unwrap_or_default());
    value
}

pub(crate) async fn start(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/files/extract") {
        Ok(user) => user,
        Err(response) => return response,
    };
    let password = body.get("password").map_or(Some(""), Value::as_str).filter(|word| word.len() <= 1024);
    let fields = 3 + usize::from(body.get("password").is_some());
    let (true, Some(password), Some(1), Some(scope), Some(path)) = (
        body.as_object().is_some_and(|body| body.len() == fields),
        password.map(|word| zeroize::Zeroizing::new(word.to_owned())),
        body["v"].as_i64(),
        body["scope"].as_str().map(str::to_owned),
        body["path"].as_str().map(str::to_owned),
    ) else {
        return auth::v2_error("invalid-extract-dto", StatusCode::BAD_REQUEST);
    };
    let id = security::random_token(24);
    let job = Arc::new(Job {
        owner: user.id.clone(),
        session: user.sid.clone(),
        since: auth::now(),
        progress: Progress::default(),
        result: Mutex::new(None),
    });
    {
        let mut jobs = JOBS.lock().unwrap();
        jobs.retain(|_, job| job.result.lock().unwrap().is_none() || job.since > auth::now() - KEPT);
        if jobs.values().filter(|job| job.result.lock().unwrap().is_none()).count() >= AT_ONCE {
            return auth::v2_error("archive-capacity-exceeded", StatusCode::TOO_MANY_REQUESTS);
        }
        jobs.insert(id.clone(), Arc::clone(&job));
    }
    let (config, work) = (Arc::clone(&state.config), Arc::clone(&job));
    let mut task = tokio::task::spawn_blocking(move || {
        // Also when it panics: a job without a result would keep its place forever.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            unpack(&config, &user, &scope, &path, &password, &work.progress)
        }));
        let result = result.unwrap_or_else(|_| Err(anyhow::anyhow!("archive-failed")));
        *work.result.lock().unwrap() = Some(result.map_err(|error| {
            let missing = error.downcast_ref::<std::io::Error>().map(std::io::Error::kind);
            let code = match missing {
                Some(std::io::ErrorKind::NotFound) => "not-found".into(),
                _ => error.to_string(),
            };
            let known = code.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
            if !known {
                eprintln!("unpacking an archive failed: {error:#}")
            }
            if known { code } else { "archive-failed".into() }
        }));
    });
    let _ = tokio::time::timeout(PATIENCE, &mut task).await;
    let failed = job.result.lock().unwrap().as_ref().and_then(|result| result.as_ref().err().cloned());
    if let Some(code) = failed {
        return crate::server::document_error(anyhow::anyhow!(code));
    }
    let ready = job.result.lock().unwrap().is_some();
    auth::v2_json(if ready { StatusCode::CREATED } else { StatusCode::ACCEPTED }, shown(&id, &job))
}

pub(crate) async fn status(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    method: Method,
) -> Response {
    let stop = method == Method::DELETE;
    let user = match auth::authenticate(&state.config, &headers, stop, true, "/api/v2/files/extract") {
        Ok(user) => user,
        Err(response) => return response,
    };
    let job = JOBS.lock().unwrap().get(&id).filter(|job| job.owner == user.id && job.session == user.sid).cloned();
    let Some(job) = job else { return auth::v2_error("archive-job-not-found", StatusCode::NOT_FOUND) };
    if stop {
        job.progress.cancel.store(true, Relaxed)
    }
    auth::v2_ok(shown(&id, &job))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_files_go() {
        assert_eq!(place("./a//b.txt").unwrap(), Some("a/b.txt".into()));
        assert_eq!(place("/etc/passwd").unwrap(), Some("etc/passwd".into()));
        assert_eq!(place(".git/config").unwrap(), Some(".git/config".into()));
        for nothing in ["", "./", "__MACOSX/a", "a/.DS_Store"] {
            assert_eq!(place(nothing).unwrap(), None, "{nothing}");
        }
        for wrong in ["../a", "a/../../b", "a\\b", "a\0", ".trash/x"] {
            assert!(place(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn only_unfinished_folders_are_cleared() {
        let data = tempfile::tempdir().unwrap();
        for scope in ["homes/one", "teams/two", "shared"] {
            let uploads = data.path().join(scope).join(".uploads");
            let ours = uploads.join(format!("{UNFINISHED}{}", security::random_token(16)));
            fs::create_dir_all(ours.join("a")).unwrap();
            fs::create_dir_all(uploads.join("extract-of-a-book")).unwrap();
            fs::create_dir_all(data.path().join(scope).join(ours.file_name().unwrap())).unwrap();
            clear_unfinished(data.path());
            assert_eq!(fs::read_dir(&uploads).unwrap().count(), 1);
            assert!(data.path().join(scope).join(ours.file_name().unwrap()).exists());
        }
    }

    #[test]
    fn what_the_folder_is_called() {
        for (name, wanted) in
            [("photos.tar.gz", "photos"), ("a.b.zip", "a.b"), (".tar.gz", ".tar"), ("한글.TAR.xz", "한글")]
        {
            assert_eq!(title(Path::new(name)), wanted, "{name}");
        }
    }
}
