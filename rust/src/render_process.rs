//! Bounded converter output and cancellation-safe subprocess lifetime.
//!
//! Each converter starts in its own Unix process group. Keep the direct child
//! unreaped while draining its pipes so a timeout cannot signal a reused PGID.
//! This is resource containment, not a sandbox against a converter that escapes
//! its process group; the renderer container remains the outer isolation layer.
use anyhow::{bail, Context, Result};
use std::{process::{Output, Stdio}, time::Duration};
use tokio::{io::{AsyncRead, AsyncReadExt}, process::{Child, Command}, time::timeout};

pub const DIAGNOSTIC_STDOUT: usize = 1024 * 1024;
const DIAGNOSTIC_STDERR: usize = 64 * 1024;

struct Running {
    child: Child,
    group: Option<i32>,
}
impl Running {
    fn stop(&mut self) {
        if let Some(id) = self.group.take() {
            // Only the new group created for our own still-owned child is used.
            // Positive PID > 1 prevents accidentally addressing all processes.
            if id > 1 { unsafe { libc::kill(-id, libc::SIGKILL); } }
        }
        let _ = self.child.start_kill();
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        if self.group.is_some() { self.stop(); }
        // kill_on_drop is a backstop. On async cancellation Tokio reaps the
        // direct child on a best-effort basis; normal error paths await it below.
    }
}

async fn read_limited<R: AsyncRead + Unpin>(mut reader: R, max: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(max.min(8192));
    let mut chunk = [0u8; 8192];
    loop {
        let n = reader.read(&mut chunk).await?;
        if n == 0 { return Ok(bytes); }
        if n > max.saturating_sub(bytes.len()) { bail!("render-output-too-large"); }
        let needed = bytes.len() + n;
        if needed > bytes.capacity() {
            let next = bytes.capacity().saturating_mul(2).max(needed).min(max);
            bytes.try_reserve_exact(next - bytes.len()).context("render-output-allocation")?;
        }
        bytes.extend_from_slice(&chunk[..n]);
    }
}

pub async fn run(mut command: Command, duration: Duration, stdout_max: usize) -> Result<Output> {
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    command.kill_on_drop(true).process_group(0);
    crate::perf::process_spawn();
    let child = command.spawn().context("render-spawn-failed")?;
    let group = child.id().and_then(|v| i32::try_from(v).ok()).filter(|v| *v > 1);
    let mut running = Running { child, group };
    if running.group.is_none() { running.stop(); bail!("render-invalid-process-id"); }
    let stdout = running.child.stdout.take().context("render-stdout-missing")?;
    let stderr = running.child.stderr.take().context("render-stderr-missing")?;
    let result = timeout(duration, async {
        // Deliberately do not wait/reap concurrently with the readers: a helper
        // may outlive the group leader while retaining a pipe, even after exit 0.
        let (stdout, stderr) = tokio::try_join!(
            read_limited(stdout, stdout_max), read_limited(stderr, DIAGNOSTIC_STDERR)
        )?;
        let status = running.child.wait().await.context("render-wait-failed")?;
        running.group = None; // No await between reap and disarming group signal.
        Ok::<_, anyhow::Error>(Output { status, stdout, stderr })
    }).await;
    match result {
        Ok(Ok(value)) => Ok(value),
        other => {
            running.stop();
            let _ = timeout(Duration::from_secs(2), running.child.wait()).await;
            match other { Ok(Err(error)) => Err(error), _ => bail!("render-timeout") }
        }
    }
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
        let input=vec![0,255,1,0];
        assert_eq!(read_limited(input.as_slice(),4).await.unwrap(),input);
        assert!(read_limited(input.as_slice(),3).await.is_err());
    }
    #[tokio::test]
    async fn a_leader_exit_with_inherited_pipes_is_still_bounded() {
        let d=tempfile::tempdir().unwrap();let late=d.path().join("late");
        let mut cmd=Command::new("sh");
        cmd.args(["-c","(sleep 0.4; printf late >\"$1\") & exit 0","fixture"]).arg(&late);
        assert!(run(cmd,Duration::from_millis(100),1024).await.is_err());
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(!late.exists());
    }
    #[tokio::test]
    async fn closed_pipes_do_not_disable_the_deadline() {
        let mut cmd=Command::new("sh");cmd.args(["-c","exec 1>&- 2>&-; sleep 1"]);
        let started=std::time::Instant::now();
        let e=run(cmd,Duration::from_millis(80),1024).await.unwrap_err();
        assert!(e.to_string().contains("render-timeout"));
        assert!(started.elapsed()<Duration::from_millis(900));
    }
}
