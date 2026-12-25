use super::*;
use crate::{mutations, photo_map};
use std::{collections::HashMap, path::PathBuf};

pub(crate) const ANN: &str = "a1b2c3d4-0000-4000-8000-000000000001";
pub(crate) const BOB: &str = "a1b2c3d4-0000-4000-8000-000000000002";

/// A small photo as a camera writes it: a TIFF block with the time taken, and the zone when known.
pub(crate) fn photo(taken: &str, zone: Option<&str>) -> Vec<u8> {
    let mut entries: Vec<(u16, String)> = vec![(0x9003, format!("{taken}\0"))];
    entries.extend(zone.map(|zone| (0x9011, format!("{zone}\0"))));
    let mut tiff = b"II*\0\x08\0\0\0\x01\0\x69\x87\x04\0\x01\0\0\0\x1a\0\0\0\0\0\0\0".to_vec();
    tiff.extend((entries.len() as u16).to_le_bytes());
    let mut texts: Vec<u8> = Vec::new();
    let behind = 26 + 2 + entries.len() * 12 + 4;
    for (tag, text) in &entries {
        tiff.extend(tag.to_le_bytes());
        tiff.extend(2u16.to_le_bytes());
        tiff.extend((text.len() as u32).to_le_bytes());
        tiff.extend(((behind + texts.len()) as u32).to_le_bytes());
        texts.extend(text.as_bytes());
    }
    tiff.extend([0; 4]);
    tiff.extend(texts);
    let mut jpeg = b"\xff\xd8\xff\xe1".to_vec();
    jpeg.extend((tiff.len() as u16 + 8).to_be_bytes());
    jpeg.extend(b"Exif\0\0");
    jpeg.extend(tiff);
    jpeg.extend(b"\xff\xd9");
    jpeg
}
/// The same with nothing but the position: degrees, minutes and seconds, as phones write it.
fn photo_at(latitude: f64, longitude: f64) -> Vec<u8> {
    let mut tiff = b"II*\0\x08\0\0\0\x01\0\x25\x88\x04\0\x01\0\0\0\x1a\0\0\0\0\0\0\0\x04\0".to_vec();
    let mut numbers: Vec<u8> = Vec::new();
    for (tag, degrees, letters) in [(1u16, latitude, b"NS"), (3, longitude, b"EW")] {
        let letter = letters[usize::from(degrees < 0.0)];
        tiff.extend([tag.to_le_bytes(), 2u16.to_le_bytes()].concat());
        tiff.extend([&2u32.to_le_bytes()[..], &[letter, 0, 0, 0]].concat());
        tiff.extend([(tag + 1).to_le_bytes(), 5u16.to_le_bytes()].concat());
        tiff.extend([3u32.to_le_bytes(), (26 + 2 + 4 * 12 + 4 + numbers.len() as u32).to_le_bytes()].concat());
        let (whole, rest) = (degrees.abs().trunc(), degrees.abs().fract() * 60.0);
        for (over, under) in [(whole, 1u32), (rest.trunc(), 1), (rest.fract() * 60.0 * 1000.0, 1000)] {
            numbers.extend([(over as u32).to_le_bytes(), under.to_le_bytes()].concat());
        }
    }
    tiff.extend([0; 4]);
    tiff.extend(numbers);
    let head = [&b"\xff\xd8\xff\xe1"[..], &(tiff.len() as u16 + 8).to_be_bytes(), b"Exif\0\0"].concat();
    [head, tiff, b"\xff\xd9".to_vec()].concat()
}
fn video(seconds: u32) -> Vec<u8> {
    video_with(seconds, b"")
}
fn video_with(seconds: u32, more: &[u8]) -> Vec<u8> {
    let part = |name: &[u8], body: &[u8]| [&(body.len() as u32 + 8).to_be_bytes()[..], name, body].concat();
    let head = [&[0u8; 4][..], &seconds.to_be_bytes(), &[0; 92]].concat();
    [part(b"ftyp", b"isom\0\0\0\0"), part(b"mdat", &[7; 300]), part(b"moov", &[&part(b"mvhd", &head), more].concat())]
        .concat()
}
fn local(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> i64 {
    timestamp(NaiveDate::from_ymd_opt(year, month, day).unwrap().and_hms_opt(hour, minute, second).unwrap(), None)
        .unwrap()
}

#[test]
fn the_file_says_when_it_was_taken() {
    let tmp = tempfile::tempdir().unwrap();
    let write = |name: &str, bytes: &[u8]| {
        let path = tmp.path().join(name);
        fs::write(&path, bytes).unwrap();
        path
    };
    let seoul = write("a.jpg", &photo("2020:05:17 08:30:00", Some("+09:00")));
    assert_eq!(read(&seoul, "photo").taken, Some(1_589_671_800));
    let unknown_zone = write("b.jpg", &photo("2020:05:17 08:30:00", None));
    assert_eq!(read(&unknown_zone, "photo").taken, Some(local(2020, 5, 17, 8, 30, 0)));
    assert_eq!(read(&write("c.mp4", &video(3_800_000_000)), "video").taken, Some(3_800_000_000 - MP4_EPOCH));
    // Cameras without a set clock write zeros; a name may still help.
    let unset = write("IMG_20190102_030405.jpg", &photo("0000:00:00 00:00:00", None));
    assert_eq!(read(&unset, "photo").taken, Some(local(2019, 1, 2, 3, 4, 5)));
    assert_eq!(read(&write("d.mp4", &video(0)), "video").taken, None);
    // The future is a mistake.
    assert_eq!(read(&write("e.jpg", &photo("2099:01:01 00:00:00", None)), "photo").taken, None);
}

#[test]
fn names_of_messengers_and_phones_carry_a_date() {
    for (name, expected) in [
        ("KakaoTalk_20260512_153012345.jpg", Some(local(2026, 5, 12, 15, 30, 12))),
        ("Screenshot 2026-12-23 at 10.15.00.png", Some(local(2026, 12, 23, 10, 15, 0))),
        ("PXL_20230704_101112999.mp4", Some(local(2023, 7, 4, 10, 11, 12))),
        ("WhatsApp-Image-2021-03-04.jpg", Some(local(2021, 3, 4, 12, 0, 0))),
        ("IMG_4711.jpg", None),
        ("120210304.jpg", None),
        ("20211304.jpg", None),
        ("photo-20230231.jpg", None),
        ("2023070412.jpg", None),
    ] {
        assert_eq!(from_name(name), expected, "{name}");
    }
}

#[test]
fn a_hostile_file_costs_little_and_breaks_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("x");
    let good = [photo("2020:05:17 08:30:00", Some("+09:00")), video(3_800_000_000)];
    let mut seed = 7u64;
    let mut random = || {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as usize
    };
    for round in 0..4000 {
        let mut bytes = good[round % 2].clone();
        for _ in 0..1 + random() % 4 {
            let at = random() % bytes.len();
            bytes[at] = random() as u8;
        }
        bytes.truncate(bytes.len() - random() % 40);
        fs::write(&path, bytes).unwrap();
        read(&path, if round % 2 == 0 { "photo" } else { "video" });
    }
    // A PNG that claims gigabytes about itself.
    let file = File::create(&path).unwrap();
    file.set_len(3 * 1024 * 1024 * 1024).unwrap();
    std::os::unix::fs::FileExt::write_all_at(&file, b"\x89PNG\r\n\x1a\n\x7f\xff\xff\xffeXIf", 0).unwrap();
    let started = std::time::Instant::now();
    assert!(from_photo(&path).is_none());
    assert!(started.elapsed().as_secs() < 5);
}

pub(crate) struct Nas {
    _tmp: tempfile::TempDir,
    pub(crate) config: Config,
    state: Follow,
}
impl Nas {
    pub(crate) fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let config = Config::test(tmp.path());
        db::initialize(&config).unwrap();
        let nas = Self { _tmp: tmp, config, state: Follow::default() };
        let (conn, config) = (nas.db(), &nas.config);
        for (id, role) in [(ANN, "user"), (BOB, "admin")] {
            conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?1,?1,?2,'x',0,'active',1)",params![id,role]).unwrap();
            fs::create_dir_all(config.root.join("homes").join(id)).unwrap();
        }
        conn.execute("UPDATE feature_flags SET enabled=1 WHERE name='media'", []).unwrap();
        fs::create_dir_all(config.root.join("shared")).unwrap();
        nas
    }
    pub(crate) fn db(&self) -> db::DbConnection {
        db::open(&self.config.db).unwrap()
    }
    pub(crate) fn file(&self, path: &str, bytes: &[u8]) -> PathBuf {
        let path = self.config.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }
    /// What the workers do after files changed: the catalogue first, then the library.
    pub(crate) fn settle(&mut self) {
        catalog::reconcile_all(&self.config).unwrap();
        self.db().execute("UPDATE catalog_state SET change_seq=change_seq+1,applied_seq=change_seq+1", []).unwrap();
        while follow(&self.config, &mut self.state, 2).unwrap() > 0 {}
    }
    pub(crate) fn rows(&self) -> HashMap<String, (String, Option<i64>)> {
        db::open_readonly(&self.config.db)
            .unwrap()
            .prepare("SELECT scope||'/'||path,owner_id,captured_at FROM media_assets")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }
}

#[test]
fn photos_that_no_upload_brought_are_in_the_library() {
    let mut nas = Nas::new();
    let taken = photo("2020:05:17 08:30:00", Some("+09:00"));
    for name in ["a", "b", "c", "d", "e"] {
        nas.file(&format!("homes/{ANN}/trip/{name}.jpg"), &taken);
    }
    nas.file(&format!("homes/{ANN}/note.txt"), b"hello");
    nas.file(&format!("homes/{ANN}/fake.jpg"), b"not a photo");
    nas.file(&format!("homes/{ANN}/__shnas_secure_folder__/x/a.jpg"), &taken);
    nas.file("shared/family.jpg", &taken);
    nas.settle();
    let rows = nas.rows();
    let mut names = rows.keys().filter(|name| !name.contains("__shnas_secure")).cloned().collect::<Vec<_>>();
    names.sort();
    assert_eq!(
        names,
        [
            "home/trip/a.jpg",
            "home/trip/b.jpg",
            "home/trip/c.jpg",
            "home/trip/d.jpg",
            "home/trip/e.jpg",
            "shared/family.jpg"
        ]
    );
    assert_eq!(rows["home/trip/a.jpg"], (ANN.to_owned(), Some(1_589_671_800)));
    assert_eq!(rows["shared/family.jpg"].0, BOB);
    assert_eq!(follow(&nas.config, &mut nas.state, 2).unwrap(), 0, "nothing changed, nothing to do");

    // One is replaced, one is deleted, one is moved away behind the back of the NAS.
    nas.file(&format!("homes/{ANN}/trip/a.jpg"), &[photo("2021:05:17 08:30:00", Some("+09:00")), vec![0; 9]].concat());
    fs::remove_file(nas.config.root.join(format!("homes/{ANN}/trip/b.jpg"))).unwrap();
    fs::rename(
        nas.config.root.join(format!("homes/{ANN}/trip/c.jpg")),
        nas.config.root.join(format!("homes/{ANN}/c.jpg")),
    )
    .unwrap();
    nas.settle();
    let rows = nas.rows();
    assert_eq!(rows["home/trip/a.jpg"].1, Some(1_621_207_800));
    assert!(!rows.contains_key("home/trip/b.jpg") && !rows.contains_key("home/trip/c.jpg"));
    assert!(rows.contains_key("home/c.jpg"));
}

#[test]
fn rows_from_before_get_a_date_and_a_date_from_the_phone_stays() {
    let mut nas = Nas::new();
    let taken = photo("2020:05:17 08:30:00", Some("+09:00"));
    nas.file(&format!("homes/{ANN}/old.jpg"), &taken);
    nas.file(&format!("homes/{ANN}/phone.jpg"), &taken);
    let conn = nas.db();
    for (path, captured) in [("old.jpg", None), ("phone.jpg", Some(1_000_000_000i64))] {
        conn.execute("INSERT INTO media_assets(id,owner_id,scope,path,kind,size,modified,created,captured_at) VALUES(?,?,'home',?,'photo',1,1,5,?)",params![media::new_asset_id(&conn,ANN,"home",path).unwrap(),ANN,path,captured]).unwrap();
    }
    nas.settle();
    let rows = nas.rows();
    assert_eq!(rows["home/old.jpg"].1, Some(1_589_671_800));
    assert_eq!(rows["home/phone.jpg"].1, Some(1_000_000_000));
    assert_eq!(rows.len(), 2);
}

#[test]
fn months_count_what_the_caller_may_see() {
    let mut nas = Nas::new();
    nas.file(&format!("homes/{ANN}/a.jpg"), &photo("2020:06:01 08:30:00", Some("+09:00")));
    nas.file(&format!("homes/{ANN}/b.jpg"), &photo("2020:07:09 08:30:00", Some("+09:00")));
    nas.file(&format!("homes/{BOB}/c.jpg"), &photo("2019:07:09 08:30:00", Some("+09:00")));
    nas.settle();
    let user = |id: &str| media::load_user(&nas.config, id).unwrap();
    // Half past eight in Seoul on the first of June is still May in UTC.
    let seoul = months(&nas.config, &user(ANN), "home", 540, Only::default()).unwrap();
    assert_eq!(json!(seoul), json!([{"month":"2020-07","count":1},{"month":"2020-06","count":1}]));
    let utc = months(&nas.config, &user(ANN), "home", 0, Only::default()).unwrap();
    assert_eq!(json!(utc), json!([{"month":"2020-07","count":1},{"month":"2020-05","count":1}]));
    assert!(months(&nas.config, &user(ANN), "team:unknown", 0, Only::default()).is_err());
    let before_june =
        media::gallery(&nas.config, &user(ANN), "home", "", 50, "", Some(1_591_000_000), Default::default()).unwrap().0;
    assert_eq!(before_june.iter().map(|row| row["path"].as_str().unwrap()).collect::<Vec<_>>(), ["a.jpg"]);
}

#[test]
fn a_new_photo_may_take_the_old_name_of_another() {
    let mut nas = Nas::new();
    let user = media::load_user(&nas.config, ANN).unwrap();
    let root = auth::scope_root(&nas.config, &user, "home").unwrap();
    let old = photo("2020:05:17 08:30:00", Some("+09:00"));
    let new = photo("2021:05:17 08:30:00", Some("+09:00"));
    nas.file(&format!("homes/{ANN}/a.jpg"), &old);
    nas.settle();
    let rename = |from: &str, to: &str| {
        let journal = mutations::prepare_mutation(&nas.config, &user, "home", "rename", from, to, &root).unwrap();
        fs::rename(root.join(from), root.join(to)).unwrap();
        mutations::finalize_mutation(&nas.config, &journal).unwrap();
    };
    rename("a.jpg", "b.jpg");
    let source = root.join("a.jpg");
    fs::write(&source, &new).unwrap();
    nas.settle();
    let rows = nas.rows();
    assert_eq!(rows["home/b.jpg"].1, Some(1_589_671_800));
    assert_eq!(rows["home/a.jpg"].1, Some(1_621_207_800));
    // An upload says which row it made, whatever its id is.
    let (id, _) = media::index(&nas.config, &user, "home", &root, &source).unwrap();
    assert_eq!(media::asset(&nas.config, &user, &id).unwrap().0, source);
}

#[test]
fn a_photo_comes_back_from_the_trash_though_its_id_is_in_use() {
    let mut nas = Nas::new();
    let user = media::load_user(&nas.config, ANN).unwrap();
    let root = auth::scope_root(&nas.config, &user, "home").unwrap();
    let picture = photo("2020:05:17 08:30:00", Some("+09:00"));
    fs::write(root.join("a.jpg"), &picture).unwrap();
    nas.settle();
    let trashed = mutations::move_to_trash(&nas.config, &user, "home", &root, &root.join("a.jpg")).unwrap();
    // Another a.jpg gets the free id and keeps it under a new name; what was at that name is gone.
    for name in ["a.jpg", "b.jpg"] {
        fs::write(root.join(name), &picture).unwrap();
    }
    nas.settle();
    fs::remove_file(root.join("b.jpg")).unwrap();
    let journal = mutations::prepare_mutation(&nas.config, &user, "home", "rename", "a.jpg", "b.jpg", &root).unwrap();
    fs::rename(root.join("a.jpg"), root.join("b.jpg")).unwrap();
    mutations::finalize_mutation(&nas.config, &journal).unwrap();
    let row = mutations::owned_trash(&nas.config, &user, "home", &trashed).unwrap();
    mutations::restore_from_trash(&nas.config, &user, "home", &root, &row).unwrap();
    assert!(root.join("a.jpg").exists());
    nas.settle();
    let mut names = nas.rows().into_keys().collect::<Vec<_>>();
    names.sort();
    assert_eq!(names, ["home/a.jpg", "home/b.jpg"]);
}

#[test]
fn photos_are_found_by_the_city_they_were_taken_in() {
    let mut nas = Nas::new();
    nas.file(&format!("homes/{ANN}/tower.jpg"), &photo_at(37.5512, 126.9882));
    nas.file(&format!("homes/{ANN}/square.jpg"), &photo_at(37.5759, 126.9768));
    nas.file(&format!("homes/{ANN}/bridge.jpg"), &photo_at(37.8199, -122.4783));
    nas.file(&format!("homes/{ANN}/no-signal.jpg"), &photo_at(0.0, 0.0));
    nas.file(&format!("homes/{ANN}/plain.jpg"), &photo("2020:05:17 08:30:00", None));
    nas.file(&format!("homes/{BOB}/secret.jpg"), &photo_at(35.1587, 129.1604));
    let notes = |name: &[u8], body: &[u8]| [&(body.len() as u32 + 8).to_be_bytes()[..], name, body].concat();
    let sea = notes(b"udta", &notes(b"\xa9xyz", b"\0\x15\x15\xc7+35.1587+129.1604/"));
    nas.file("shared/sea.mp4", &video_with(3_800_000_000, &sea));
    let newer = notes(b"meta", b"keys ... com.apple.quicktime.location.ISO6709 ilst +35.6586+139.7454+012.3/");
    nas.file("shared/tokyo.mov", &video_with(3_800_000_000, &newer));
    nas.settle();
    let user = |id: &str| media::load_user(&nas.config, id).unwrap();
    let shown = |id: &str, scope: &str| {
        let list = places::list(&nas.config, &user(id), scope).unwrap();
        let mut found: Vec<_> = list
            .iter()
            .map(|x| (x["name_ko"].as_str().unwrap().to_owned(), x["country"].clone(), x["count"].as_i64().unwrap()))
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        found
    };
    assert_eq!(shown(ANN, "home"), [("샌프란시스코".into(), json!("US"), 1), ("서울".into(), json!("KR"), 2)]);
    assert_eq!(shown(BOB, "home"), [("부산".into(), json!("KR"), 1)], "only their own");
    assert_eq!(shown(ANN, "shared"), [("도쿄".into(), json!("JP"), 1), ("부산".into(), json!("KR"), 1)]);
    assert!(places::list(&nas.config, &user(ANN), "team:unknown").is_err());

    let place = places::list(&nas.config, &user(ANN), "home").unwrap()[0]["id"].as_i64().unwrap();
    let only = Only { place, ..Default::default() };
    let pictures = || {
        let rows = media::gallery(&nas.config, &user(ANN), "home", "", 50, "", None, only).unwrap().0;
        let mut names: Vec<_> = rows.iter().map(|row| row["path"].as_str().unwrap().to_owned()).collect();
        names.sort();
        names
    };
    assert_eq!(pictures(), ["square.jpg", "tower.jpg"]);
    assert_eq!(months(&nas.config, &user(ANN), "home", 0, only).unwrap()[0]["count"], 2);

    // The same on the map: Korea without San Francisco, for who may see it.
    let korea = places::area("124,33,132,39");
    let map = |id: &str, scope: &str, area| photo_map::map(&nas.config, &user(id), scope, area, 6.0).unwrap();
    let seen = map(ANN, "home", korea);
    assert_eq!(
        (&seen["total"], &seen["groups"][0]["count"], &seen["groups"][0]["name_ko"]),
        (&json!(2), &json!(2), &json!("서울"))
    );
    assert_eq!(seen["groups"].as_array().unwrap().len(), 1);
    let cities: Vec<_> =
        seen["cities"].as_array().unwrap().iter().map(|city| city["name_ko"].as_str().unwrap()).collect();
    assert!(cities.contains(&"서울") && cities.contains(&"부산") && !cities.contains(&"도쿄"), "{cities:?}");
    assert_eq!(map(ANN, "home", None)["total"], 3);
    assert_eq!(map(BOB, "home", None)["total"], 1, "only their own");
    assert_eq!(map(ANN, "shared", korea)["total"], 1);
    assert!(photo_map::map(&nas.config, &user(ANN), "team:unknown", None, 1.0).is_err());
    let within = |area: &str| {
        let only = Only { area: places::area(area), ..Default::default() };
        let rows = media::gallery(&nas.config, &user(ANN), "home", "", 1, "", None, only).unwrap();
        let next = media::gallery(&nas.config, &user(ANN), "home", "", 1, rows.1.as_deref().unwrap_or(""), None, only);
        let months = months(&nas.config, &user(ANN), "home", 0, only).unwrap();
        (
            rows.0.len(),
            rows.1.map(|_| next.unwrap().0.len()),
            months.iter().map(|x| x["count"].as_i64().unwrap()).sum::<i64>(),
        )
    };
    assert_eq!(within("124,33,132,39"), (1, Some(1), 2), "page after page");
    assert_eq!(within("124,33,-100,50"), (1, Some(1), 3), "across the date line");
    assert_eq!(within("0,0,1,1"), (0, None, 0));

    // The trash and back.
    let (ann, root) = (user(ANN), nas.config.root.join("homes").join(ANN));
    let root = root.canonicalize().unwrap();
    let trashed = mutations::move_to_trash(&nas.config, &ann, "home", &root, &root.join("tower.jpg")).unwrap();
    assert_eq!(pictures(), ["square.jpg"]);
    let row = mutations::owned_trash(&nas.config, &ann, "home", &trashed).unwrap();
    mutations::restore_from_trash(&nas.config, &ann, "home", &root, &row).unwrap();
    assert_eq!(pictures(), ["square.jpg", "tower.jpg"]);
}
