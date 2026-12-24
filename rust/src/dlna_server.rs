//! The media server for televisions and players at home (UPnP AV 1.0, as DLNA describes it).
//!
//! It runs in a container of its own that has the folders, read only, and one file that names them: no
//! database, no keys. A television looks for servers by calling into the network (SSDP), reads what this
//! one is, asks for the content of folders and fetches files. None of them signs in, so only addresses of
//! a home network are answered, and nothing is open until an administrator shows a folder.
use crate::{
    dlna::{self, Access},
    dlna_library::{Asked, Library, Media, Refused},
    nfs, nfs_server,
};
use anyhow::{Context, Result};
use axum::{
    Router,
    body::{Body, Bytes, to_bytes},
    extract::{Extension, Path as AxumPath, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{any, get, post},
};
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use ipnet::IpNet;
use quick_xml::{Reader, escape::escape, events::Event};
use std::{
    collections::HashMap,
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4},
    os::unix::fs::MetadataExt,
    path::PathBuf,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncSeekExt},
    net::{TcpListener, TcpStream, UdpSocket},
    sync::{OwnedSemaphorePermit, Semaphore},
    task::{JoinHandle, JoinSet},
    time::{sleep, timeout},
};

const PORT: u16 = 8200;
const CALLS: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);
const CALLS_PORT: u16 = 1900;
/// Televisions forget a server they have not heard of for this long, in seconds.
const REMEMBERED: u64 = 1800;
const ANNOUNCED_EVERY: Duration = Duration::from_secs(300);
/// Files that are read at the same time, by all and by one device. A paused television keeps one of them.
const STREAMS: [usize; 2] = [64, 16];
const CONNECTIONS: [usize; 2] = [256, 32];
/// Until a question has arrived, and until a quiet connection is closed.
const PATIENCE: Duration = Duration::from_secs(30);
/// A film that is paused for longer goes on with a new question for the rest of it.
const PAUSED: Duration = Duration::from_secs(20 * 60);
/// Any other answer has to be taken by then.
const TAKEN: Duration = Duration::from_secs(60);
/// Questions about one shown folder that wait for its disk at the same time, and for how long another one
/// waits for its turn. A disk that hangs would otherwise take every thread, also from the other folders.
const AT_WORK: usize = 4;
const TURN: Duration = Duration::from_secs(5);
const PIECE: usize = 256 * 1024;
const QUESTION_MAX: usize = 64 * 1024;
const MEDIA_SERVER: &str = "urn:schemas-upnp-org:device:MediaServer:1";
const CONTENT: &str = "urn:schemas-upnp-org:service:ContentDirectory:1";
const CONNECTION: &str = "urn:schemas-upnp-org:service:ConnectionManager:1";
const SERVER: &str = concat!("Linux UPnP/1.0 shNAS/", env!("CARGO_PKG_VERSION"));

struct Tv {
    data: PathBuf,
    access: RwLock<Arc<Access>>,
    library: Library,
    streams: Seats,
    /// By the key of the folder.
    at_work: Mutex<HashMap<String, Arc<Semaphore>>>,
    /// What `NAS_DLNA_PAUSED` says in tests.
    paused: Duration,
}
impl Tv {
    fn shows(&self, key: &str) -> bool {
        self.access().folders.iter().any(|folder| folder.key == key)
    }
    /// Does something that may wait for the disk of the folder an object is in. None when others wait
    /// there already and nothing moves.
    async fn work<T: Send + 'static>(
        self: &Arc<Self>,
        id: &str,
        what: impl FnOnce(&Tv) -> T + Send + 'static,
    ) -> Option<T> {
        let key = id.split('.').next().unwrap_or("");
        let mut permit = None::<OwnedSemaphorePermit>;
        if self.shows(key) {
            let turns = Arc::clone(
                self.at_work.lock().unwrap().entry(key.into()).or_insert_with(|| Arc::new(Semaphore::new(AT_WORK))),
            );
            permit = Some(timeout(TURN, turns.acquire_owned()).await.ok()?.ok()?)
        }
        let tv = Arc::clone(self);
        let done = tokio::task::spawn_blocking(move || {
            // Kept until it is done, also when the television has gone away meanwhile.
            let _permit = permit;
            what(&tv)
        });
        done.await.ok()
    }
    fn access(&self) -> Arc<Access> {
        Arc::clone(&self.access.read().unwrap())
    }
}

/// Places for everybody, and how many of them one device may take.
#[derive(Clone, Default)]
struct Seats(Arc<Mutex<HashMap<IpAddr, usize>>>);
struct Seat(Seats, IpAddr);
impl Seats {
    fn take(&self, who: IpAddr, [all, each]: [usize; 2]) -> Option<Seat> {
        let mut taken = self.0.lock().unwrap();
        if taken.values().sum::<usize>() >= all || taken.get(&who).is_some_and(|mine| *mine >= each) {
            return None;
        }
        *taken.entry(who).or_default() += 1;
        Some(Seat(self.clone(), who))
    }
}
impl Drop for Seat {
    fn drop(&mut self) {
        let mut taken = self.0.0.lock().unwrap();
        if let Some(mine) = taken.get_mut(&self.1) {
            *mine -= 1;
            if *mine == 0 {
                taken.remove(&self.1);
            }
        }
    }
}

/// A connection, and what is on its way over it: the folder a file is from, none for other answers, and
/// when a piece of it left last.
#[derive(Clone)]
struct Line {
    peer: IpAddr,
    playing: Arc<Mutex<Option<(Option<String>, Instant)>>>,
}
impl Line {
    fn note(&self, what: Option<Option<String>>) {
        *self.playing.lock().unwrap() = what.map(|key| (key, Instant::now()))
    }
    /// Whether what is on its way has to end: its folder is no longer shown, or nobody has read on for
    /// long. It waits for the television to do that, so it cannot notice this itself.
    fn over(&self, tv: &Tv) -> bool {
        match &*self.playing.lock().unwrap() {
            Some((Some(key), moved)) => !tv.shows(key) || moved.elapsed() > tv.paused,
            Some((None, ready)) => ready.elapsed() > TAKEN.min(tv.paused),
            None => false,
        }
    }
}

fn uuid(access: &Access) -> String {
    let id = format!("{:0<32}", access.id);
    format!("uuid:{}-{}-{}-{}-{}", &id[..8], &id[8..12], &id[12..16], &id[16..20], &id[20..])
}
fn name() -> String {
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    if host.trim().is_empty() { "shNAS".into() } else { format!("shNAS ({})", host.trim()) }
}

fn xml(status: StatusCode, text: String) -> Response {
    (status, [(header::CONTENT_TYPE, "text/xml; charset=\"utf-8\"")], text).into_response()
}

/// Only the home network, and only under an address. A web page that points a name of its own at this
/// server would otherwise read it with the browser of somebody at home.
async fn door(request: Request, next: Next) -> Response {
    let host = request.headers().get(header::HOST).and_then(|host| host.to_str().ok());
    let address = host.is_none_or(|host| host.parse::<SocketAddr>().is_ok() || host.parse::<IpAddr>().is_ok());
    if !address {
        return StatusCode::FORBIDDEN.into_response();
    }
    let line = request.extensions().get::<Line>().cloned();
    let note = |what| {
        if let Some(line) = &line {
            line.note(what)
        }
    };
    note(None);
    let (parts, body) = request.into_parts();
    let body = match timeout(PATIENCE, to_bytes(body, QUESTION_MAX)).await {
        Ok(Ok(body)) => body,
        Ok(Err(_)) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
        Err(_) => return StatusCode::REQUEST_TIMEOUT.into_response(),
    };
    let mut response = next.run(Request::from_parts(parts, body.into())).await;
    // A file is noted by itself, with its first piece.
    note(Some(None));
    response.headers_mut().insert(header::SERVER, HeaderValue::from_static(SERVER));
    response.headers_mut().insert("ext", HeaderValue::from_static(""));
    response.headers_mut().insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    response
}

async fn device(State(tv): State<Arc<Tv>>) -> Response {
    let service = |kind: &str, short: &str, id: &str| {
        format!(
            "<service><serviceType>{kind}</serviceType><serviceId>urn:upnp-org:serviceId:{id}</serviceId><SCPDURL>/{short}.xml</SCPDURL><controlURL>/control/{short}</controlURL><eventSubURL>/events/{short}</eventSubURL></service>"
        )
    };
    let access = tv.access();
    xml(
        StatusCode::OK,
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?><root xmlns="urn:schemas-upnp-org:device-1-0"><specVersion><major>1</major><minor>0</minor></specVersion><device><deviceType>{MEDIA_SERVER}</deviceType><friendlyName>{}</friendlyName><manufacturer>shNAS</manufacturer><modelName>shNAS</modelName><modelNumber>{}</modelNumber><UDN>{}</UDN><dlna:X_DLNADOC xmlns:dlna="urn:schemas-dlna-org:device-1-0">DMS-1.50</dlna:X_DLNADOC><sec:ProductCap xmlns:sec="http://www.sec.co.kr/dlna">smi,getMediaInfo.sec,getCaptionInfo.sec</sec:ProductCap><serviceList>{}{}</serviceList></device></root>"#,
            escape(name().as_str()),
            env!("CARGO_PKG_VERSION"),
            uuid(&access),
            service(CONTENT, "content", "ContentDirectory"),
            service(CONNECTION, "connection", "ConnectionManager"),
        ),
    )
}

/// What is asked in a SOAP message: the name of the action and its arguments.
fn question(raw: &[u8]) -> Option<(String, HashMap<String, String>)> {
    let mut reader = Reader::from_reader(raw);
    let local = |name: &[u8]| String::from_utf8(name.to_vec()).ok();
    let (mut depth, mut action, mut arguments, mut open) = (0, None, HashMap::new(), None::<String>);
    loop {
        match reader.read_event().ok()? {
            Event::Start(tag) => {
                depth += 1;
                match depth {
                    3 if action.is_none() => action = Some(local(tag.local_name().as_ref())?),
                    4 if arguments.len() < 16 => {
                        let name = local(tag.local_name().as_ref())?;
                        arguments.insert(name.clone(), String::new());
                        open = Some(name)
                    }
                    0..=4 => {}
                    _ => return None,
                }
            }
            Event::Empty(tag) if depth == 2 && action.is_none() => action = Some(local(tag.local_name().as_ref())?),
            Event::End(_) => {
                depth -= 1;
                open = None
            }
            Event::Text(text) => {
                if let Some(value) = open.as_ref().and_then(|name| arguments.get_mut(name)) {
                    value.push_str(&text.decode().ok()?)
                }
            }
            Event::GeneralRef(name) => {
                let value = open.as_ref().and_then(|name| arguments.get_mut(name))?;
                match name.resolve_char_ref().ok()? {
                    Some(letter) => value.push(letter),
                    None => value.push_str(quick_xml::escape::resolve_predefined_entity(&name.decode().ok()?)?),
                }
            }
            Event::CData(text) => {
                if let Some(value) = open.as_ref().and_then(|name| arguments.get_mut(name)) {
                    value.push_str(&text.decode().ok()?)
                }
            }
            Event::DocType(_) => return None,
            Event::Eof => return Some((action?, arguments)),
            _ => {}
        }
    }
}
fn answer(service: &str, action: &str, values: &[(&str, &str)]) -> Response {
    let values: String = values.iter().map(|(name, value)| format!("<{name}>{}</{name}>", escape(*value))).collect();
    xml(
        StatusCode::OK,
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?><s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" s:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><s:Body><u:{action}Response xmlns:u="{service}">{values}</u:{action}Response></s:Body></s:Envelope>"#
        ),
    )
}
fn refuse(code: u16, why: &str) -> Response {
    xml(
        StatusCode::INTERNAL_SERVER_ERROR,
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?><s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" s:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><s:Body><s:Fault><faultcode>s:Client</faultcode><faultstring>UPnPError</faultstring><detail><UPnPError xmlns="urn:schemas-upnp-org:control-1-0"><errorCode>{code}</errorCode><errorDescription>{why}</errorDescription></UPnPError></detail></s:Fault></s:Body></s:Envelope>"#
        ),
    )
}
fn samsung(headers: &HeaderMap) -> bool {
    let agent = headers.get(header::USER_AGENT).and_then(|agent| agent.to_str().ok()).unwrap_or("");
    agent.contains("SEC_HHP") || agent.contains("Samsung")
}

async fn content(State(tv): State<Arc<Tv>>, headers: HeaderMap, body: Bytes) -> Response {
    let Some((action, arguments)) = question(&body) else { return refuse(402, "Invalid Args") };
    match action.as_str() {
        "GetSearchCapabilities" => answer(CONTENT, &action, &[("SearchCaps", "")]),
        "GetSortCapabilities" => answer(CONTENT, &action, &[("SortCaps", "dc:title,dc:date")]),
        "GetSystemUpdateID" => answer(CONTENT, &action, &[("Id", &update())]),
        "Browse" => {
            let here = headers.get(header::HOST).and_then(|host| host.to_str().ok()).unwrap_or("");
            let (here, samsung) = (format!("http://{here}"), samsung(&headers));
            let id = arguments.get("ObjectID").map_or("", |id| id.trim()).to_owned();
            let found = tv.work(&id, move |tv| {
                let get = |name: &str| arguments.get(name).map_or("", |value| value.trim());
                let children = match get("BrowseFlag") {
                    "BrowseDirectChildren" => true,
                    "BrowseMetadata" => false,
                    _ => return None,
                };
                let asked = Asked {
                    id: get("ObjectID"),
                    children,
                    start: get("StartingIndex").parse().unwrap_or(0),
                    count: get("RequestedCount").parse().unwrap_or(0),
                    sort: get("SortCriteria").split(',').next().unwrap_or(""),
                    here: &here,
                    samsung,
                };
                Some(tv.library.browse(&tv.access(), &tv.data, &asked))
            });
            match found.await {
                Some(Some(Ok((result, returned, total)))) => answer(
                    CONTENT,
                    &action,
                    &[
                        ("Result", &result),
                        ("NumberReturned", &returned.to_string()),
                        ("TotalMatches", &total.to_string()),
                        ("UpdateID", &update()),
                    ],
                ),
                Some(Some(Err(Refused::NoSuchObject))) => refuse(701, "No such object"),
                Some(None) => refuse(402, "Invalid Args"),
                _ => refuse(720, "Cannot process the request"),
            }
        }
        _ => refuse(401, "Invalid Action"),
    }
}
/// Televisions that keep what they have seen ask for this number, and look again when it is another one.
fn update() -> String {
    (crate::auth::now() / 60 % i64::from(u32::MAX)).to_string()
}

async fn connection(body: Bytes) -> Response {
    let Some((action, _)) = question(&body) else { return refuse(402, "Invalid Args") };
    match action.as_str() {
        "GetProtocolInfo" => {
            let kinds = "video/mp4 video/x-matroska video/webm video/x-msvideo video/quicktime video/mpeg video/vnd.dlna.mpeg-tts video/x-ms-wmv video/x-flv video/3gpp audio/mpeg audio/flac audio/mp4 audio/aac audio/wav audio/ogg audio/x-ms-wma image/jpeg image/png image/gif image/webp image/bmp";
            let source = kinds.split(' ').map(|kind| format!("http-get:*:{kind}:*")).collect::<Vec<_>>().join(",");
            answer(CONNECTION, &action, &[("Source", &source), ("Sink", "")])
        }
        "GetCurrentConnectionIDs" => answer(CONNECTION, &action, &[("ConnectionIDs", "0")]),
        "GetCurrentConnectionInfo" => answer(
            CONNECTION,
            &action,
            &[
                ("RcsID", "-1"),
                ("AVTransportID", "-1"),
                ("ProtocolInfo", ""),
                ("PeerConnectionManager", ""),
                ("PeerConnectionID", "-1"),
                ("Direction", "Output"),
                ("Status", "OK"),
            ],
        ),
        _ => refuse(401, "Invalid Action"),
    }
}

/// Some televisions insist on a subscription. They get one, but nothing is ever sent to the address they
/// name: that way others have made such servers attack a third one (CVE-2020-12695).
async fn events(State(tv): State<Arc<Tv>>, method: Method) -> Response {
    match method.as_str() {
        "SUBSCRIBE" => ([("sid", uuid(&tv.access())), ("timeout", "Second-1800".into())], "").into_response(),
        "UNSUBSCRIBE" => StatusCode::OK.into_response(),
        _ => StatusCode::METHOD_NOT_ALLOWED.into_response(),
    }
}

/// The part that is asked for: first byte and length. None when it lies outside the file.
fn part(asked: Option<&str>, size: u64) -> Option<(u64, u64, bool)> {
    let whole = Some((0, size, false));
    let Some((first, last)) =
        asked.and_then(|text| text.trim().strip_prefix("bytes=")).and_then(|text| text.split_once('-'))
    else {
        return whole;
    };
    let (first, last) = match (first.trim().parse::<u64>(), last.trim().parse::<u64>()) {
        (Ok(first), Ok(last)) if first <= last => (first, last.min(size.saturating_sub(1))),
        (Ok(first), Err(_)) if last.trim().is_empty() => (first, size.saturating_sub(1)),
        (Err(_), Ok(count)) if first.trim().is_empty() && count > 0 => {
            (size.saturating_sub(count), size.saturating_sub(1))
        }
        // More than one part, or nonsense: the whole file is a correct answer.
        _ => return whole,
    };
    (first < size).then(|| (first, last - first + 1, true))
}

async fn media(
    State(tv): State<Arc<Tv>>,
    Extension(line): Extension<Line>,
    AxumPath(address): AxumPath<String>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let wanted = address.clone();
    let found = tv.work(&address, move |tv| tv.library.media(&tv.access(), &tv.data, &wanted)).await;
    let Media { file, size, kind, mime, caption } = match found {
        Some(Ok(media)) => media,
        Some(Err(Refused::NoSuchObject)) => return StatusCode::NOT_FOUND.into_response(),
        None => return (StatusCode::SERVICE_UNAVAILABLE, [(header::RETRY_AFTER, "5")]).into_response(),
        _ => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    let Some((first, length, partial)) = part(headers.get(header::RANGE).and_then(|range| range.to_str().ok()), size)
    else {
        return (StatusCode::RANGE_NOT_SATISFIABLE, [(header::CONTENT_RANGE, format!("bytes */{size}"))])
            .into_response();
    };
    let mime = if samsung(&headers) && mime == "video/x-matroska" { "video/x-mkv" } else { mime };
    let mode = headers.get("transfermode.dlna.org").and_then(|mode| mode.to_str().ok());
    let mode = mode.filter(|mode| ["Streaming", "Interactive", "Background"].contains(mode));
    let usual = if kind.features().contains("01700000") { "Streaming" } else { "Interactive" };
    let mut response = Response::builder()
        .status(if partial { StatusCode::PARTIAL_CONTENT } else { StatusCode::OK })
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, length)
        .header(header::ACCEPT_RANGES, "bytes")
        .header("contentfeatures.dlna.org", kind.features())
        .header("transfermode.dlna.org", mode.unwrap_or(usual));
    if partial {
        response = response.header(header::CONTENT_RANGE, format!("bytes {first}-{}/{size}", first + length - 1));
    }
    if let (Some(caption), Some(host)) = (caption, headers.get(header::HOST).and_then(|host| host.to_str().ok())) {
        response = response.header("captioninfo.sec", format!("http://{host}/media/{caption}"));
    }
    if method == Method::HEAD {
        return response.body(Body::empty()).unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }
    let Some(seat) = tv.streams.take(line.peer, STREAMS) else {
        return (StatusCode::SERVICE_UNAVAILABLE, [(header::RETRY_AFTER, "5")]).into_response();
    };
    let key = address.split('.').next().unwrap_or("").to_owned();
    let stream = async_stream::stream! {
        let _seat = seat;
        let mut file = tokio::fs::File::from_std(file);
        file.set_max_buf_size(PIECE);
        if let Err(error) = file.seek(io::SeekFrom::Start(first)).await {
            yield Err(error);
            return;
        }
        let mut left = length;
        while left > 0 {
            // A film takes hours. A folder that is hidden in the meantime is not shown to its end.
            if !tv.shows(&key) {
                yield Err(io::Error::other("no longer shown"));
                return;
            }
            line.note(Some(Some(key.clone())));
            let mut piece = bytes::BytesMut::with_capacity(PIECE.min(left as usize));
            match (&mut file).take(left.min(PIECE as u64)).read_buf(&mut piece).await {
                Ok(0) => {
                    yield Err(io::ErrorKind::UnexpectedEof.into());
                    return;
                }
                Ok(count) => {
                    left -= count as u64;
                    yield Ok(piece.freeze())
                }
                Err(error) => {
                    yield Err(error);
                    return;
                }
            }
        }
    };
    response.body(Body::from_stream(stream)).unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn router(tv: Arc<Tv>) -> Router {
    let fixed = |text: &'static str| get(move || async move { xml(StatusCode::OK, text.into()) });
    Router::new()
        .route("/device.xml", get(device))
        .route("/content.xml", fixed(include_str!("dlna_content.xml")))
        .route("/connection.xml", fixed(include_str!("dlna_connection.xml")))
        .route("/control/content", post(content))
        .route("/control/connection", post(connection))
        .route("/events/{service}", any(events))
        .route("/media/{address}", get(media))
        .layer(middleware::from_fn(door))
        .with_state(tv)
}

/// Calls into the home network that this server is there, and answers those who call for one.
struct Beacon {
    port: u16,
    uuid: String,
    /// Another program keeps the calls of the televisions to itself.
    deaf: AtomicBool,
    /// One voice for each network this machine is in.
    voices: Vec<(Ipv4Addr, IpNet, UdpSocket)>,
}
fn socket(address: SocketAddrV4, shared: bool) -> io::Result<socket2::Socket> {
    let socket = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::DGRAM, Some(socket2::Protocol::UDP))?;
    // Another media server on this machine listens on the same port.
    socket.set_reuse_address(shared)?;
    socket.set_nonblocking(true)?;
    socket.bind(&SocketAddr::V4(address).into())?;
    Ok(socket)
}
fn networks() -> Vec<(Ipv4Addr, IpNet)> {
    let mut all: Vec<_> = nfs_server::home_addresses()
        .filter_map(|(ip, net)| if let IpAddr::V4(ip) = ip { Some((ip, net)) } else { None })
        .collect();
    all.sort_by_key(|one| one.0);
    all
}
impl Beacon {
    fn new(port: u16, uuid: String, networks: &[(Ipv4Addr, IpNet)]) -> Self {
        let voice = |ip: Ipv4Addr| {
            let voice = socket(SocketAddrV4::new(ip, 0), false)?;
            voice.set_multicast_if_v4(&ip)?;
            voice.set_multicast_ttl_v4(2)?;
            UdpSocket::from_std(voice.into())
        };
        // A network that goes away at this moment does not keep the others from it.
        let voices = networks.iter().filter_map(|(ip, net)| Some((*ip, *net, voice(*ip).ok()?))).collect();
        Self { port, uuid, deaf: AtomicBool::new(false), voices }
    }
    fn ears(&self) -> io::Result<UdpSocket> {
        let ears = socket(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, CALLS_PORT), true)?;
        for (ip, ..) in &self.voices {
            // Some networks have no multicast, such as many VPNs, and a second address of the same one has
            // joined with the first.
            let _ = ears.join_multicast_v4(&CALLS, ip);
        }
        UdpSocket::from_std(ears.into())
    }
    /// What this server is, and the name under which it is each of them.
    fn roles(&self) -> [(String, String); 5] {
        let named = |role: &str| (role.to_owned(), format!("{}::{role}", self.uuid));
        [
            named("upnp:rootdevice"),
            (self.uuid.clone(), self.uuid.clone()),
            named(MEDIA_SERVER),
            named(CONTENT),
            named(CONNECTION),
        ]
    }
    async fn announce(&self, here: bool) {
        self.announce_in(here, |_| true).await
    }
    async fn announce_in(&self, here: bool, there: impl Fn(&Ipv4Addr) -> bool) {
        for (ip, _, voice) in self.voices.iter().filter(|(ip, ..)| there(ip)) {
            for (role, name) in self.roles() {
                let more = if here {
                    format!(
                        "CACHE-CONTROL: max-age={REMEMBERED}\r\nLOCATION: http://{ip}:{}/device.xml\r\nSERVER: {SERVER}\r\nNTS: ssdp:alive\r\n",
                        self.port
                    )
                } else {
                    "NTS: ssdp:byebye\r\n".into()
                };
                let text = format!(
                    "NOTIFY * HTTP/1.1\r\nHOST: {CALLS}:{CALLS_PORT}\r\n{more}NT: {role}\r\nUSN: {name}\r\n\r\n"
                );
                let _ = voice.send_to(text.as_bytes(), (CALLS, CALLS_PORT)).await;
            }
        }
    }
    /// The answers to a call, and from where. Only somebody in the same network gets one, so that nobody
    /// far away can have this server send letters to somebody else.
    fn heard(&self, raw: &[u8], from: SocketAddr) -> Option<(&UdpSocket, Vec<String>)> {
        let text = std::str::from_utf8(raw).ok()?;
        let mut lines = text.split("\r\n");
        if !lines.next()?.starts_with("M-SEARCH * HTTP/1.") {
            return None;
        }
        let fields: HashMap<String, &str> = lines
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.to_ascii_uppercase(), value.trim()))
            .collect();
        if fields.get("MAN")?.trim_matches('"') != "ssdp:discover" {
            return None;
        }
        let wanted = *fields.get("ST")?;
        let (ip, _, voice) = self.voices.iter().find(|(_, net, _)| net.contains(&from.ip()))?;
        let answers = self.roles().into_iter().filter(|(role, _)| wanted == "ssdp:all" || wanted == role).map(|(role, name)| {
            format!(
                "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age={REMEMBERED}\r\nEXT:\r\nLOCATION: http://{ip}:{}/device.xml\r\nSERVER: {SERVER}\r\nST: {role}\r\nUSN: {name}\r\nCONTENT-LENGTH: 0\r\n\r\n",
                self.port
            )
        });
        Some((voice, answers.collect()))
    }
    async fn listen(&self) -> io::Result<()> {
        let ears = self.ears()?;
        self.deaf.store(false, Ordering::Relaxed);
        let (mut buffer, mut second, mut answered) = ([0; 2048], Instant::now(), 0);
        loop {
            let (length, from) = ears.recv_from(&mut buffer).await?;
            if second.elapsed() >= Duration::from_secs(1) {
                (second, answered) = (Instant::now(), 0)
            }
            if answered < 100
                && let Some((voice, answers)) = self.heard(&buffer[..length], from)
            {
                answered += answers.len();
                for answer in answers {
                    let _ = voice.send_to(answer.as_bytes(), from).await;
                }
            }
        }
    }
}

/// Takes connections until this task is ended, and them with it.
async fn serve(listener: TcpListener, tv: Arc<Tv>) {
    let (seats, router, mut lines) = (Seats::default(), router(Arc::clone(&tv)), JoinSet::new());
    loop {
        let arrived = tokio::select! {
            Some(_) = lines.join_next(), if !lines.is_empty() => continue,
            arrived = listener.accept() => arrived,
        };
        let Ok((stream, peer)) = arrived else {
            // Out of descriptors, for example. Trying again at once would only burn time.
            sleep(Duration::from_millis(100)).await;
            continue;
        };
        if nfs::private(peer.ip())
            && let Some(seat) = seats.take(peer.ip(), CONNECTIONS)
        {
            let line = Line { peer: peer.ip(), playing: Arc::default() };
            lines.spawn(converse(stream, line, router.clone(), Arc::clone(&tv), seat));
        }
    }
}
async fn converse(stream: TcpStream, line: Line, router: Router, tv: Arc<Tv>, _seat: Seat) {
    let _ = stream.set_nodelay(true);
    // A television that was unplugged says nothing. Its connection ends after about a minute and a half.
    let asked = socket2::TcpKeepalive::new().with_time(Duration::from_secs(60)).with_interval(Duration::from_secs(10));
    let _ = socket2::SockRef::from(&stream).set_tcp_keepalive(&asked.with_retries(3));
    let service = TowerToHyperService::new(router.layer(Extension(line.clone())));
    let mut talk = hyper::server::conn::http1::Builder::new();
    let talk = talk.timer(TokioTimer::new()).header_read_timeout(PATIENCE);
    let mut talk = std::pin::pin!(talk.serve_connection(TokioIo::new(stream), service));
    let mut second = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            _ = &mut talk => return,
            _ = second.tick() => if line.over(&tv) { return },
        }
    }
}

struct Running {
    beacon: Arc<Beacon>,
    networks: Vec<(Ipv4Addr, IpNet)>,
    announced: Instant,
    serving: JoinHandle<()>,
    listening: JoinHandle<()>,
}
fn listen(beacon: Arc<Beacon>) -> JoinHandle<()> {
    tokio::spawn(async move {
        while let Err(error) = beacon.listen().await {
            // Televisions still hear the announcements, only later than their own call.
            if !beacon.deaf.swap(true, Ordering::Relaxed) {
                eprintln!("dlna: calls are not heard: {error}")
            }
            sleep(Duration::from_secs(5)).await
        }
    })
}
async fn finish(task: &mut JoinHandle<()>) {
    task.abort();
    let _ = task.await;
}
impl Running {
    async fn start(tv: &Arc<Tv>, port: u16) -> std::result::Result<Self, &'static str> {
        let problem = |error: io::Error| {
            if error.kind() == io::ErrorKind::AddrInUse {
                return "port-in-use";
            }
            eprintln!("dlna: {error}");
            "port-unavailable"
        };
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).await.map_err(problem)?;
        let networks = networks();
        let beacon = Arc::new(Beacon::new(port, uuid(&tv.access()), &networks));
        let serving = tokio::spawn(serve(listener, Arc::clone(tv)));
        let listening = listen(Arc::clone(&beacon));
        // Whoever remembers it from before looks again.
        beacon.announce(false).await;
        beacon.announce(true).await;
        Ok(Self { beacon, networks, announced: Instant::now(), serving, listening })
    }
    /// A network came or went, a VPN for example. What is being played goes on.
    async fn moved(&mut self, networks: Vec<(Ipv4Addr, IpNet)>) {
        finish(&mut self.listening).await;
        let next = Arc::new(Beacon::new(self.beacon.port, self.beacon.uuid.clone(), &networks));
        let has = |all: &[(Ipv4Addr, IpNet)], ip: &Ipv4Addr| all.iter().any(|one| one.0 == *ip);
        self.beacon.announce_in(false, |ip| !has(&networks, ip)).await;
        self.listening = listen(Arc::clone(&next));
        next.announce_in(true, |ip| !has(&self.networks, ip)).await;
        (self.beacon, self.networks) = (next, networks)
    }
    async fn stop(mut self) {
        self.beacon.announce(false).await;
        finish(&mut self.serving).await;
        finish(&mut self.listening).await
    }
}

pub async fn run() -> Result<()> {
    let control = dlna::directory();
    let number = |name| std::env::var(name).ok().and_then(|value| value.parse::<u16>().ok());
    let port = number("NAS_DLNA_PORT").unwrap_or(PORT);
    let tv = Arc::new(Tv {
        data: PathBuf::from(std::env::var_os("NAS_DLNA_DATA").unwrap_or_else(|| "/shares".into())),
        access: RwLock::default(),
        library: Library::default(),
        streams: Seats::default(),
        at_work: Mutex::default(),
        paused: number("NAS_DLNA_PAUSED").map_or(PAUSED, |seconds| Duration::from_secs(seconds.into())),
    });
    let (mut seen, mut running) = (None, None::<Running>);
    let (mut told, mut reported) = (None, Instant::now());
    let mut second = tokio::time::interval(Duration::from_secs(1));
    let mut end = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).context("signal")?;
    loop {
        tokio::select! {
            _ = end.recv() => {
                if let Some(running) = running {
                    running.stop().await
                }
                return Ok(());
            }
            _ = second.tick() => {}
        }
        let file = control.join("dlna.json");
        let stamp = std::fs::metadata(&file).ok().map(|now| (now.ino(), now.mtime(), now.mtime_nsec(), now.len()));
        if stamp != seen {
            let raw = std::fs::read(&file);
            // One that could not be read is tried again, though it stays the same.
            seen = stamp.filter(|_| raw.is_ok());
            // Anything but the exact form shows nothing.
            let access = raw.ok().and_then(|raw| Access::checked(&raw)).unwrap_or_default();
            *tv.access.write().unwrap() = Arc::new(access);
        }
        let access = tv.access();
        let wanted = access.network && !access.folders.is_empty();
        tv.at_work.lock().unwrap().retain(|key, _| tv.shows(key));
        if running.as_ref().is_some_and(|now| !wanted || now.beacon.uuid != uuid(&access))
            && let Some(running) = running.take()
        {
            running.stop().await
        }
        if let Some(now) = running.as_mut() {
            let networks = networks();
            if now.networks != networks {
                now.moved(networks).await
            }
        }
        let mut problem = "";
        if wanted && running.is_none() {
            match Running::start(&tv, port).await {
                Ok(started) => running = Some(started),
                Err(why) => problem = why,
            }
        }
        if let Some(now) = running.as_mut().filter(|now| now.announced.elapsed() >= ANNOUNCED_EVERY) {
            now.beacon.announce(true).await;
            now.announced = Instant::now()
        }
        if problem.is_empty() && running.as_ref().is_some_and(|now| now.beacon.deaf.load(Ordering::Relaxed)) {
            problem = "calls-port-in-use"
        }
        let now = Some((running.is_some(), problem));
        if now != told || reported.elapsed() >= Duration::from_secs(30) {
            if nfs_server::replaced(&tv.data) {
                // Docker starts it again, and then it has the new folder.
                anyhow::bail!("a folder was replaced on the host")
            }
            (told, reported) = (now, Instant::now());
            if let Err(error) = nfs_server::report(&control, running.is_some(), problem, serde_json::json!({})) {
                eprintln!("dlna: status not written: {error}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn questions_are_read_and_nonsense_is_not() {
        let envelope = |inside: &str| {
            format!(
                r#"<?xml version="1.0"?><s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/"><s:Body>{inside}</s:Body></s:Envelope>"#
            )
        };
        let (action, arguments) = question(
            envelope(r#"<u:Browse xmlns:u="x"><ObjectID>a&amp;b&#x41;</ObjectID><Filter>*</Filter><SortCriteria/></u:Browse>"#).as_bytes(),
        )
        .unwrap();
        assert_eq!(
            (action.as_str(), arguments["ObjectID"].as_str(), arguments["Filter"].as_str()),
            ("Browse", "a&bA", "*")
        );
        assert_eq!(
            question(envelope(r#"<u:GetSystemUpdateID xmlns:u="x"/>"#).as_bytes()).unwrap().0,
            "GetSystemUpdateID"
        );
        for wrong in [
            "",
            "<a>",
            "no xml",
            r#"<!DOCTYPE a [<!ENTITY b "c">]><a><b><c><d>&b;</d></c></b></a>"#,
            &envelope("<a><b><c/></b></a>").replace("<c/>", "<c>x</c>"),
        ] {
            assert!(question(wrong.as_bytes()).is_none(), "{wrong}");
        }
    }

    #[test]
    fn parts_of_a_file() {
        assert_eq!(part(None, 10), Some((0, 10, false)));
        assert_eq!(part(Some("bytes=0-"), 10), Some((0, 10, true)));
        assert_eq!(part(Some("bytes=3-5"), 10), Some((3, 3, true)));
        assert_eq!(part(Some("bytes=3-500"), 10), Some((3, 7, true)));
        assert_eq!(part(Some("bytes=-4"), 10), Some((6, 4, true)));
        assert_eq!(part(Some("bytes=-40"), 10), Some((0, 10, true)));
        assert_eq!(part(Some("bytes=10-"), 10), None);
        assert_eq!(part(Some("bytes=0-"), 0), None);
        for whole in ["bytes=5-3", "bytes=0-1,4-5", "bytes=-0", "lines=1-2"] {
            assert_eq!(part(Some(whole), 10), Some((0, 10, false)), "{whole}");
        }
    }
}
