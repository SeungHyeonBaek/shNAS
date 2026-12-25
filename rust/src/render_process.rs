//! Bounded converter output, resources and cancellation-safe lifetime.
//!
//! Each converter starts in its own Unix process group. Keep the direct child
//! unreaped while draining its pipes so a timeout cannot signal a reused PGID.
//! Limits are per process, not a replacement for a container/cgroup budget.
//! How many processes a converter starts is counted here: the kernel's own limit
//! counts everything the user runs, in every container and on the desktop. A private working directory and a cleared environment
//! do not restrict filesystem access. Document/media callers additionally use
//! `isolated_command` to require OS filesystem, network and process confinement.
//! The typed native-storage adapter uses the bounded runner without that policy.
use anyhow::{Context, Result, bail};
use std::{
    ffi::OsStr,
    io,
    path::Path,
    process::{Output, Stdio},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
    time::timeout,
};

pub const DIAGNOSTIC_STDOUT: usize = 1024 * 1024;
const DIAGNOSTIC_STDERR: usize = 64 * 1024;
pub const TOOL_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
const INPUT_TREE_MARKER: &str = "SHNAS_RENDER_INPUT_ROOT";

#[derive(Clone, Copy)]
struct Limits {
    memory_bytes: u64,
    cpu_seconds: u64,
    file_bytes: u64,
    processes: u64,
    open_files: u64,
    threads: u64,
}

fn env_limit(name: &str, default: u64, low: u64, high: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default).clamp(low, high)
}

pub fn threads() -> u64 {
    env_limit("NAS_RENDER_THREADS", 2, 1, 8)
}

impl Limits {
    fn for_duration(duration: Duration) -> Self {
        Self {
            memory_bytes: env_limit("NAS_RENDER_MEMORY_MB", 2048, 128, 8192) * 1024 * 1024,
            cpu_seconds: duration.as_secs().saturating_add(1).clamp(1, 601),
            file_bytes: env_limit("NAS_RENDER_FILE_MAX_BYTES", 1024 * 1024 * 1024, 1024 * 1024, 2 * 1024 * 1024 * 1024),
            processes: env_limit("NAS_RENDER_PROCESSES", 256, 16, 1024),
            open_files: 256,
            threads: threads(),
        }
    }
}

/// Converter binaries are selected by the application/configuration, never by
/// document content. All input/output arguments should be absolute paths.
pub fn workspace_command(program: impl AsRef<OsStr>, workspace: &Path) -> Command {
    let mut command = Command::new(program);
    command.current_dir(workspace);
    command
}

/// The private input directory is a direct parent of the writable work tree.
/// This marker is internal command metadata and is removed before exec; it is
/// never read from the ambient environment or accepted in a render request.
pub fn isolated_command(program: impl AsRef<OsStr>, workspace: &Path, input_tree: &Path) -> Command {
    let mut command = workspace_command(program, workspace);
    command.env(INPUT_TREE_MARKER, input_tree);
    command
}

pub fn isolate_blocking_command(command: &mut std::process::Command, input_tree: &Path) {
    command.env(INPUT_TREE_MARKER, input_tree);
}

fn sanitize_environment(command: &mut Command, workspace: &Path, limits: Limits) {
    // Do not inherit NAS secrets, proxy settings, LD_PRELOAD, language runtime
    // hooks, or the service account's HOME/configuration. The sole optional
    // converter configuration directory is explicitly installed by our caller.
    let magick_config = command
        .as_std()
        .get_envs()
        .find(|(name, _)| *name == OsStr::new("MAGICK_CONFIGURE_PATH"))
        .and_then(|(_, value)| value.map(ToOwned::to_owned));
    command
        .env_clear()
        .env("PATH", TOOL_PATH)
        .env("LANG", "C.UTF-8")
        .env("LC_ALL", "C.UTF-8")
        .env("HOME", workspace)
        .env("TMPDIR", workspace)
        .env("XDG_CONFIG_HOME", workspace.join("config"))
        .env("XDG_CACHE_HOME", workspace.join("cache"))
        .env("XDG_DATA_HOME", workspace.join("data"))
        .env("OMP_NUM_THREADS", limits.threads.to_string())
        .env("OMP_THREAD_LIMIT", limits.threads.to_string())
        .env("OPENBLAS_NUM_THREADS", limits.threads.to_string())
        .env("MAGICK_THREAD_LIMIT", limits.threads.to_string())
        .env("MAGICK_MEMORY_LIMIT", (limits.memory_bytes / 4).to_string())
        .env("MAGICK_MAP_LIMIT", (limits.memory_bytes / 4).to_string())
        .env("MAGICK_DISK_LIMIT", limits.file_bytes.to_string())
        .env("SAL_USE_VCLPLUGIN", "svp");
    if let Some(directory) = magick_config {
        command.env("MAGICK_CONFIGURE_PATH", directory);
    }
}

// This helper is called after fork; only async-signal-safe libc calls and plain
// arithmetic are used. Never raise an inherited administrator resource limit.
unsafe fn child_limits(limits: Limits) -> io::Result<()> {
    for (resource, requested) in [
        (libc::RLIMIT_AS, limits.memory_bytes),
        (libc::RLIMIT_CPU, limits.cpu_seconds),
        (libc::RLIMIT_FSIZE, limits.file_bytes),
        (libc::RLIMIT_NOFILE, limits.open_files),
        (libc::RLIMIT_CORE, 0),
    ] {
        let mut previous: libc::rlimit = unsafe { std::mem::zeroed() };
        if unsafe { libc::getrlimit(resource, &mut previous) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let value = (requested as libc::rlim_t).min(previous.rlim_cur).min(previous.rlim_max);
        let limit = libc::rlimit { rlim_cur: value, rlim_max: value };
        if unsafe { libc::setrlimit(resource, &limit) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(target_os = "linux")]
    if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Threads of a process group. The sandbox does not let a converter leave its group.
fn group_threads(group: i32) -> u64 {
    let Ok(processes) = std::fs::read_dir("/proc") else { return 0 };
    let threads = |entry: std::fs::DirEntry| {
        entry.file_name().to_str()?.parse::<i32>().ok()?;
        let stat = std::fs::read_to_string(entry.path().join("stat")).ok()?;
        // The name in the brackets may hold anything; after it come state, parent and group.
        let mut fields = stat.rsplit_once(')')?.1.split_whitespace();
        if fields.nth(2)?.parse() != Ok(group) {
            return None;
        }
        fields.nth(14)?.parse::<u64>().ok()
    };
    processes.flatten().filter_map(threads).sum()
}

/// Ends with an error once the converter runs more than it may.
async fn outgrown(group: i32, most: u64) -> anyhow::Error {
    let mut pause = Duration::from_millis(50);
    loop {
        tokio::time::sleep(pause).await;
        if tokio::task::spawn_blocking(move || group_threads(group)).await.is_ok_and(|now| now > most) {
            return anyhow::anyhow!("render-too-many-processes");
        }
        pause = (pause * 2).min(Duration::from_millis(250));
    }
}

/// Observe the leader's exit without reaping it. A zombie still reserves its
/// PID/PGID, so descendants with closed pipes can be killed before child.wait().
async fn exited_unreaped(pid: i32) -> Result<()> {
    loop {
        // siginfo_t is not Send, so it must not live across the await below.
        let exited = {
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let result = unsafe {
                libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT | libc::WNOHANG)
            };
            if result != 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error).context("render-wait-failed");
            }
            (unsafe { info.si_pid() }) == pid
        };
        if exited {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

struct Running {
    child: Child,
    group: Option<i32>,
}
impl Running {
    fn stop(&mut self) {
        if let Some(id) = self.group.take() {
            // Only the new group created for our own still-owned child is used.
            // Positive PID > 1 prevents accidentally addressing all processes.
            if id > 1 {
                unsafe {
                    libc::kill(-id, libc::SIGKILL);
                }
            }
        }
        let _ = self.child.start_kill();
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        if self.group.is_some() {
            self.stop();
        }
        // kill_on_drop is a backstop. On async cancellation Tokio reaps the
        // direct child on a best-effort basis; normal error paths await it below.
    }
}

async fn read_limited<R: AsyncRead + Unpin>(mut reader: R, max: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(max.min(8192));
    let mut chunk = [0u8; 8192];
    loop {
        let n = reader.read(&mut chunk).await?;
        if n == 0 {
            return Ok(bytes);
        }
        if n > max.saturating_sub(bytes.len()) {
            bail!("render-output-too-large");
        }
        let needed = bytes.len() + n;
        if needed > bytes.capacity() {
            let next = bytes.capacity().saturating_mul(2).max(needed).min(max);
            bytes.try_reserve_exact(next - bytes.len()).context("render-output-allocation")?;
        }
        bytes.extend_from_slice(&chunk[..n]);
    }
}

pub async fn run(command: Command, duration: Duration, stdout_max: usize) -> Result<Output> {
    run_with_limits(command, duration, stdout_max, Limits::for_duration(duration)).await
}

async fn run_with_limits(command: Command, duration: Duration, stdout_max: usize, limits: Limits) -> Result<Output> {
    run_with_files(command, duration, stdout_max, limits, None, None).await
}

async fn run_with_files(
    mut command: Command,
    duration: Duration,
    stdout_max: usize,
    limits: Limits,
    input: Option<std::fs::File>,
    output: Option<std::fs::File>,
) -> Result<Output> {
    if duration.is_zero() {
        bail!("render-timeout");
    }
    // Old callers that do not supply a workspace still get an isolated HOME and
    // cwd. Keep it alive until the child has been stopped and reaped.
    let temporary = if command.as_std().get_current_dir().is_none() { Some(tempfile::tempdir()?) } else { None };
    if let Some(directory) = &temporary {
        command.current_dir(directory.path());
    }
    let workspace = command.as_std().get_current_dir().context("render-workspace-missing")?.to_path_buf();
    let input_tree = command
        .as_std()
        .get_envs()
        .find(|(name, _)| *name == OsStr::new(INPUT_TREE_MARKER))
        .and_then(|(_, value)| value.map(std::path::PathBuf::from));
    // Construct all rules/BPF before fork, while allocation and path lookup are
    // safe. Unsupported confinement fails before any parser is spawned.
    let isolation = input_tree
        .as_deref()
        .map(|root| crate::renderer_sandbox::prepare(command.as_std().get_program(), &workspace, root))
        .transpose()?;
    sanitize_environment(&mut command, &workspace, limits);
    let file_output = output.is_some();
    command
        .stdin(input.map(Stdio::from).unwrap_or_else(Stdio::null))
        .stdout(output.map(Stdio::from).unwrap_or_else(Stdio::piped))
        .stderr(Stdio::piped());
    command.kill_on_drop(true).process_group(0);
    unsafe {
        command.pre_exec(move || {
            child_limits(limits)?;
            if let Some(policy) = &isolation {
                policy.enforce()?;
            }
            Ok(())
        });
    }
    crate::perf::process_spawn();
    let child = command.spawn().context("render-spawn-failed")?;
    let group = child.id().and_then(|v| i32::try_from(v).ok()).filter(|v| *v > 1);
    let mut running = Running { child, group };
    if running.group.is_none() {
        running.stop();
        bail!("render-invalid-process-id");
    }
    let stdout = running.child.stdout.take();
    if !file_output && stdout.is_none() {
        bail!("render-stdout-missing");
    }
    let stderr = running.child.stderr.take().context("render-stderr-missing")?;
    let group = running.group.context("render-invalid-process-id")?;
    let work = async {
        // Deliberately do not wait/reap concurrently with the readers: a helper
        // may outlive the group leader while retaining a pipe, even after exit 0.
        let (stdout, stderr) = tokio::try_join!(
            async {
                match stdout {
                    Some(reader) => read_limited(reader, stdout_max).await,
                    None => Ok(Vec::new()),
                }
            },
            read_limited(stderr, DIAGNOSTIC_STDERR)
        )?;
        exited_unreaped(group).await?;
        // A successful leader can leave a helper alive after redirecting both
        // pipes. Stop that helper while the leader still reserves the PGID.
        running.stop();
        let status = running.child.wait().await.context("render-wait-failed")?;
        running.group = None; // No await between reap and disarming group signal.
        Ok::<_, anyhow::Error>(Output { status, stdout, stderr })
    };
    let result = timeout(duration, async {
        tokio::select! {
            biased;
            output = work => output,
            error = outgrown(group, limits.processes) => Err(error),
        }
    })
    .await;
    match result {
        Ok(Ok(value)) => Ok(value),
        other => {
            running.stop();
            let _ = timeout(Duration::from_secs(2), running.child.wait()).await;
            match other {
                Ok(Err(error)) => Err(error),
                _ => bail!("render-timeout"),
            }
        }
    }
}

/// The existing media API is synchronous and is also called from Tokio worker
/// loops. A small dedicated runtime avoids nested block_on panics in either a
/// current-thread runtime or a spawn_blocking caller. The child has the same
/// deadline, output and resource policy as asynchronous document converters.
pub fn run_blocking(command: std::process::Command, duration: Duration, stdout_max: usize) -> Result<Output> {
    run_blocking_from(command, None, duration, stdout_max)
}

/// The same with an open file as the standard input of the converter.
pub fn run_blocking_from(
    command: std::process::Command,
    input: Option<std::fs::File>,
    duration: Duration,
    stdout_max: usize,
) -> Result<Output> {
    std::thread::Builder::new()
        .name("shnas-converter".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
            let limits = Limits::for_duration(duration);
            runtime.block_on(run_with_files(command.into(), duration, stdout_max, limits, input, None))
        })
        .context("render-runner-start-failed")?
        .join()
        .map_err(|_| anyhow::anyhow!("render-runner-failed"))?
}

/// For output of any length that is read while it is made. The program ends when the reader goes away.
pub fn run_into_pipe(
    command: std::process::Command,
    input: std::fs::File,
    output: std::io::PipeWriter,
    duration: Duration,
) -> Result<std::thread::JoinHandle<Result<Output>>> {
    let mut limits = Limits::for_duration(duration);
    limits.cpu_seconds = duration.as_secs().saturating_add(1);
    let output = std::fs::File::from(std::os::fd::OwnedFd::from(output));
    std::thread::Builder::new()
        .name("shnas-converter".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
            let run = run_with_files(command.into(), duration, DIAGNOSTIC_STDOUT, limits, Some(input), Some(output));
            runtime.block_on(run)
        })
        .context("render-runner-start-failed")
}

/// Native send/receive streams go directly between already-open private files
/// and the child, never through an unbounded Vec. RLIMIT_FSIZE bounds a sender's
/// output. One sentinel byte lets copy_file_range detect EOF exactly at the
/// accepted size; the retained descriptor rejects and truncates any excess.
/// Only the storage adapter may choose these descriptors and its fixed CLI.
pub fn run_streaming_blocking(
    command: std::process::Command,
    input: Option<std::fs::File>,
    output: Option<std::fs::File>,
    duration: Duration,
    max_stream_bytes: u64,
) -> Result<Output> {
    use std::os::unix::fs::MetadataExt;
    if max_stream_bytes == 0 || max_stream_bytes > 16 * 1024 * 1024 * 1024 * 1024 {
        bail!("storage-stream-budget-invalid");
    }
    let input_meta = input.as_ref().map(std::fs::File::metadata).transpose()?;
    if input_meta.as_ref().is_some_and(|meta| !meta.is_file() || meta.len() > max_stream_bytes || meta.nlink() != 1) {
        bail!("storage-stream-input-invalid");
    }
    if let Some(file) = output.as_ref() {
        let meta = file.metadata()?;
        if !meta.is_file()
            || meta.len() != 0
            || meta.nlink() != 1
            || input_meta.as_ref().is_some_and(|input| input.dev() == meta.dev() && input.ino() == meta.ino())
        {
            bail!("storage-stream-output-invalid");
        }
    }
    let output_probe = output.as_ref().map(std::fs::File::try_clone).transpose()?;
    let mut limits = Limits::for_duration(duration);
    limits.file_bytes = max_stream_bytes + 1;
    limits.cpu_seconds = duration.as_secs().saturating_add(1).clamp(1, 86_401);
    std::thread::Builder::new()
        .name("shnas-storage-command".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
            let result =
                runtime.block_on(run_with_files(command.into(), duration, DIAGNOSTIC_STDOUT, limits, input, output));
            if let Some(file) = output_probe {
                if file.metadata()?.len() > max_stream_bytes {
                    file.set_len(max_stream_bytes)?;
                    bail!("storage-stream-too-large");
                }
            }
            result
        })
        .context("storage-runner-start-failed")?
        .join()
        .map_err(|_| anyhow::anyhow!("storage-runner-failed"))?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn empty_output_with_zero_budget_is_valid() {
        assert!(read_limited(&b""[..], 0).await.unwrap().is_empty());
        assert!(read_limited(&b"x"[..], 0).await.is_err());
    }
    #[tokio::test]
    async fn byte_limits_preserve_binary_content() {
        let input = vec![0, 255, 1, 0];
        assert_eq!(read_limited(input.as_slice(), 4).await.unwrap(), input);
        assert!(read_limited(input.as_slice(), 3).await.is_err());
    }
    #[tokio::test]
    async fn a_leader_exit_with_inherited_pipes_is_still_bounded() {
        let d = tempfile::tempdir().unwrap();
        let late = d.path().join("late");
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "(sleep 0.4; printf late >\"$1\") & exit 0", "fixture"]).arg(&late);
        assert!(run(cmd, Duration::from_millis(100), 1024).await.is_err());
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(!late.exists());
    }
    #[tokio::test]
    async fn closed_pipes_do_not_disable_the_deadline() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "exec 1>&- 2>&-; sleep 1"]);
        let started = std::time::Instant::now();
        let e = run(cmd, Duration::from_millis(80), 1024).await.unwrap_err();
        assert!(e.to_string().contains("render-timeout"));
        assert!(started.elapsed() < Duration::from_millis(900));
    }

    #[tokio::test]
    async fn successful_leader_cannot_leave_detached_output_helpers() {
        let dir = tempfile::tempdir().unwrap();
        let late = dir.path().join("late");
        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            "(exec 0</dev/null 1>/dev/null 2>/dev/null; sleep 0.4; printf late >\"$1\") & exit 7",
            "fixture",
        ])
        .arg(&late);
        let output = run(cmd, Duration::from_secs(2), 1024).await.unwrap();
        assert_eq!(output.status.code(), Some(7));
        tokio::time::sleep(Duration::from_millis(550)).await;
        assert!(!late.exists(), "a reaped successful leader must not leave writing helpers");
    }

    #[tokio::test]
    async fn secrets_loader_hooks_and_proxy_settings_are_not_inherited() {
        let dir = tempfile::tempdir().unwrap();
        let mut cmd = workspace_command("sh", dir.path());
        cmd.args(["-c", "test -z \"${DOCRENDER_SECRET+x}${NAS_SECRET+x}${LD_PRELOAD+x}${HTTP_PROXY+x}\" && test \"$HOME\" = \"$PWD\" && test \"$TMPDIR\" = \"$PWD\" && printf clean"]);
        for key in ["DOCRENDER_SECRET", "NAS_SECRET", "LD_PRELOAD", "HTTP_PROXY"] {
            cmd.env(key, "synthetic-fixture-value");
        }
        let output = run(cmd, Duration::from_secs(2), 1024).await.unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"clean");
    }

    #[tokio::test]
    async fn file_growth_is_stopped_by_the_kernel_and_next_job_runs() {
        let dir = tempfile::tempdir().unwrap();
        let output_path = dir.path().join("oversized");
        let mut cmd = workspace_command("sh", dir.path());
        cmd.args(["-c", "exec head -c 1048576 /dev/zero >\"$1\"", "fixture"]).arg(&output_path);
        let mut limits = Limits::for_duration(Duration::from_secs(3));
        limits.file_bytes = 1024;
        let output = run_with_limits(cmd, Duration::from_secs(3), 1024, limits).await.unwrap();
        assert!(!output.status.success());
        assert!(std::fs::metadata(&output_path).unwrap().len() <= 1024);
        let mut next = Command::new("sh");
        next.args(["-c", "printf recovered"]);
        assert_eq!(run(next, Duration::from_secs(2), 1024).await.unwrap().stdout, b"recovered");
    }

    #[tokio::test]
    async fn only_the_processes_of_the_converter_itself_count() {
        let mut limits = Limits::for_duration(Duration::from_secs(8));
        limits.processes = 16;
        // What else this user runs, in other containers or on a desktop, is none of its business.
        let (stop, wait) = std::sync::mpsc::channel::<()>();
        let wait = std::sync::Arc::new(std::sync::Mutex::new(wait));
        let others: Vec<_> = (0..40)
            .map(|_| {
                let wait = std::sync::Arc::clone(&wait);
                std::thread::spawn(move || wait.lock().unwrap().recv().unwrap_err())
            })
            .collect();
        let children = |number: u32| {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", &format!("for n in $(seq {number}); do sleep 0.6 & done; wait; printf done")]);
            cmd
        };
        let output = run_with_limits(children(8), Duration::from_secs(8), 1024, limits).await.unwrap();
        assert_eq!(output.stdout, b"done");
        let error = run_with_limits(children(40), Duration::from_secs(8), 1024, limits).await.unwrap_err();
        assert_eq!(error.to_string(), "render-too-many-processes");
        drop(stop);
        assert!(others.into_iter().all(|other| other.join().is_ok()));
    }

    #[tokio::test]
    async fn busy_converter_cannot_ignore_the_cpu_limit() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "while :; do :; done"]);
        let mut limits = Limits::for_duration(Duration::from_secs(8));
        limits.cpu_seconds = 1;
        let output = run_with_limits(cmd, Duration::from_secs(8), 1024, limits).await.unwrap();
        assert!(!output.status.success());
        use std::os::unix::process::ExitStatusExt;
        assert!(matches!(output.status.signal(), Some(libc::SIGKILL) | Some(libc::SIGXCPU)));
    }

    #[tokio::test]
    async fn address_space_limit_rejects_a_large_allocation_and_the_runner_recovers() {
        let mut command = Command::new("python3");
        command.args([
            "-I",
            "-S",
            "-c",
            "import sys\ntry:\n    value=bytearray(512*1024*1024)\nexcept MemoryError:\n    sys.exit(73)\nsys.exit(17)",
        ]);
        let mut limits = Limits::for_duration(Duration::from_secs(4));
        limits.memory_bytes = 128 * 1024 * 1024;
        let output = run_with_limits(command, Duration::from_secs(4), 1024, limits).await.unwrap();
        assert_eq!(output.status.code(), Some(73), "native allocation exceeded the configured address-space limit");
        let mut next = Command::new("sh");
        next.args(["-c", "printf healthy"]);
        assert_eq!(run(next, Duration::from_secs(2), 1024).await.unwrap().stdout, b"healthy");
    }

    #[tokio::test]
    async fn blocking_bridge_works_inside_current_thread_runtime() {
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", "printf bridge"]);
        assert_eq!(run_blocking(cmd, Duration::from_secs(2), 1024).unwrap().stdout, b"bridge");
    }

    #[test]
    fn private_streams_are_binary_exact_bounded_and_never_captured_in_memory() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source");
        let destination = directory.path().join("destination");
        let bytes = (0u8..=255).cycle().take(65_536).collect::<Vec<_>>();
        std::fs::write(&source, &bytes).unwrap();
        let output = std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&destination).unwrap();
        let result = run_streaming_blocking(
            std::process::Command::new("cat"),
            Some(std::fs::File::open(&source).unwrap()),
            Some(output),
            Duration::from_secs(3),
            65_536,
        )
        .unwrap();
        assert!(
            result.status.success(),
            "stream status {:?}: {}",
            result.status,
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(result.stdout.is_empty());
        assert_eq!(std::fs::read(&destination).unwrap(), bytes);
        let empty = directory.path().join("empty");
        let output = std::fs::OpenOptions::new().write(true).create_new(true).open(&empty).unwrap();
        assert!(
            run_streaming_blocking(std::process::Command::new("cat"), None, Some(output), Duration::from_secs(3), 1)
                .unwrap()
                .status
                .success()
        );
        assert_eq!(std::fs::metadata(empty).unwrap().len(), 0);
        assert!(
            run_streaming_blocking(std::process::Command::new("cat"), None, None, Duration::from_secs(3), 0).is_err()
        );
        for produced in [1025, 65_536] {
            let limited = directory.path().join(format!("limited-{produced}"));
            let output = std::fs::OpenOptions::new().write(true).create_new(true).open(&limited).unwrap();
            let mut command = std::process::Command::new("head");
            command.args(["-c", &produced.to_string(), "/dev/zero"]);
            let result = run_streaming_blocking(command, None, Some(output), Duration::from_secs(3), 1024);
            assert!(result.is_err(), "{produced} bytes must not be published with a 1024-byte budget");
            assert!(std::fs::metadata(&limited).unwrap().len() <= 1024);
        }
    }
}
