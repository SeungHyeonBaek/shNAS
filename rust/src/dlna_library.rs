//! What televisions find in the folders shown to them, and how it is described (UPnP ContentDirectory).
//!
//! The number of an object is the key of its folder and the path inside, so nothing has to be remembered
//! and a television finds it again after a restart. Whatever number arrives, only photos, videos, music and
//! their captions below the chosen folders are opened, through no link, and nothing the web page hides.
//!
//! Every function here may wait for the disk and belongs on a blocking thread.
use crate::{dlna::Access, nfs_tree, paths};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use nix::{
    fcntl::{OFlag, OpenHow, ResolveFlag, openat2},
    sys::stat::Mode,
};
use quick_xml::escape::escape;
use std::{
    collections::{HashSet, VecDeque},
    fmt::Write as _,
    fs::File,
    io,
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const LISTINGS: usize = 8;
const CAPTIONS: [&str; 4] = ["srt", "smi", "SRT", "SMI"];
/// A file that is still growing has another size a moment later, though its folder did not change.
const FRESH: Duration = Duration::from_secs(20);
/// What is described in one answer. A television asks again for the rest.
const PAGE: usize = 500;
/// Seeking by bytes is possible, and nothing is converted.
const STREAMED: &str = "DLNA.ORG_OP=01;DLNA.ORG_CI=0;DLNA.ORG_FLAGS=01700000000000000000000000000000";
const FETCHED: &str = "DLNA.ORG_OP=01;DLNA.ORG_CI=0;DLNA.ORG_FLAGS=00f00000000000000000000000000000";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Video,
    Audio,
    Image,
    Caption,
}
impl Kind {
    fn class(self) -> &'static str {
        match self {
            Kind::Video => "object.item.videoItem",
            Kind::Audio => "object.item.audioItem.musicTrack",
            _ => "object.item.imageItem.photo",
        }
    }
    pub fn features(self) -> &'static str {
        if matches!(self, Kind::Video | Kind::Audio) { STREAMED } else { FETCHED }
    }
}

/// What a file is, by its name, and how that is called for a television.
pub fn kind(name: &str) -> Option<(Kind, &'static str)> {
    let (_, suffix) = name.rsplit_once('.')?;
    Some(match suffix.to_ascii_lowercase().as_str() {
        "mp4" | "m4v" => (Kind::Video, "video/mp4"),
        "mkv" => (Kind::Video, "video/x-matroska"),
        "webm" => (Kind::Video, "video/webm"),
        "avi" => (Kind::Video, "video/x-msvideo"),
        "mov" => (Kind::Video, "video/quicktime"),
        // As DLNA calls transport streams, without and with the time stamps of cameras and Blu-ray.
        "ts" | "mpg" | "mpeg" | "vob" => (Kind::Video, "video/mpeg"),
        "m2ts" | "mts" => (Kind::Video, "video/vnd.dlna.mpeg-tts"),
        "wmv" => (Kind::Video, "video/x-ms-wmv"),
        "flv" => (Kind::Video, "video/x-flv"),
        "3gp" => (Kind::Video, "video/3gpp"),
        "mp3" => (Kind::Audio, "audio/mpeg"),
        "flac" => (Kind::Audio, "audio/flac"),
        "m4a" => (Kind::Audio, "audio/mp4"),
        "aac" => (Kind::Audio, "audio/aac"),
        "wav" => (Kind::Audio, "audio/wav"),
        "ogg" | "oga" | "opus" => (Kind::Audio, "audio/ogg"),
        "wma" => (Kind::Audio, "audio/x-ms-wma"),
        "jpg" | "jpeg" => (Kind::Image, "image/jpeg"),
        "png" => (Kind::Image, "image/png"),
        "gif" => (Kind::Image, "image/gif"),
        "webp" => (Kind::Image, "image/webp"),
        "bmp" => (Kind::Image, "image/bmp"),
        "srt" => (Kind::Caption, "text/srt"),
        "smi" => (Kind::Caption, "smi/caption"),
        _ => return None,
    })
}

struct Entry {
    name: String,
    /// None for a folder.
    kind: Option<(Kind, &'static str)>,
    size: u64,
    modified: i64,
    /// The file with the captions of this video.
    caption: Option<String>,
}
struct Listing {
    path: PathBuf,
    changed: (i64, i64),
    since: Instant,
    entries: Arc<Vec<Entry>>,
}

#[derive(Debug, PartialEq)]
pub enum Refused {
    NoSuchObject,
    Unreadable,
}
impl From<io::Error> for Refused {
    fn from(error: io::Error) -> Self {
        // A link, or a way out of the folder (openat2).
        let outside = matches!(error.raw_os_error(), Some(nix::libc::ELOOP | nix::libc::EXDEV));
        if outside || matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) {
            Refused::NoSuchObject
        } else {
            Refused::Unreadable
        }
    }
}
type Answer<T> = Result<T, Refused>;

/// One object: a folder that is shown and the path below it.
struct Object<'a> {
    key: &'a str,
    title: String,
    root: PathBuf,
    inside: PathBuf,
}
fn number(key: &str, inside: &Path) -> String {
    let inside = inside.to_str().unwrap_or("");
    if inside.is_empty() { key.into() } else { format!("{key}.{}", B64.encode(inside)) }
}
fn find<'a>(access: &'a Access, data: &Path, id: &str) -> Answer<Object<'a>> {
    let (key, rest) = id.split_once('.').unwrap_or((id, ""));
    let folder = access.folders.iter().find(|folder| folder.key == key).ok_or(Refused::NoSuchObject)?;
    let inside = B64.decode(rest).ok().and_then(|raw| String::from_utf8(raw).ok()).ok_or(Refused::NoSuchObject)?;
    let plain = inside.is_empty() || inside.split('/').all(seen);
    let inside = PathBuf::from(inside);
    if !plain || nfs_tree::hidden(&inside) {
        return Err(Refused::NoSuchObject);
    }
    let title = inside.file_name().and_then(|name| name.to_str()).unwrap_or(&folder.name).to_owned();
    Ok(Object { key: &folder.key, title, root: data.join(&folder.path), inside })
}
fn seen(name: &str) -> bool {
    paths::valid_name(name).is_ok() && !name.starts_with('.') && name != nfs_tree::RECYCLE
}
fn open(object: &Object, folder: bool) -> io::Result<File> {
    let kind = if folder { OFlag::O_DIRECTORY } else { OFlag::O_NONBLOCK };
    let root = File::options().read(true).custom(OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW).open(&object.root)?;
    let how = OpenHow::new()
        .flags(OFlag::O_RDONLY | OFlag::O_CLOEXEC | OFlag::O_NOFOLLOW | kind)
        .mode(Mode::empty())
        .resolve(ResolveFlag::RESOLVE_BENEATH | ResolveFlag::RESOLVE_NO_SYMLINKS | ResolveFlag::RESOLVE_NO_MAGICLINKS);
    let path = if object.inside.as_os_str().is_empty() { Path::new(".") } else { &object.inside };
    Ok(openat2(&root, path, how)?.into())
}
trait Custom {
    fn custom(&mut self, flags: OFlag) -> &mut Self;
}
impl Custom for std::fs::OpenOptions {
    fn custom(&mut self, flags: OFlag) -> &mut Self {
        std::os::unix::fs::OpenOptionsExt::custom_flags(self, flags.bits())
    }
}

/// `Episode 2` comes before `Episode 10`.
fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    let (mut left, mut right) = (a.as_str(), b.as_str());
    let digits = |text: &str| text.bytes().take_while(u8::is_ascii_digit).count();
    while let (Some(x), Some(y)) = (left.chars().next(), right.chars().next()) {
        let (m, n) = (digits(left), digits(right));
        let order = if m > 0 && n > 0 {
            let (p, q) = (left[..m].trim_start_matches('0'), right[..n].trim_start_matches('0'));
            (left, right) = (&left[m..], &right[n..]);
            p.len().cmp(&q.len()).then_with(|| p.cmp(q))
        } else {
            (left, right) = (&left[x.len_utf8()..], &right[y.len_utf8()..]);
            x.cmp(&y)
        };
        if order.is_ne() {
            return order;
        }
    }
    left.len().cmp(&right.len()).then_with(|| a.cmp(&b))
}

/// A file a television may read.
pub struct Media {
    pub file: File,
    pub size: u64,
    pub kind: Kind,
    pub mime: &'static str,
    pub caption: Option<String>,
}

#[derive(Default)]
pub struct Library {
    listings: Mutex<VecDeque<Listing>>,
    /// Held while a folder is read: televisions ask for the same one again when it takes long.
    reading: Mutex<()>,
}
impl Library {
    fn list(&self, object: &Object) -> Answer<Arc<Vec<Entry>>> {
        let folder = open(object, true)?;
        let meta = folder.metadata()?;
        let (path, changed) = (object.root.join(&object.inside), (meta.mtime(), meta.mtime_nsec()));
        let known = || {
            let mut listings = self.listings.lock().unwrap();
            listings.retain(|one| one.since.elapsed() < FRESH);
            let known = listings.iter().find(|one| one.path == path && one.changed == changed);
            known.map(|one| Arc::clone(&one.entries))
        };
        if let Some(entries) = known() {
            return Ok(entries);
        }
        let _reading = self.reading.lock().unwrap();
        if let Some(entries) = known() {
            return Ok(entries);
        }
        let (mut entries, mut captions) = (Vec::new(), HashSet::new());
        for entry in std::fs::read_dir(format!("/proc/self/fd/{}", folder.as_raw_fd()))? {
            let entry = entry?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue };
            if !seen(&name) || nfs_tree::hidden(&object.inside.join(&name)) {
                continue;
            }
            // Of links only the link itself is seen, which is neither a folder nor a file.
            let Ok(meta) = entry.metadata() else { continue };
            let kind = kind(&name);
            if kind.is_some_and(|kind| kind.0 == Kind::Caption) && meta.is_file() {
                captions.insert(name);
            } else if meta.is_dir() || meta.is_file() && kind.is_some() {
                let kind = kind.filter(|_| meta.is_file());
                entries.push(Entry { name, kind, size: meta.len(), modified: meta.mtime(), caption: None });
            }
        }
        for entry in entries.iter_mut().filter(|entry| entry.kind.is_some_and(|kind| kind.0 == Kind::Video)) {
            let stem = entry.name.rsplit_once('.').map_or("", |parts| parts.0);
            entry.caption = CAPTIONS.iter().map(|end| format!("{stem}.{end}")).find(|name| captions.contains(name));
        }
        entries.sort_by(|a, b| a.kind.is_some().cmp(&b.kind.is_some()).then_with(|| natural(&a.name, &b.name)));
        let entries = Arc::new(entries);
        let mut listings = self.listings.lock().unwrap();
        listings.truncate(LISTINGS - 1);
        listings.push_front(Listing { path, changed, since: Instant::now(), entries: Arc::clone(&entries) });
        Ok(entries)
    }

    /// The answer to Browse: the description, how many are in it, and how many there are.
    pub fn browse(&self, access: &Access, data: &Path, asked: &Asked) -> Answer<(String, usize, usize)> {
        let mut out = String::from(
            r#"<DIDL-Lite xmlns="urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:upnp="urn:schemas-upnp-org:metadata-1-0/upnp/" xmlns:dlna="urn:schemas-dlna-org:metadata-1-0/" xmlns:sec="http://www.sec.co.kr/">"#,
        );
        let page = asked.start..asked.start.saturating_add(if asked.count == 0 { PAGE } else { asked.count.min(PAGE) });
        let (mut returned, total);
        if asked.id == "0" {
            if !asked.children {
                container(&mut out, "0", "-1", "shNAS");
                (returned, total) = (1, 1);
            } else {
                (returned, total) = (0, access.folders.len());
                for folder in access.folders.iter().skip(page.start).take(page.len()) {
                    container(&mut out, &folder.key, "0", title(&folder.name));
                    returned += 1
                }
            }
        } else {
            let object = find(access, data, asked.id)?;
            if asked.children {
                let entries = self.list(&object)?;
                let mut order: Vec<&Entry> = entries.iter().collect();
                match asked.sort {
                    "-dc:title" => order.sort_by(|a, b| {
                        a.kind.is_some().cmp(&b.kind.is_some()).then_with(|| natural(&b.name, &a.name))
                    }),
                    "+dc:date" => order.sort_by_key(|entry| (entry.kind.is_some(), entry.modified)),
                    "-dc:date" => order.sort_by_key(|entry| (entry.kind.is_some(), -entry.modified)),
                    _ => {}
                }
                (returned, total) = (0, order.len());
                for entry in order.into_iter().skip(page.start).take(page.len()) {
                    describe(&mut out, &object, &object.inside.join(&entry.name), entry, asked);
                    returned += 1
                }
            } else {
                (returned, total) = (1, 1);
                match object.inside.parent() {
                    None => container(&mut out, object.key, "0", title(&object.title)),
                    Some(parent) => {
                        let above = Object {
                            inside: parent.to_owned(),
                            title: String::new(),
                            root: object.root.clone(),
                            ..object
                        };
                        let entries = self.list(&above)?;
                        let entry = entries.iter().find(|entry| entry.name == object.title);
                        describe(&mut out, &above, &object.inside, entry.ok_or(Refused::NoSuchObject)?, asked)
                    }
                }
            }
        }
        out.push_str("</DIDL-Lite>");
        Ok((out, returned, total))
    }

    /// Opens what an address names: a photo, a video, music or captions.
    pub fn media(&self, access: &Access, data: &Path, address: &str) -> Answer<Media> {
        let mut parts = address.splitn(3, '.');
        let id = [parts.next().unwrap_or(""), parts.next().unwrap_or("")].join(".");
        let object = find(access, data, &id)?;
        let (kind, mime) =
            kind(&object.title).filter(|_| !object.inside.as_os_str().is_empty()).ok_or(Refused::NoSuchObject)?;
        let file = open(&object, false)?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(Refused::NoSuchObject);
        }
        // Asked for with every jump in a film, so the folder is not read for it.
        let beside = |end: &&str| {
            let inside = object.inside.with_extension(end);
            let caption = Object { inside, title: String::new(), root: object.root.clone(), key: object.key };
            open(&caption, false).and_then(|file| file.metadata()).is_ok_and(|meta| meta.is_file())
        };
        let caption = CAPTIONS.iter().filter(|_| kind == Kind::Video).find(|end| beside(end));
        let caption = caption.map(|end| place(object.key, &object.inside.with_extension(end)));
        Ok(Media { file, size: meta.len(), kind, mime, caption })
    }
}

/// What a television asks for.
pub struct Asked<'a> {
    pub id: &'a str,
    pub children: bool,
    pub start: usize,
    pub count: usize,
    pub sort: &'a str,
    /// Where the television reached this server, such as `http://192.168.0.5:8200`.
    pub here: &'a str,
    /// Samsung has a name of its own for MKV files, and plays them only under that one.
    pub samsung: bool,
}

/// The common folder has a fixed name in the file system. A television tells no language.
fn title(name: &str) -> &str {
    if name == "shared" { "공유 파일 · Shared" } else { name }
}
/// The address of a file after `/media/`. The end of its name helps players that look for it.
fn place(key: &str, inside: &Path) -> String {
    let end = inside.extension().and_then(|end| end.to_str()).unwrap_or("bin").to_ascii_lowercase();
    format!("{}.{end}", number(key, inside))
}
fn text(raw: &str) -> String {
    escape(raw.replace(|c: char| c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}'), " ").as_str()).into_owned()
}
fn container(out: &mut String, id: &str, parent: &str, name: &str) {
    let _ = write!(
        out,
        r#"<container id="{id}" parentID="{parent}" restricted="1"><dc:title>{}</dc:title><upnp:class>object.container.storageFolder</upnp:class></container>"#,
        text(name)
    );
}
fn describe(out: &mut String, folder: &Object, inside: &Path, entry: &Entry, asked: &Asked) {
    let (id, parent) = (number(folder.key, inside), number(folder.key, &folder.inside));
    let Some((kind, mime)) = entry.kind else { return container(out, &id, &parent, &entry.name) };
    let mime = if asked.samsung && mime == "video/x-matroska" { "video/x-mkv" } else { mime };
    let name = entry.name.rsplit_once('.').map_or(entry.name.as_str(), |parts| parts.0);
    let date =
        chrono::DateTime::from_timestamp(entry.modified, 0).map(|date| date.format("%Y-%m-%dT%H:%M:%S").to_string());
    let here = asked.here;
    let _ = write!(
        out,
        r#"<item id="{id}" parentID="{parent}" restricted="1"><dc:title>{}</dc:title><dc:date>{}</dc:date><upnp:class>{}</upnp:class><res size="{}" protocolInfo="http-get:*:{mime}:{}">{here}/media/{}</res>"#,
        text(name),
        date.unwrap_or_default(),
        kind.class(),
        entry.size,
        kind.features(),
        place(folder.key, inside),
    );
    if let Some(caption) = &entry.caption {
        let (end, mime) =
            if caption.to_ascii_lowercase().ends_with("smi") { ("smi", "smi/caption") } else { ("srt", "text/srt") };
        let place = place(folder.key, &folder.inside.join(caption));
        let _ = write!(
            out,
            r#"<res protocolInfo="http-get:*:{mime}:*">{here}/media/{place}</res><sec:CaptionInfoEx sec:type="{end}">{here}/media/{place}</sec:CaptionInfoEx>"#
        );
    }
    out.push_str("</item>");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, Access) {
        let data = tempfile::tempdir().unwrap();
        let film = data.path().join("teams/film");
        std::fs::create_dir_all(film.join("시즌 1/.hidden")).unwrap();
        std::fs::create_dir_all(film.join("#recycle")).unwrap();
        for name in [
            "2 화.mkv",
            "10 화.mkv",
            "with\\backslash.mkv",
            "2 화.smi",
            "notes.txt",
            "<b> & c.MP4",
            ".secret.mp4",
            "a.jpg",
            "#recycle/gone.mp4",
            "시즌 1/x.mp3",
        ] {
            std::fs::write(film.join(name), name).unwrap();
        }
        std::fs::write(data.path().join("outside.mp4"), "secret").unwrap();
        std::os::unix::fs::symlink(data.path().join("outside.mp4"), film.join("link.mp4")).unwrap();
        std::os::unix::fs::symlink(data.path(), film.join("up")).unwrap();
        let raw = r#"{"v":1,"network":true,"id":"00000000000000000000000000000001","folders":[{"key":"00000000000000aa","name":"영화 & <음악>","path":"teams/film"}]}"#;
        (data, Access::checked(raw.as_bytes()).unwrap())
    }
    fn asked(id: &str, children: bool) -> Asked<'_> {
        Asked { id, children, start: 0, count: 0, sort: "", here: "http://10.0.0.1:8200", samsung: false }
    }
    fn titles(didl: &str) -> Vec<&str> {
        didl.split("<dc:title>").skip(1).map(|rest| rest.split('<').next().unwrap()).collect()
    }

    #[test]
    fn a_television_walks_through_the_folders() {
        let (data, access) = fixture();
        let library = Library::default();
        let browse = |asked: &Asked| library.browse(&access, data.path(), asked).unwrap();
        let (top, returned, total) = browse(&asked("0", true));
        assert_eq!((titles(&top), returned, total), (vec!["영화 &amp; &lt;음악&gt;"], 1, 1));
        let (inside, returned, total) = browse(&asked("00000000000000aa", true));
        assert_eq!(titles(&inside), ["시즌 1", "2 화", "10 화", "&lt;b&gt; &amp; c", "a"]);
        assert_eq!((returned, total), (5, 5));
        assert!(inside.contains(r#"sec:type="smi""#) && inside.contains("video/x-matroska"));
        assert!(browse(&Asked { samsung: true, ..asked("00000000000000aa", true) }).0.contains("video/x-mkv"));
        let (some, returned, total) = browse(&Asked { start: 1, count: 2, ..asked("00000000000000aa", true) });
        assert_eq!((titles(&some), returned, total), (vec!["2 화", "10 화"], 2, 5));
        // Every object describes itself as its folder did, and leads back to it.
        for id in inside.split(" id=\"").skip(1).map(|rest| rest.split('"').next().unwrap()) {
            let (one, 1, 1) = browse(&asked(id, false)) else { panic!("{id}") };
            assert!(inside.contains(one.split_once('>').unwrap().1.strip_suffix("</DIDL-Lite>").unwrap()), "{one}");
        }
        assert!(browse(&asked("00000000000000aa", false)).0.contains(r#"parentID="0""#));
        quick_xml::de::from_str::<serde::de::IgnoredAny>(&inside).unwrap();
    }

    #[test]
    fn nothing_else_can_be_opened() {
        let (data, access) = fixture();
        let library = Library::default();
        let media = |path: &str| library.media(&access, data.path(), &place("00000000000000aa", Path::new(path)));
        let film = media("2 화.mkv").unwrap();
        assert_eq!((film.kind, film.size), (Kind::Video, 9));
        assert!(library.media(&access, data.path(), &film.caption.unwrap()).unwrap().mime == "smi/caption");
        for path in [
            "../../outside.mp4",
            "link.mp4",
            "up/outside.mp4",
            "notes.txt",
            ".secret.mp4",
            "#recycle/gone.mp4",
            "시즌 1",
            "/etc/a.mp4",
            "none.mp4",
            "",
        ] {
            assert!(media(path).is_err(), "{path}");
        }
        for id in ["", ".", "00000000000000ab", "00000000000000aa.!", "00000000000000aa.Li4", "1"] {
            assert!(library.browse(&access, data.path(), &asked(id, true)).is_err(), "{id}");
        }
        assert!(library.browse(&Access::default(), data.path(), &asked("00000000000000aa", true)).is_err());
    }

    #[test]
    fn numbers_in_names_count() {
        let mut names = ["b", "a10", "a9", "A1", "a01b", "a", "가2", "가10"];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(names, ["a", "A1", "a01b", "a9", "a10", "b", "가2", "가10"]);
    }
}
