//! The photo library: every photo and video of a space by the day it was taken.
//!
//! Uploads add their own row (`media::process_index_outbox`). This module follows the file
//! catalogue, so photos that arrived over the network drive, WebDAV or a sync client are in the
//! library too, and it finds out when and where each one was taken. It never changes a file.

use crate::{
    albums,
    auth::{self, SessionUser},
    catalog,
    config::Config,
    db, media, paths, places,
};
use anyhow::Result;
use chrono::{FixedOffset, Local, NaiveDate, NaiveDateTime, TimeZone};
use exif::{In, Tag, Value as ExifValue};
use once_cell::sync::Lazy;
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{self, BufReader, Cursor, Read, Seek, SeekFrom},
    path::Path,
};

/// More than any camera writes about a photo, and little enough to read for a hostile file.
const METADATA_LIMIT: u64 = 16 * 1024 * 1024;
const RAW_PREFIX: u64 = 4 * 1024 * 1024;
const VIDEO_NOTES: u64 = 256 * 1024;
/// Seconds between 1904, where MP4 starts counting, and 1970.
const MP4_EPOCH: i64 = 2_082_844_800;

/// Refuses to hand out more than `left` bytes, wherever the reader seeks to.
struct Limited {
    file: File,
    left: u64,
}
impl Read for Limited {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 {
            return Err(io::Error::other("metadata-too-large"));
        }
        let most = buffer.len().min(usize::try_from(self.left).unwrap_or(usize::MAX));
        let read = self.file.read(&mut buffer[..most])?;
        self.left -= read as u64;
        Ok(read)
    }
}
impl Seek for Limited {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.file.seek(position)
    }
}

/// A clock reading without a zone is taken to be in the zone of the NAS (`TZ`).
fn timestamp(at: NaiveDateTime, offset_minutes: Option<i16>) -> Option<i64> {
    match offset_minutes {
        Some(minutes) => {
            Some(FixedOffset::east_opt(i32::from(minutes) * 60)?.from_local_datetime(&at).single()?.timestamp())
        }
        None => Some(Local.from_local_datetime(&at).earliest()?.timestamp()),
    }
}

/// What a file says about itself.
#[derive(Default)]
struct Said {
    taken: Option<i64>,
    position: Option<places::Position>,
}

/// Degrees, minutes and seconds, and the letter of the half of the world.
fn position(found: &exif::Exif) -> Option<places::Position> {
    let side = |value: Tag, letter: Tag, back: u8| {
        let ExifValue::Rational(parts) = &found.get_field(value, In::PRIMARY)?.value else { return None };
        let degrees: f64 = parts.iter().zip([1.0, 60.0, 3600.0]).map(|(part, of)| part.to_f64() / of).sum();
        let ExifValue::Ascii(letters) = &found.get_field(letter, In::PRIMARY)?.value else { return None };
        let letter = letters.first()?.first()?.to_ascii_uppercase();
        degrees.is_finite().then_some(if letter == back { -degrees } else { degrees })
    };
    let north = side(Tag::GPSLatitude, Tag::GPSLatitudeRef, b'S')?;
    let east = side(Tag::GPSLongitude, Tag::GPSLongitudeRef, b'W')?;
    Some((north, east)).filter(|at| places::valid(*at))
}

fn from_photo(path: &Path) -> Option<Said> {
    let mut file = File::open(path).ok()?;
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic).ok()?;
    file.rewind().ok()?;
    let mut reader = exif::Reader::new();
    reader.continue_on_error(true);
    let found = if matches!(&magic, b"II*\0" | b"MM\0*") {
        // A raw photo is one large TIFF file; what is said about it stands at the front.
        let mut front = Vec::new();
        file.take(RAW_PREFIX).read_to_end(&mut front).ok()?;
        reader.read_from_container(&mut Cursor::new(front))
    } else {
        reader.read_from_container(&mut BufReader::new(Limited { file, left: METADATA_LIMIT }))
    };
    let found = found.or_else(|error| error.distill_partial_result(|_| {})).ok()?;
    let text = |tag| match &found.get_field(tag, In::PRIMARY)?.value {
        ExifValue::Ascii(parts) => parts.first(),
        _ => None,
    };
    let taken = [
        (Tag::DateTimeOriginal, Tag::OffsetTimeOriginal),
        (Tag::DateTimeDigitized, Tag::OffsetTimeDigitized),
        (Tag::DateTime, Tag::OffsetTime),
    ]
    .into_iter()
    .find_map(|(when, zone)| {
        let mut at = exif::DateTime::from_ascii(text(when)?).ok()?;
        if let Some(zone) = text(zone) {
            let _ = at.parse_offset(zone);
        }
        let day = NaiveDate::from_ymd_opt(i32::from(at.year), u32::from(at.month), u32::from(at.day))?;
        timestamp(day.and_hms_opt(u32::from(at.hour), u32::from(at.minute), u32::from(at.second))?, at.offset)
    });
    Some(Said { taken, position: position(&found) })
}

/// The content of the first box called `name` between here and `end`: where it starts and ends.
fn mp4_box(file: &mut File, end: u64, name: &[u8; 4]) -> Option<(u64, u64)> {
    let mut at = file.stream_position().ok()?;
    for _ in 0..1000 {
        let mut head = [0u8; 8];
        file.seek(SeekFrom::Start(at)).ok()?;
        file.read_exact(&mut head).ok()?;
        let (mut start, mut size) = (at + 8, u64::from(u32::from_be_bytes(head[..4].try_into().ok()?)));
        if size == 1 {
            let mut long = [0u8; 8];
            file.read_exact(&mut long).ok()?;
            (start, size) = (at + 16, u64::from_be_bytes(long));
        } else if size == 0 {
            size = end.checked_sub(at)?;
        }
        let next = at.checked_add(size).filter(|next| *next >= start && *next <= end)?;
        if &head[4..] == name {
            return Some((start, next));
        }
        at = next;
    }
    None
}
/// Phones write the position beside the pictures: Android and older iPhones under `udta`, newer ones under `meta`.
fn video_position(file: &mut File, start: u64, end: u64) -> Option<places::Position> {
    [b"udta", b"meta"].into_iter().find_map(|name| {
        file.seek(SeekFrom::Start(start)).ok()?;
        let (from, to) = mp4_box(file, end, name)?;
        file.seek(SeekFrom::Start(from)).ok()?;
        let mut text = Vec::new();
        file.take((to - from).min(VIDEO_NOTES)).read_to_end(&mut text).ok()?;
        places::in_text(&text)
    })
}
fn from_video(path: &Path) -> Option<Said> {
    let mut file = File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    let (start, end) = mp4_box(&mut file, length, b"moov")?;
    let position = video_position(&mut file, start, end);
    file.seek(SeekFrom::Start(start)).ok()?;
    let (start, _) = mp4_box(&mut file, end, b"mvhd")?;
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut head = [0u8; 12];
    file.read_exact(&mut head).ok()?;
    let seconds = if head[0] == 1 {
        i64::try_from(u64::from_be_bytes(head[4..12].try_into().ok()?)).ok()?
    } else {
        i64::from(u32::from_be_bytes(head[4..8].try_into().ok()?))
    };
    Some(Said { taken: Some(seconds - MP4_EPOCH), position })
}

/// Messengers remove what the camera wrote, but the name often still says it:
/// `KakaoTalk_20260512_153012345.jpg`, `IMG_20261223_101500.jpg`, `Screenshot 2026-12-23 at 10.15.00.png`.
fn from_name(name: &str) -> Option<i64> {
    static DATE: Lazy<Regex> = Lazy::new(|| {
        Regex::new(r"(?:^|\D)((?:19|20)\d{2})[-_.]?(0[1-9]|1[0-2])[-_.]?(0[1-9]|[12]\d|3[01])(?:[-_. T]{0,3}(?:at )?([01]\d|2[0-3])[-_.:]?([0-5]\d)[-_.:]?([0-5]\d)|\D|$)")
            .expect("date in a file name")
    });
    let found = DATE.captures(name)?;
    let number = |group: usize| found.get(group).and_then(|text| text.as_str().parse::<u32>().ok());
    let day = NaiveDate::from_ymd_opt(number(1)? as i32, number(2)?, number(3)?)?;
    // Without a time, noon: the day stays the same wherever it is looked at.
    timestamp(day.and_hms_opt(number(4).unwrap_or(12), number(5).unwrap_or(0), number(6).unwrap_or(0))?, None)
}

/// When and where a photo or video was taken, as far as the file or its name tells.
fn read(path: &Path, kind: &str) -> Said {
    let plausible = |at: &i64| *at > 0 && *at <= auth::now() + 86_400;
    let said = if kind == "video" { from_video(path) } else { from_photo(path) }.unwrap_or_default();
    let taken = said.taken.filter(plausible);
    let taken = taken.or_else(|| from_name(&path.file_name()?.to_string_lossy()).filter(plausible));
    Said { taken, ..said }
}

/// Where the worker is inside a space: its name, the state of the catalogue it follows, the last path seen.
#[derive(Default)]
pub struct Follow(Option<(String, i64, String)>);

/// Who a photo belongs to that no upload brought: the owner of the home folder, who put it into the
/// shared folder, or the first administrator. In shared spaces everybody sees it either way.
fn owner_of(conn: &Connection, namespace: &str, path: &str) -> Result<Option<String>> {
    if let Some(owner) = namespace.strip_prefix("home:") {
        return Ok(Some(owner.to_owned()));
    }
    Ok(conn
        .query_row(
            "SELECT id FROM (SELECT owner_id id,0 rank,0 created FROM shared_path_owners WHERE ?1='shared' AND path=?2 UNION ALL SELECT id,1,created FROM users WHERE role='admin' AND state='active') ORDER BY rank,created,id LIMIT 1",
            params![namespace, path],
            |r| r.get(0),
        )
        .optional()?)
}

fn add(conn: &Connection, root: &Path, namespace: &str, scope: &str, path: &str, mime: &str) -> Result<()> {
    let Ok(source) = paths::user_path(root, path) else { return Ok(()) };
    let (Ok(kind), Ok(meta)) = (media::kind(&source), fs::symlink_metadata(&source)) else { return Ok(()) };
    let home = namespace.strip_prefix("home:").unwrap_or("");
    let modified =
        meta.modified()?.duration_since(std::time::UNIX_EPOCH).map(|at| at.as_secs() as i64).unwrap_or_default();
    let size = meta.len() as i64;
    let known: Option<(bool, Option<i64>)> = conn
        .query_row(
            "SELECT dated,captured_at FROM media_assets WHERE scope=? AND path=? AND ? IN ('',owner_id) ORDER BY dated DESC LIMIT 1",
            params![scope, path, home],
            |r| Ok((r.get::<_, i64>(0)? != 0, r.get(1)?)),
        )
        .optional()?;
    // Marked as read before it is read: a file that breaks the reader is met once, not after every restart.
    if known.is_some() {
        conn.execute(
            "UPDATE media_assets SET kind=?,size=?,modified=?,dated=1 WHERE scope=? AND path=? AND ? IN ('',owner_id)",
            params![kind, size, modified, scope, path, home],
        )?;
    } else {
        let Some(owner) = owner_of(conn, namespace, path)? else { return Ok(()) };
        conn.execute(
            "INSERT INTO media_assets(id,owner_id,scope,path,kind,size,modified,created,mime,dated) VALUES(?,?,?,?,?,?,?,?,?,1)",
            params![media::new_asset_id(conn, &owner, scope, path)?, owner, scope, path, kind, size, modified, auth::now(), mime],
        )?;
    }
    // A date the uploading device gave stays, until the file is another one.
    let given = known.and_then(|(dated, captured)| captured.filter(|_| !dated));
    let said = read(&source, kind);
    let taken = given.or(said.taken).unwrap_or(modified);
    let (latitude, longitude) = said.position.unzip();
    let place = said.position.and_then(places::city_at);
    conn.execute(
        "UPDATE media_assets SET captured_at=?,latitude=?,longitude=?,place=? WHERE scope=? AND path=? AND ? IN ('',owner_id)",
        params![taken, latitude, longitude, place, scope, path, home],
    )?;
    Ok(())
}

/// Bring the library up to date with the catalogue, at most `limit` files at a time.
pub fn follow(config: &Config, state: &mut Follow, limit: usize) -> Result<usize> {
    if media::require(config).is_err() {
        return Ok(0);
    }
    let next = match state.0.take() {
        Some(within) => Some(within),
        None => db::open_readonly(&config.db)?
            .query_row(
                "SELECT s.namespace,s.applied_seq FROM catalog_state s LEFT JOIN catalog_consumers c ON c.namespace=s.namespace AND c.consumer='media' WHERE s.applied_seq>COALESCE(c.checkpoint,0) ORDER BY s.namespace LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, String::new())),
            )
            .optional()?,
    };
    let Some((namespace, sequence, after)) = next else { return Ok(0) };
    let (scope, home) = match namespace.strip_prefix("home:") {
        Some(owner) => ("home", owner),
        None => (namespace.as_str(), ""),
    };
    let conn = db::open(&config.db)?;
    let done = || {
        conn.execute("INSERT INTO catalog_consumers(namespace,consumer,checkpoint,updated) VALUES(?,'media',?,?) ON CONFLICT(namespace,consumer) DO UPDATE SET checkpoint=excluded.checkpoint,updated=excluded.updated",params![namespace,sequence,auth::now()])
    };
    // A space that was removed or is not there right now: its rows stay until it is back.
    let Ok(root) = catalog::namespace_root(config, &namespace).and_then(|root| Ok(root.canonicalize()?)) else {
        done()?;
        return Ok(1);
    };
    let rows = conn
        .prepare_cached("SELECT c.path,c.mime FROM file_catalog c WHERE c.namespace=?1 AND c.path>?2 AND c.deleted=0 AND c.directory=0 AND (c.mime LIKE 'image/%' OR c.mime LIKE 'video/%') AND NOT EXISTS(SELECT 1 FROM media_assets m WHERE m.scope=?3 AND m.path=c.path AND ?4 IN ('',m.owner_id) AND m.dated=1 AND m.size=c.size AND m.modified=c.modified_ns/1000000000) ORDER BY c.path LIMIT ?5")?
        .query_map(params![namespace, after, scope, home, limit as i64], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (path, mime) in &rows {
        if let Err(error) = add(&conn, &root, &namespace, scope, path, mime) {
            // A busy database is tried again; one photo that cannot be added must not hold up the others.
            use rusqlite::ErrorCode::{DatabaseBusy, DatabaseLocked};
            if let Some(rusqlite::Error::SqliteFailure(cause, _)) = error.downcast_ref()
                && matches!(cause.code, DatabaseBusy | DatabaseLocked)
            {
                return Err(error);
            }
            eprintln!("photo-library-skipped: {error}");
        }
    }
    if rows.len() == limit {
        let last = rows.last().map(|row| row.0.clone()).unwrap_or_default();
        state.0 = Some((namespace, sequence, last));
        return Ok(limit);
    }
    let gone = conn
        .prepare_cached("SELECT m.id,m.path FROM media_assets m WHERE m.scope=?1 AND ?2 IN ('',m.owner_id) AND NOT EXISTS(SELECT 1 FROM file_catalog c WHERE c.namespace=?3 AND c.path=m.path AND c.deleted=0)")?
        .query_map(params![scope, home, namespace], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, path) in gone {
        // The catalogue may be behind an upload that has just finished: the disk decides.
        if fs::symlink_metadata(root.join(&path)).is_err_and(|error| error.kind() == io::ErrorKind::NotFound) {
            conn.execute("DELETE FROM media_assets WHERE id=?", params![id])?;
        }
    }
    done()?;
    Ok(rows.len().max(1))
}

/// Which photos of a space: those of an album, of a city, of a part of the map, or with the default all.
#[derive(Clone, Copy, Default)]
pub struct Only<'a> {
    pub album: &'a str,
    pub place: i64,
    pub area: Option<places::Area>,
}
/// The condition for `Only` and for who asks: user, space, whether everyone's files are shown, album, place
/// and the four sides of the area. A query with it has its own parameters from the tenth on.
pub const CHOSEN: &str = "scope=?2 AND (owner_id=?1 OR ?3) AND (?4='' OR id IN (SELECT asset_id FROM album_photos WHERE album_id=?4)) AND (?5=0 OR place=?5) AND (?6 IS NULL OR latitude BETWEEN ?7 AND ?9 AND CASE WHEN ?6<=?8 THEN longitude BETWEEN ?6 AND ?8 ELSE longitude>=?6 OR longitude<=?8 END)";

/// How many photos and videos each month has, newest first. `offset` is the caller's zone in minutes.
pub fn months(config: &Config, user: &SessionUser, scope: &str, offset: i64, only: Only) -> Result<Vec<Value>> {
    media::require(config)?;
    auth::scope_root(config, user, scope)?;
    let everyone = scope != "home" && !user.guest;
    let conn = db::open_readonly(&config.db)?;
    if !only.album.is_empty() {
        albums::require_in(&conn, user, scope, only.album)?;
    }
    let [west, south, east, north] = places::sides(only.area);
    Ok(conn
        .prepare(&format!("SELECT strftime('%Y-%m',COALESCE(captured_at,created)+?10*60,'unixepoch') month,count(DISTINCT path) FROM media_assets WHERE {CHOSEN} GROUP BY month ORDER BY month DESC"))?
        .query_map(params![user.id, scope, everyone, only.album, only.place, west, south, east, north, offset.clamp(-1080, 1080)], |r| {
            Ok(json!({"month":r.get::<_,String>(0)?,"count":r.get::<_,i64>(1)?}))
        })?
        .collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
#[path = "photo_library_tests.rs"]
pub(crate) mod tests;
