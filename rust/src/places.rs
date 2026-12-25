//! The city a photo was taken in. The list of cities is part of the program, so where somebody has been is
//! never sent to a map service. Cities: GeoNames (geonames.org), CC BY 4.0, made by `scripts/build_places.py`.
use crate::{
    auth::{self, SessionUser},
    config::Config,
    db, media,
};
use anyhow::Result;
use once_cell::sync::Lazy;
use regex::bytes::Regex;
use rusqlite::params;
use serde_json::{Value, json};
use std::io::Read;

/// Out in the mountains the nearest city still says where it was; at sea nothing does.
const FARTHEST_KM: f32 = 100.0;
const KM_PER_DEGREE: f32 = 111.2;
/// How densely people live in a city, on average. It gives a large city a wide area around its middle.
const PEOPLE_PER_KM2: f32 = 20_000.0;

struct City {
    number: u32,
    latitude: f32,
    longitude: f32,
    /// The square of the radius in kilometres.
    reach: f32,
    /// Where its line starts in the list.
    line: u32,
}
static LIST: Lazy<(String, Vec<City>)> = Lazy::new(|| {
    let mut text = String::new();
    let packed = &include_bytes!("places.tsv.gz")[..];
    flate2::read::GzDecoder::new(packed).read_to_string(&mut text).expect("the list of cities");
    let mut start = 0;
    let mut cities = Vec::with_capacity(32_000);
    for line in text.split_inclusive('\n') {
        let mut parts = line.split('\t');
        let mut next = || parts.next().expect("a field of a city");
        cities.push(City {
            number: next().parse().expect("number"),
            latitude: next().parse().expect("latitude"),
            longitude: next().parse().expect("longitude"),
            reach: next().parse::<f32>().expect("people") / (PEOPLE_PER_KM2 * std::f32::consts::PI),
            line: start,
        });
        start += line.len() as u32;
    }
    (text, cities)
});

pub type Position = (f64, f64);

/// A part of the map: west, south, east, north. One that crosses the date line has its west in the east.
pub type Area = [f64; 4];
pub fn area(text: &str) -> Option<Area> {
    let sides = text.split(',').map(|side| side.parse::<f64>().ok()).collect::<Option<Vec<_>>>()?;
    let area @ [west, south, east, north] = <Area>::try_from(sides).ok()?;
    let fine = [west, east].iter().all(|side| side.abs() <= 180.0) && -90.0 <= south && south <= north && north <= 90.0;
    fine.then_some(area)
}
/// The sides as parameters of a query, or nothing.
pub fn sides(area: Option<Area>) -> [Option<f64>; 4] {
    area.map_or([None; 4], |area| area.map(Some))
}

/// Zero and zero is what a camera without a signal writes; it lies in the sea off Africa.
pub fn valid((latitude, longitude): Position) -> bool {
    latitude.abs() <= 90.0 && longitude.abs() <= 180.0 && (latitude.abs() > 0.001 || longitude.abs() > 0.001)
}

/// The number of the city a position belongs to. Between two cities the larger one reaches farther.
pub fn city_at((latitude, longitude): Position) -> Option<u32> {
    let (latitude, longitude) = (latitude as f32, longitude as f32);
    let narrowing = latitude.to_radians().cos();
    let squared = |city: &City| {
        let north = (city.latitude - latitude).abs();
        if north * KM_PER_DEGREE > FARTHEST_KM {
            return None;
        }
        let east = (city.longitude - longitude).abs();
        let east = east.min(360.0 - east) * narrowing;
        let squared = (north * north + east * east) * KM_PER_DEGREE * KM_PER_DEGREE;
        (squared <= FARTHEST_KM * FARTHEST_KM).then_some(squared - city.reach)
    };
    let near = LIST.1.iter().filter_map(|city| Some((squared(city)?, city.number)));
    near.min_by(|a, b| a.0.total_cmp(&b.0)).map(|found| found.1)
}

/// The cities in a part of the map: latitude, longitude, people, and the number for `names`.
pub fn cities_in([west, south, east, north]: Area) -> impl Iterator<Item = (f64, f64, f32, u32)> {
    let within = move |longitude: f64| {
        if west <= east { (west..=east).contains(&longitude) } else { longitude >= west || longitude <= east }
    };
    let all = LIST.1.iter().map(|city| {
        (city.latitude.into(), city.longitude.into(), city.reach * PEOPLE_PER_KM2 * std::f32::consts::PI, city.number)
    });
    all.filter(move |city: &(f64, f64, f32, u32)| (south..=north).contains(&city.0) && within(city.1))
}

/// Country (two letters), English name, Korean name or nothing.
pub fn names(number: u32) -> Option<(&'static str, &'static str, &'static str)> {
    let (text, cities) = &*LIST;
    let at = cities.binary_search_by_key(&number, |city| city.number).ok()?;
    let mut parts = text[cities[at].line as usize..].lines().next()?.split('\t').skip(4);
    Some((parts.next()?, parts.next()?, parts.next()?))
}

/// What phones write into videos: `+37.5665+126.9780/`, with or without a height behind it.
pub fn in_text(bytes: &[u8]) -> Option<Position> {
    static WRITTEN: Lazy<Regex> = Lazy::new(|| {
        Regex::new(r"([+-]\d{2}\.\d{2,8})([+-]\d{3}\.\d{2,8})(?:[+-]\d{1,6}(?:\.\d{1,8})?)?(?:CRS[\w-]{1,20})?/")
            .expect("a position")
    });
    let found = WRITTEN.captures(bytes)?;
    let number = |group: usize| std::str::from_utf8(&found[group]).ok()?.parse::<f64>().ok();
    Some((number(1)?, number(2)?)).filter(|at| valid(*at))
}

/// The cities the photos of a space were taken in, with the newest photo of each.
pub fn list(config: &Config, user: &SessionUser, scope: &str) -> Result<Vec<Value>> {
    media::require(config)?;
    auth::scope_root(config, user, scope)?;
    let everyone = scope != "home" && !user.guest;
    let conn = db::open_readonly(&config.db)?;
    // With max(), SQLite takes the other columns from the row that has it.
    let rows = conn
        .prepare("SELECT place,count(DISTINCT path),path,max(COALESCE(captured_at,created)) FROM media_assets WHERE scope=?2 AND place IS NOT NULL AND (owner_id=?1 OR ?3) GROUP BY place ORDER BY 2 DESC,place")?
        .query_map(params![user.id, scope, everyone], |r| {
            Ok((r.get::<_, u32>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let known = rows.into_iter().filter_map(|(number, count, cover, newest)| {
        let (country, english, korean) = names(number)?;
        Some(json!({"id":number,"count":count,"cover":cover,"newest":newest,"country":country,"name":english,"name_ko":if korean.is_empty() { english } else { korean }}))
    });
    Ok(known.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_position_belongs_to_a_city() {
        let korean = |latitude, longitude| city_at((latitude, longitude)).and_then(names).map(|names| names.2);
        for (latitude, longitude, city) in [
            (37.5512, 126.9882, "서울"), // Namsan
            (37.4979, 127.0276, "서울"), // Gangnam station
            (37.3947, 127.1112, "성남"), // Pangyo
            (37.2636, 127.0286, "수원"),
            (35.1587, 129.1604, "부산"), // Haeundae
            (33.2496, 126.4120, "서귀포"),
            (35.6586, 139.7454, "도쿄"),
            (48.8584, 2.2945, "파리"),
        ] {
            assert_eq!(korean(latitude, longitude), Some(city));
        }
        assert_eq!(city_at((0.0, -150.0)), None, "the middle of the sea");
        assert_eq!(city_at((-16.5, -179.95)).and_then(names).map(|names| names.0), Some("FJ"), "across the date line");
        assert!(LIST.1.is_sorted_by_key(|city| city.number) && LIST.1.len() > 30_000);
        assert_eq!(names(1), None);
    }

    #[test]
    fn a_video_says_where_it_was() {
        assert_eq!(in_text(b"\0\x15\x15\xc7+37.5665+126.9780/"), Some((37.5665, 126.978)));
        assert_eq!(in_text(b"data+37.5665-122.4194+030.501/"), Some((37.5665, -122.4194)));
        for nothing in [&b"+00.0000+000.0000/"[..], b"+99.0000+000.1000/", b"+37.5665+126.9780", b""] {
            assert_eq!(in_text(nothing), None);
        }
    }
}
