//! The only shNAS process that can reach Docker.
//!
//! Whoever controls the Docker socket controls the whole machine, so the maintenance service,
//! which reads every file, holds the backup keys and talks to the internet, does not get it.
//! It asks this helper instead. The helper has no files, no keys and no network, and it knows
//! four things: show, stop and start the services of this NAS that write files, and read or
//! change the memory limit of the two document engines. Containers are named by role only.
use crate::{components, docker_api, resource_limits};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

pub const WRITERS: [&str; 9] =
    ["web", "webdav", "samba", "nfs", "sftp", "worker", "media-worker", "archive-dedup-worker", "catalog-worker"];
const MAX_MESSAGE: u64 = 64 * 1024;
const MAX_CALLERS: usize = 8;
/// Stopping waits until a service has ended by itself; Docker gives each one ten seconds.
const PATIENCE: Duration = Duration::from_secs(90);

/// One service of this NAS that writes files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Writer {
    pub id: String,
    pub running: bool,
}

fn valid_project(value: &str) -> bool {
    value.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && value.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
}

/// Exactly one container per writer and none besides. Only a service this NAS chose to leave out
/// may be missing. Anything else is not the NAS we know.
fn writers_in(rows: &[docker_api::Container], left_out: impl Fn(&str) -> bool) -> Result<BTreeMap<String, Writer>> {
    let mut found = BTreeMap::new();
    for row in rows {
        if !WRITERS.contains(&row.service.as_str()) {
            bail!("maintenance-writer-inventory:unexpected")
        }
        if found.insert(row.service.clone(), Writer { id: row.id.clone(), running: row.running }).is_some() {
            bail!("maintenance-writer-inventory:{}", row.service)
        }
    }
    if let Some(missing) = WRITERS.iter().find(|service| !found.contains_key(**service) && !left_out(service)) {
        bail!("maintenance-writer-inventory:{missing}")
    }
    Ok(found)
}

struct Engine {
    host: String,
    project: String,
}
impl Engine {
    fn writers(&self) -> Result<BTreeMap<String, Writer>> {
        writers_in(&docker_api::writers(&self.host, &self.project)?, components::left_out)
    }

    fn answer(&self, asked: &Value) -> Result<Value> {
        let service = || asked["service"].as_str().context("docker-helper-invalid-request");
        match asked["do"].as_str().unwrap_or_default() {
            "writers" => Ok(json!(
                self.writers()?
                    .into_iter()
                    .map(|(service, writer)| (service, json!({"id": writer.id, "running": writer.running})))
                    .collect::<serde_json::Map<_, _>>()
            )),
            action @ ("start" | "stop") => {
                let wanted = asked["services"]
                    .as_array()
                    .filter(|list| !list.is_empty())
                    .context("docker-helper-invalid-request")?;
                let known = self.writers()?;
                let ids = wanted
                    .iter()
                    .map(|name| {
                        name.as_str()
                            .and_then(|name| known.get(name))
                            .map(|writer| writer.id.clone())
                            .context("docker-helper-invalid-request")
                    })
                    .collect::<Result<Vec<_>>>()?;
                // Together, like `docker stop a b c`: one after another could take over a minute.
                std::thread::scope(|scope| {
                    ids.iter()
                        .map(|id| scope.spawn(move || docker_api::switch(&self.host, id, action == "start")))
                        .collect::<Vec<_>>()
                        .into_iter()
                        .map(|worker| worker.join().unwrap_or_else(|_| bail!("docker-helper-failed")))
                        .collect::<Result<Vec<_>>>()
                })?;
                Ok(json!({}))
            }
            "memory" => {
                let memory = docker_api::memory(&self.host, &resource_limits::container(service()?)?)?;
                Ok(json!({"limit": memory.limit, "usage": memory.usage}))
            }
            "set-memory" => {
                let (service, bytes) = (service()?, asked["bytes"].as_u64().context("docker-helper-invalid-request")?);
                let container = resource_limits::container(service)?;
                if !resource_limits::allowed_limits(service).contains(&bytes) {
                    bail!("docker-helper-limit-out-of-range")
                }
                docker_api::set_memory(&self.host, &container, bytes)?;
                Ok(json!({}))
            }
            _ => bail!("docker-helper-invalid-request"),
        }
    }

    fn serve(&self, stream: UnixStream) -> Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        let mut line = Vec::new();
        BufReader::new((&stream).take(MAX_MESSAGE)).read_until(b'\n', &mut line)?;
        let reply = match serde_json::from_slice::<Value>(&line)
            .map_err(|_| anyhow::anyhow!("docker-helper-invalid-request"))
            .and_then(|asked| self.answer(&asked))
        {
            Ok(value) => json!({"ok": value}),
            Err(error) => {
                eprintln!("docker helper: {error:#}");
                json!({"error": error.to_string()})
            }
        };
        (&stream).write_all(format!("{reply}\n").as_bytes())?;
        Ok(())
    }

    fn run(&self, socket: &Path) -> Result<()> {
        // A socket left behind by a stopped helper would keep the new one from starting.
        if let Err(error) = fs::remove_file(socket) {
            if error.kind() != std::io::ErrorKind::NotFound {
                return Err(error.into());
            }
        }
        let listener = UnixListener::bind(socket).with_context(|| format!("listen on {}", socket.display()))?;
        fs::set_permissions(socket, fs::Permissions::from_mode(0o600))?;
        let callers = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for stream in listener.incoming() {
                let Ok(stream) = stream else {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                };
                if callers.fetch_add(1, Ordering::SeqCst) >= MAX_CALLERS {
                    callers.fetch_sub(1, Ordering::SeqCst);
                    continue;
                }
                let callers = &callers;
                scope.spawn(move || {
                    let _ = self.serve(stream);
                    callers.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        Ok(())
    }
}

pub fn run_cli() -> Result<()> {
    let project = std::env::var("COMPOSE_PROJECT_NAME")
        .ok()
        .filter(|value| valid_project(value))
        .context("compose-project-required")?;
    Engine { host: docker_api::host(), project }.run(&socket())
}

fn socket() -> PathBuf {
    std::env::var_os("NAS_DOCKER_HELPER")
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "/run/shnas-docker/helper.sock".into())
        .into()
}

fn ask_at(socket: &Path, message: &Value) -> Result<Value> {
    let stream = UnixStream::connect(socket).map_err(|_| anyhow::anyhow!("maintenance-orchestrator-unavailable"))?;
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    (&stream).write_all(format!("{message}\n").as_bytes())?;
    let mut line = String::new();
    BufReader::new((&stream).take(MAX_MESSAGE))
        .read_line(&mut line)
        .map_err(|_| anyhow::anyhow!("maintenance-orchestrator-unavailable"))?;
    let mut reply: Value =
        serde_json::from_str(&line).map_err(|_| anyhow::anyhow!("maintenance-orchestrator-unavailable"))?;
    if let Some(code) = reply["error"].as_str() {
        bail!("{code}")
    }
    Ok(reply["ok"].take())
}

/// What the maintenance service may ask.
pub fn writers() -> Result<BTreeMap<String, Writer>> {
    let reply = ask_at(&socket(), &json!({"do": "writers"}))?;
    reply
        .as_object()
        .context("maintenance-inventory-failed")?
        .iter()
        .map(|(service, value)| {
            Ok((
                service.clone(),
                Writer {
                    id: value["id"].as_str().context("maintenance-inventory-failed")?.into(),
                    running: value["running"].as_bool().context("maintenance-inventory-failed")?,
                },
            ))
        })
        .collect()
}
pub fn switch(services: &[&str], on: bool) -> Result<()> {
    ask_at(&socket(), &json!({"do": if on { "start" } else { "stop" }, "services": services})).map(drop)
}
pub fn memory(service: &str) -> Result<docker_api::Memory> {
    let reply = ask_at(&socket(), &json!({"do": "memory", "service": service}))?;
    Ok(docker_api::Memory {
        limit: reply["limit"].as_u64().context("docker-reply-invalid")?,
        usage: reply["usage"].as_u64(),
    })
}
pub fn set_memory(service: &str, bytes: u64) -> Result<()> {
    ask_at(&socket(), &json!({"do": "set-memory", "service": service, "bytes": bytes})).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// A Docker engine that remembers what it was asked and runs every writer of "nas". Like the
    /// real one can, its list goes on calling a stopped container running.
    fn nas() -> (tempfile::TempDir, PathBuf, Arc<Mutex<Vec<String>>>) {
        let folder = tempfile::tempdir().unwrap();
        let (docker, socket) = (folder.path().join("docker.sock"), folder.path().join("helper.sock"));
        let (listener, seen) = (UnixListener::bind(&docker).unwrap(), Arc::new(Mutex::new(Vec::new())));
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    stream.read_exact(&mut byte).unwrap();
                    head.push(byte[0]);
                }
                let head = String::from_utf8(head).unwrap();
                let length =
                    head.lines().find_map(|line| line.strip_prefix("Content-Length: ")).unwrap().parse().unwrap();
                let mut body = vec![0u8; length];
                stream.read_exact(&mut body).unwrap();
                let line = head.lines().next().unwrap().trim_end_matches(" HTTP/1.0").to_owned();
                let reply = if line.starts_with("GET /containers/json?") {
                    json!(WRITERS.iter().map(|service| json!({"Id": format!("id-{service}"), "State": "running", "Labels": {"com.docker.compose.service": service}})).collect::<Vec<_>>())
                } else if let Some(path) = line.strip_suffix("/json") {
                    let path = path.trim_start_matches("GET ");
                    let last = log
                        .lock()
                        .unwrap()
                        .iter()
                        .rev()
                        .find_map(|line: &String| line.strip_prefix(&format!("POST {path}/")).map(str::to_owned));
                    json!({"HostConfig": {"Memory": 1024}, "State": {"Status": if last.as_deref() == Some("stop") { "exited" } else { "running" }}})
                } else {
                    json!({})
                };
                log.lock().unwrap().push(format!("{line} {}", String::from_utf8(body).unwrap()).trim_end().to_owned());
                let _ = write!(stream, "HTTP/1.0 200 OK\r\n\r\n{reply}");
            }
        });
        let engine = Engine { host: format!("unix://{}", docker.display()), project: "nas".into() };
        let listen = socket.clone();
        std::thread::spawn(move || engine.run(&listen));
        for _ in 0..200 {
            if UnixStream::connect(&socket).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        (folder, socket, seen)
    }

    #[test]
    fn only_the_writers_of_this_nas_can_be_stopped_and_started() {
        let (_folder, socket, seen) = nas();
        let ask = |message: Value| ask_at(&socket, &message);
        assert_eq!(ask(json!({"do": "writers"})).unwrap()["samba"], json!({"id": "id-samba", "running": true}));
        assert!(
            seen.lock()
                .unwrap()
                .iter()
                .any(|line| line.contains("com.docker.compose.project%3Dnas")
                    && line.contains("com.shnas.writer%3Dtrue"))
        );
        seen.lock().unwrap().clear();
        for bad in [
            json!({"do": "stop", "services": ["maintenance-controller"]}),
            json!({"do": "stop", "services": ["id-web"]}),
            json!({"do": "stop", "services": ["web", "../x"]}),
            json!({"do": "stop", "services": []}),
            json!({"do": "stop"}),
            json!({"do": "run", "image": "x"}),
            json!({"do": "memory", "service": "web"}),
            json!({"do": "set-memory", "service": "web", "bytes": 1u64 << 31}),
            json!({"do": "set-memory", "service": "pdf", "bytes": 4096}),
            json!({"do": "set-memory", "service": "pdf", "bytes": 1u64 << 50}),
            json!([]),
            json!("x"),
        ] {
            assert!(ask(bad.clone()).is_err(), "{bad}");
        }
        assert!(
            seen.lock().unwrap().iter().all(|line| line.starts_with("GET ")),
            "a refused request reaches nothing: {:?}",
            seen.lock().unwrap()
        );
        seen.lock().unwrap().clear();
        let running = |service: &str| ask(json!({"do": "writers"})).unwrap()[service]["running"].as_bool().unwrap();
        ask(json!({"do": "stop", "services": ["web", "samba"]})).unwrap();
        assert_eq!((running("web"), running("samba"), running("worker")), (false, false, true));
        ask(json!({"do": "start", "services": ["samba"]})).unwrap();
        assert_eq!((running("web"), running("samba")), (false, true));
        let mut changes =
            seen.lock().unwrap().iter().filter(|line| line.starts_with("POST")).cloned().collect::<Vec<_>>();
        changes.sort();
        assert_eq!(
            changes,
            ["POST /containers/id-samba/start", "POST /containers/id-samba/stop", "POST /containers/id-web/stop"]
        );
    }

    #[test]
    fn memory_is_changed_only_for_the_document_engines() {
        let (_folder, socket, seen) = nas();
        assert_eq!(ask_at(&socket, &json!({"do": "memory", "service": "pdf"})).unwrap()["limit"], 1024);
        seen.lock().unwrap().clear();
        ask_at(&socket, &json!({"do": "set-memory", "service": "pdf", "bytes": 2u64 << 30})).unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            [r#"POST /containers/shnas-pdf-engine/update {"Memory":2147483648,"MemorySwap":4294967296}"#]
        );
        assert_eq!(fs::metadata(&socket).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn a_nas_with_missing_or_extra_writers_is_not_touched() {
        let row = |service: &str| docker_api::Container { id: service.into(), service: service.into(), running: false };
        let all = WRITERS.iter().map(|service| row(service)).collect::<Vec<_>>();
        let whole = |rows: &[docker_api::Container]| writers_in(rows, |_| false);
        assert_eq!(whole(&all).unwrap().len(), WRITERS.len());
        assert_eq!(whole(&all[1..]).unwrap_err().to_string(), "maintenance-writer-inventory:web");
        assert!(whole(&[all.clone(), vec![row("web")]].concat()).is_err());
        assert!(whole(&[all.clone(), vec![row("other")]].concat()).is_err());
        // A NAS without network drives has no container for them. Any other gap is still an error.
        let without = |name: &str| all.iter().filter(|row| row.service != name).cloned().collect::<Vec<_>>();
        assert_eq!(writers_in(&without("samba"), |name| name == "samba").unwrap().len(), WRITERS.len() - 1);
        assert!(writers_in(&without("worker"), |name| name == "samba").is_err());
        for bad in ["", "-x", "A", "a b", "a,b"] {
            assert!(!valid_project(bad), "{bad:?}");
        }
        assert_eq!(
            ask_at(Path::new("/nonexistent/helper.sock"), &json!({})).unwrap_err().to_string(),
            "maintenance-orchestrator-unavailable"
        );
    }
}
