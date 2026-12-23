//! The few Docker Engine calls shNAS needs, sent straight to the socket by the Docker helper
//! (docker_helper.rs), the only process that has it. Starting the `docker` command for each of them kept an idle NAS busy, and
//! `docker stats` needs more than a second because it waits for a second sample.
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpStream,
    os::unix::net::UnixStream,
    time::Duration,
};

const DEFAULT_HOST: &str = "unix:///var/run/docker.sock";
const MAX_REPLY: u64 = 4 * 1024 * 1024;

pub struct Memory {
    pub limit: u64,
    pub usage: Option<u64>,
}

trait Connection: Read + Write {}
impl<T: Read + Write> Connection for T {}
/// Longer than the ten seconds Docker gives a service to end by itself.
const WAIT: Option<Duration> = Some(Duration::from_secs(30));

/// Follows `DOCKER_HOST` like the `docker` command does, so an install that points it at a
/// filtering proxy, or a test that points it nowhere, never reaches the real engine.
fn connect(host: &str) -> Result<Box<dyn Connection>> {
    if let Some(path) = host.strip_prefix("unix://") {
        let stream = UnixStream::connect(path).context("docker-unavailable")?;
        stream.set_read_timeout(WAIT)?;
        stream.set_write_timeout(WAIT)?;
        return Ok(Box::new(stream));
    }
    let Some(address) = host.strip_prefix("tcp://") else { bail!("docker-host-unsupported") };
    let stream = TcpStream::connect(address.trim_end_matches('/')).context("docker-unavailable")?;
    stream.set_read_timeout(WAIT)?;
    stream.set_write_timeout(WAIT)?;
    Ok(Box::new(stream))
}
pub fn host() -> String {
    std::env::var("DOCKER_HOST").ok().filter(|value| !value.is_empty()).unwrap_or_else(|| DEFAULT_HOST.into())
}

fn request(host: &str, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
    let mut stream = connect(host)?;
    let body = body.map(Value::to_string).unwrap_or_default();
    // HTTP/1.0: the engine answers without chunks and closes the connection at the end.
    stream.write_all(format!("{method} {path} HTTP/1.0\r\nHost: docker\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes())?;
    let mut raw = Vec::new();
    stream.take(MAX_REPLY + 1).read_to_end(&mut raw)?;
    if raw.len() as u64 > MAX_REPLY {
        bail!("docker-reply-too-large")
    }
    let split = raw.windows(4).position(|part| part == b"\r\n\r\n").context("docker-reply-invalid")?;
    let status = std::str::from_utf8(&raw[..split])?
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .context("docker-reply-invalid")?;
    let value = serde_json::from_slice::<Value>(&raw[split + 4..]).unwrap_or(Value::Null);
    if !(200..300).contains(&status) {
        bail!(
            "docker-request-failed:{status}:{}",
            value["message"].as_str().unwrap_or_default().chars().take(200).collect::<String>()
        )
    }
    Ok(value)
}

fn container_path(name: &str, action: &str) -> Result<String> {
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-')) {
        bail!("docker-invalid-container")
    }
    Ok(format!("/containers/{name}/{action}"))
}

/// Memory in use the way `docker stats` shows it: without the page cache the kernel can drop.
fn used(stats: &Value) -> Option<u64> {
    let memory = &stats["memory_stats"];
    let cache = memory["stats"]["inactive_file"]
        .as_u64()
        .or_else(|| memory["stats"]["total_inactive_file"].as_u64())
        .unwrap_or(0);
    memory["usage"].as_u64().map(|usage| usage.saturating_sub(cache))
}

pub fn memory(host: &str, name: &str) -> Result<Memory> {
    let inspected = request(host, "GET", &container_path(name, "json")?, None)?;
    let limit = inspected["HostConfig"]["Memory"].as_u64().context("docker-reply-invalid")?;
    let usage = request(host, "GET", &container_path(name, "stats?stream=false&one-shot=true")?, None)
        .ok()
        .as_ref()
        .and_then(used);
    Ok(Memory { limit, usage })
}

pub fn set_memory(host: &str, name: &str, bytes: u64) -> Result<()> {
    request(
        host,
        "POST",
        &container_path(name, "update")?,
        Some(&json!({"Memory": bytes, "MemorySwap": bytes.saturating_mul(2)})),
    )?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Container {
    pub id: String,
    pub service: String,
    pub running: bool,
}

/// The containers of one Compose project that are marked as writing files. Each one is asked for
/// its state: the list may still call a container running that has just been stopped.
pub fn writers(host: &str, project: &str) -> Result<Vec<Container>> {
    let filters =
        json!({"label": [format!("com.docker.compose.project={project}"), "com.shnas.writer=true"]}).to_string();
    let query = url::form_urlencoded::byte_serialize(filters.as_bytes()).collect::<String>();
    let rows = request(host, "GET", &format!("/containers/json?all=1&filters={query}"), None)?;
    rows.as_array()
        .context("docker-reply-invalid")?
        .iter()
        .map(|row| {
            let id = row["Id"].as_str().context("docker-reply-invalid")?;
            let now = request(host, "GET", &container_path(id, "json")?, None)?;
            Ok(Container {
                id: id.into(),
                service: row["Labels"]["com.docker.compose.service"].as_str().unwrap_or_default().into(),
                // Paused and restarting services come back by themselves: only an ended one is stopped.
                running: !matches!(
                    now["State"]["Status"].as_str().context("docker-reply-invalid")?,
                    "exited" | "created" | "dead"
                ),
            })
        })
        .collect()
}

/// Starts or stops one container. Docker answers 304 when it already is what was asked for.
pub fn switch(host: &str, id: &str, on: bool) -> Result<()> {
    match request(host, "POST", &container_path(id, if on { "start" } else { "stop" })?, None) {
        Err(error) if error.to_string().starts_with("docker-request-failed:304:") => Ok(()),
        result => result.map(drop),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    /// Answers each connection with the next reply and hands back what was asked.
    fn engine(replies: Vec<(u16, Value)>) -> (tempfile::TempDir, String, std::thread::JoinHandle<Vec<String>>) {
        let directory = tempfile::tempdir().unwrap();
        let socket = directory.path().join("docker.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let worker = std::thread::spawn(move || {
            replies
                .into_iter()
                .map(|(status, value)| {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut seen = Vec::new();
                    let mut part = [0u8; 4096];
                    loop {
                        let read = stream.read(&mut part).unwrap();
                        seen.extend_from_slice(&part[..read]);
                        let text = String::from_utf8_lossy(&seen).into_owned();
                        let Some((head, body)) = text.split_once("\r\n\r\n") else { continue };
                        let length: usize = head
                            .lines()
                            .find_map(|line| line.strip_prefix("Content-Length: "))
                            .unwrap()
                            .parse()
                            .unwrap();
                        if body.len() >= length {
                            break;
                        }
                    }
                    write!(stream, "HTTP/1.0 {status} X\r\nContent-Type: application/json\r\n\r\n{value}").unwrap();
                    String::from_utf8(seen).unwrap()
                })
                .collect()
        });
        (directory, format!("unix://{}", socket.display()), worker)
    }

    #[test]
    fn reads_the_limit_and_the_memory_docker_stats_would_show() {
        let (_directory, socket, worker) = engine(vec![
            (200, json!({"HostConfig": {"Memory": 1342177280u64}})),
            (200, json!({"memory_stats": {"usage": 895324160u64, "stats": {"inactive_file": 15949824u64}}})),
        ]);
        let memory = super::memory(&socket, "shnas-pdf-engine").unwrap();
        assert_eq!((memory.limit, memory.usage), (1342177280, Some(879374336)));
        let seen = worker.join().unwrap();
        assert!(seen[0].starts_with("GET /containers/shnas-pdf-engine/json HTTP/1.0\r\n"));
        assert!(seen[1].starts_with("GET /containers/shnas-pdf-engine/stats?stream=false&one-shot=true HTTP/1.0\r\n"));
    }

    #[test]
    fn a_stopped_container_has_a_limit_but_no_usage() {
        let (_directory, socket, worker) =
            engine(vec![(200, json!({"HostConfig": {"Memory": 0}})), (200, json!({"memory_stats": {}}))]);
        let memory = super::memory(&socket, "shnas-office").unwrap();
        assert_eq!((memory.limit, memory.usage), (0, None));
        worker.join().unwrap();
    }

    #[test]
    fn changes_the_limit_and_reports_refusals() {
        let (_directory, socket, worker) =
            engine(vec![(200, json!({"Warnings": null})), (404, json!({"message": "No such container: x"}))]);
        set_memory(&socket, "x", 2048).unwrap();
        assert_eq!(memory(&socket, "x").err().unwrap().to_string(), "docker-request-failed:404:No such container: x");
        assert!(worker.join().unwrap()[0].ends_with(r#"{"Memory":2048,"MemorySwap":4096}"#));
    }

    #[test]
    fn a_container_name_cannot_change_the_request() {
        for name in ["", "a/../b", "a?x=1", "a b", "a\r\nX: y"] {
            assert!(container_path(name, "json").is_err(), "{name:?}");
        }
    }

    #[test]
    fn docker_host_decides_which_engine_is_asked() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("tcp://{}", listener.local_addr().unwrap());
        let worker = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut seen = Vec::new();
            let mut byte = [0u8; 1];
            while !seen.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                seen.push(byte[0]);
            }
            write!(stream, "HTTP/1.0 200 OK\r\n\r\n{{\"ok\":true}}").unwrap();
            String::from_utf8(seen).unwrap()
        });
        assert_eq!(request(&address, "GET", "/info", None).unwrap()["ok"], true);
        assert!(worker.join().unwrap().starts_with("GET /info HTTP/1.0\r\n"));
        assert_eq!(
            request("unix:///nonexistent/docker.sock", "GET", "/info", None).unwrap_err().to_string(),
            "docker-unavailable"
        );
        assert_eq!(
            request("ssh://somewhere", "GET", "/info", None).unwrap_err().to_string(),
            "docker-host-unsupported"
        );
    }
}
