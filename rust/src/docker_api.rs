//! The few Docker Engine calls the maintenance service repeats all day, sent straight to the
//! socket. Starting the `docker` command for each of them kept an idle NAS busy, and
//! `docker stats` needs more than a second because it waits for a second sample.
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{io::{Read, Write}, os::unix::net::UnixStream, path::Path, time::Duration};

const SOCKET: &str = "/var/run/docker.sock";
const MAX_REPLY: u64 = 4 * 1024 * 1024;

pub struct Memory { pub limit: u64, pub usage: Option<u64> }

fn request(socket: &Path, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
    let mut stream = UnixStream::connect(socket).context("docker-unavailable")?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let body = body.map(Value::to_string).unwrap_or_default();
    // HTTP/1.0: the engine answers without chunks and closes the connection at the end.
    write!(stream, "{method} {path} HTTP/1.0\r\nHost: docker\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len())?;
    let mut raw = Vec::new();
    stream.take(MAX_REPLY + 1).read_to_end(&mut raw)?;
    if raw.len() as u64 > MAX_REPLY { bail!("docker-reply-too-large") }
    let split = raw.windows(4).position(|part| part == b"\r\n\r\n").context("docker-reply-invalid")?;
    let status = std::str::from_utf8(&raw[..split])?.split_whitespace().nth(1).and_then(|code| code.parse::<u16>().ok()).context("docker-reply-invalid")?;
    let value = serde_json::from_slice::<Value>(&raw[split + 4..]).unwrap_or(Value::Null);
    if !(200..300).contains(&status) {
        bail!("docker-request-failed:{status}:{}", value["message"].as_str().unwrap_or_default().chars().take(200).collect::<String>())
    }
    Ok(value)
}

fn container_path(name: &str, action: &str) -> Result<String> {
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-')) { bail!("docker-invalid-container") }
    Ok(format!("/containers/{name}/{action}"))
}

/// Memory in use the way `docker stats` shows it: without the page cache the kernel can drop.
fn used(stats: &Value) -> Option<u64> {
    let memory = &stats["memory_stats"];
    let cache = memory["stats"]["inactive_file"].as_u64().or_else(|| memory["stats"]["total_inactive_file"].as_u64()).unwrap_or(0);
    memory["usage"].as_u64().map(|usage| usage.saturating_sub(cache))
}

fn memory_at(socket: &Path, name: &str) -> Result<Memory> {
    let inspected = request(socket, "GET", &container_path(name, "json")?, None)?;
    let limit = inspected["HostConfig"]["Memory"].as_u64().context("docker-reply-invalid")?;
    let usage = request(socket, "GET", &container_path(name, "stats?stream=false&one-shot=true")?, None).ok().as_ref().and_then(used);
    Ok(Memory { limit, usage })
}

fn set_memory_at(socket: &Path, name: &str, bytes: u64) -> Result<()> {
    request(socket, "POST", &container_path(name, "update")?, Some(&json!({"Memory": bytes, "MemorySwap": bytes.saturating_mul(2)})))?;
    Ok(())
}

pub fn memory(name: &str) -> Result<Memory> { memory_at(Path::new(SOCKET), name) }
pub fn set_memory(name: &str, bytes: u64) -> Result<()> { set_memory_at(Path::new(SOCKET), name, bytes) }

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    /// Answers each connection with the next reply and hands back what was asked.
    fn engine(replies: Vec<(u16, Value)>) -> (tempfile::TempDir, std::path::PathBuf, std::thread::JoinHandle<Vec<String>>) {
        let directory = tempfile::tempdir().unwrap();
        let socket = directory.path().join("docker.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let worker = std::thread::spawn(move || replies.into_iter().map(|(status, value)| {
            let (mut stream, _) = listener.accept().unwrap();
            let mut seen = Vec::new();
            let mut part = [0u8; 4096];
            loop {
                let read = stream.read(&mut part).unwrap();
                seen.extend_from_slice(&part[..read]);
                let text = String::from_utf8_lossy(&seen).into_owned();
                let Some((head, body)) = text.split_once("\r\n\r\n") else { continue };
                let length: usize = head.lines().find_map(|line| line.strip_prefix("Content-Length: ")).unwrap().parse().unwrap();
                if body.len() >= length { break }
            }
            write!(stream, "HTTP/1.0 {status} X\r\nContent-Type: application/json\r\n\r\n{value}").unwrap();
            String::from_utf8(seen).unwrap()
        }).collect());
        (directory, socket, worker)
    }

    #[test]
    fn reads_the_limit_and_the_memory_docker_stats_would_show() {
        let (_directory, socket, worker) = engine(vec![
            (200, json!({"HostConfig": {"Memory": 1342177280u64}})),
            (200, json!({"memory_stats": {"usage": 895324160u64, "stats": {"inactive_file": 15949824u64}}})),
        ]);
        let memory = memory_at(&socket, "shnas-pdf-engine").unwrap();
        assert_eq!((memory.limit, memory.usage), (1342177280, Some(879374336)));
        let seen = worker.join().unwrap();
        assert!(seen[0].starts_with("GET /containers/shnas-pdf-engine/json HTTP/1.0\r\n"));
        assert!(seen[1].starts_with("GET /containers/shnas-pdf-engine/stats?stream=false&one-shot=true HTTP/1.0\r\n"));
    }

    #[test]
    fn a_stopped_container_has_a_limit_but_no_usage() {
        let (_directory, socket, worker) = engine(vec![(200, json!({"HostConfig": {"Memory": 0}})), (200, json!({"memory_stats": {}}))]);
        let memory = memory_at(&socket, "shnas-office").unwrap();
        assert_eq!((memory.limit, memory.usage), (0, None));
        worker.join().unwrap();
    }

    #[test]
    fn changes_the_limit_and_reports_refusals() {
        let (_directory, socket, worker) = engine(vec![(200, json!({"Warnings": null})), (404, json!({"message": "No such container: x"}))]);
        set_memory_at(&socket, "x", 2048).unwrap();
        assert_eq!(memory_at(&socket, "x").err().unwrap().to_string(), "docker-request-failed:404:No such container: x");
        assert!(worker.join().unwrap()[0].ends_with(r#"{"Memory":2048,"MemorySwap":4096}"#));
    }

    #[test]
    fn a_container_name_cannot_change_the_request() {
        for name in ["", "a/../b", "a?x=1", "a b", "a\r\nX: y"] { assert!(container_path(name, "json").is_err(), "{name:?}"); }
    }
}
