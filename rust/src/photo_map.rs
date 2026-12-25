//! Photos on a map. The page draws the map from outlines it has (`web/world-map-r300.json`) and asks here
//! what lies in the part it shows; so no map service learns where anybody has been.
use crate::{
    auth::{self, SessionUser},
    config::Config,
    db, media,
    photo_library::CHOSEN,
    places::{self, Area, Position},
};
use anyhow::Result;
use rusqlite::params;
use serde_json::{Value, json};
use std::collections::HashMap;

/// Pixels between two pictures, and between two names of cities.
const APART: f64 = 64.0;
const NAMES_APART: f64 = 150.0;
/// How many people a city must have to be named on a map of the whole world. Closer, fewer are enough.
const PEOPLE: f64 = 2_000_000.0;
/// How many pictures one answer has. A large screen shows about 300.
const MOST: usize = 500;
const CLOSEST_ZOOM: f64 = 18.0;

/// Where a position is on the map (Mercator), in pixels: at zoom 0 the world is 256 wide.
fn pixels((latitude, longitude): Position, zoom: f64) -> (f64, f64) {
    let size = 256.0 * zoom.exp2();
    let north = latitude.clamp(-85.0, 85.0).to_radians().tan().asinh() / std::f64::consts::PI;
    ((longitude + 180.0) / 360.0 * size, (1.0 - north) / 2.0 * size)
}
fn square((x, y): (f64, f64), side: f64) -> (i64, i64) {
    ((x / side).floor() as i64, (y / side).floor() as i64)
}

/// A longitude, and whether it is past the date line, seen from where the map begins (see `unroll`). It stays
/// the number that is stored: with 360 added and taken away again, a photo may no longer lie in its own area.
type Side = (bool, f64);
fn unrolled((past, longitude): Side) -> f64 {
    if past { longitude + 360.0 } else { longitude }
}

#[derive(Clone, Copy)]
struct Part {
    west: Side,
    south: f64,
    east: Side,
    north: f64,
}
impl Part {
    fn with(self, other: Part) -> Part {
        Part {
            west: if other.west < self.west { other.west } else { self.west },
            south: self.south.min(other.south),
            east: if other.east > self.east { other.east } else { self.east },
            north: self.north.max(other.north),
        }
    }
    fn touches(&self, other: &Part) -> bool {
        self.west <= other.east && other.west <= self.east && self.south <= other.north && other.south <= self.north
    }
    /// West is more than east when the date line lies between them.
    fn area(&self) -> Area {
        [self.west.1, self.south, self.east.1, self.north]
    }
}

/// Photos so close together that one picture stands for them.
struct Group {
    count: u64,
    /// Sums, for the middle.
    latitude: f64,
    longitude: f64,
    part: Part,
    newest: i64,
    cover: String,
    place: Option<u32>,
}
impl Group {
    fn one((latitude, longitude): Position, newest: i64, cover: String, place: Option<u32>) -> Self {
        let (side, count) = ((false, longitude), 1);
        let part = Part { west: side, south: latitude, east: side, north: latitude };
        Self { count, latitude, longitude, part, newest, cover, place }
    }
    fn middle(&self) -> Position {
        (self.latitude / self.count as f64, self.longitude / self.count as f64)
    }
    fn join(&mut self, other: Group) {
        self.count += other.count;
        self.latitude += other.latitude;
        self.longitude += other.longitude;
        self.part = self.part.with(other.part);
        if other.newest > self.newest {
            (self.newest, self.cover, self.place) = (other.newest, other.cover, other.place);
        }
    }
}
/// Moves the seam of the map from the date line to where the widest part without photos is, so that nobody
/// has to think of it while grouping.
fn unroll(photos: &mut [Group]) {
    let mut all = photos.iter().map(|photo| photo.longitude).collect::<Vec<_>>();
    all.sort_by(f64::total_cmp);
    let (Some(first), Some(last)) = (all.first(), all.last()) else { return };
    let round_the_back = first + 360.0 - last;
    let widest = all.windows(2).map(|two| (two[1] - two[0], two[1])).max_by(|a, b| a.0.total_cmp(&b.0));
    let Some((_, start)) = widest.filter(|gap| gap.0 > round_the_back) else { return };
    for photo in photos.iter_mut().filter(|photo| photo.longitude < start) {
        (photo.part.west.0, photo.part.east.0) = (true, true);
        photo.longitude = unrolled(photo.part.west);
    }
}

/// First by squares, then what stands next to a larger group joins it: a square can end in the middle of a
/// town. The areas never overlap, because opening one must show the photos that were counted.
fn grouped(photos: impl Iterator<Item = Group>, zoom: f64) -> Vec<Group> {
    let mut squares = HashMap::<(i64, i64), Group>::new();
    for photo in photos {
        match squares.entry(square(pixels(photo.middle(), zoom), APART)) {
            std::collections::hash_map::Entry::Occupied(mut group) => group.get_mut().join(photo),
            std::collections::hash_map::Entry::Vacant(free) => _ = free.insert(photo),
        }
    }
    let mut order = squares.keys().copied().collect::<Vec<_>>();
    order.sort_by_key(|at| (std::cmp::Reverse(squares[at].count), *at));
    let mut kept = HashMap::<(i64, i64), (f64, f64)>::new();
    let near = |(column, row): (i64, i64), far: i64| {
        (-far..=far).flat_map(move |right| (-far..=far).map(move |down| (column + right, row + down)))
    };
    for at in &order {
        let (x, y) = pixels(squares[at].middle(), zoom);
        let away = |other: &(i64, i64)| kept.get(other).map(|middle| (middle.0 - x).hypot(middle.1 - y));
        let close = near(*at, 1).filter(|other| away(other).is_some_and(|away| away < APART * 0.8)).find(|other| {
            // A group reaches one square around its own at most, so only those two away can be in between.
            let both = squares[at].part.with(squares[other].part);
            let mut others = near(*other, 2).filter(|third| third != at && third != other);
            !others.any(|third| squares.get(&third).is_some_and(|third| third.part.touches(&both)))
        });
        if let Some(other) = close {
            let group = squares.remove(at).expect("a group of its own");
            squares.get_mut(&other).expect("a kept group").join(group);
        } else {
            kept.insert(*at, (x, y));
        }
    }
    order.into_iter().filter_map(|at| squares.remove(&at)).collect()
}

/// The photos in a part of the map, or everywhere, and the larger cities there to find one's way.
pub fn map(config: &Config, user: &SessionUser, scope: &str, area: Option<Area>, zoom: f64) -> Result<Value> {
    media::require(config)?;
    auth::scope_root(config, user, scope)?;
    let everyone = scope != "home" && !user.guest;
    let zoom = if zoom.is_finite() { zoom.clamp(0.0, CLOSEST_ZOOM) } else { 0.0 };
    let conn = db::open_readonly(&config.db)?;
    let [west, south, east, north] = places::sides(area);
    // A path is there once for everyone who added it. With max(), SQLite takes the other columns from its row.
    let mut photos = conn
        .prepare(&format!("SELECT latitude,longitude,path,place,max(COALESCE(captured_at,created)) FROM media_assets WHERE {CHOSEN} AND latitude IS NOT NULL AND longitude IS NOT NULL GROUP BY path"))?
        .query_map(params![user.id, scope, everyone, "", 0, west, south, east, north], |r| {
            Ok(Group::one((r.get(0)?, r.get(1)?), r.get(4)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let total = photos.len();
    unroll(&mut photos);
    let whole = photos.iter().map(|photo| photo.part).reduce(Part::with).map(|part| part.area());
    let mut groups = grouped(photos.into_iter(), zoom);
    groups.sort_by_key(|group| std::cmp::Reverse(group.count));
    groups.truncate(MOST);
    let named = |number: Option<u32>| {
        number
            .and_then(places::names)
            .map_or(("", ""), |(_, english, korean)| (english, if korean.is_empty() { english } else { korean }))
    };
    let groups = groups.into_iter().map(|group| {
        let ((latitude, longitude), (name, name_ko)) = (group.middle(), named(group.place));
        let longitude = if longitude > 180.0 { longitude - 360.0 } else { longitude };
        json!({"count":group.count,"latitude":latitude,"longitude":longitude,"area":group.part.area(),"cover":group.cover,"newest":group.newest,"name":name,"name_ko":name_ko})
    });
    let mut largest = HashMap::<(i64, i64), (f64, f64, f32, u32)>::new();
    let enough = (PEOPLE / zoom.exp2()) as f32;
    for city in area.into_iter().flat_map(places::cities_in).filter(|city| city.2 >= enough) {
        let best = largest.entry(square(pixels((city.0, city.1), zoom), NAMES_APART)).or_insert(city);
        if city.2 > best.2 {
            *best = city;
        }
    }
    let mut cities = largest.into_values().collect::<Vec<_>>();
    cities.sort_by(|a, b| b.2.total_cmp(&a.2));
    cities.truncate(MOST);
    let cities = cities.into_iter().map(|(latitude, longitude, _, number)| {
        let (name, name_ko) = named(Some(number));
        json!({"latitude":latitude,"longitude":longitude,"name":name,"name_ko":name_ko})
    });
    Ok(
        json!({"v":1,"total":total,"area":whole,"groups":groups.collect::<Vec<_>>(),"cities":cities.collect::<Vec<_>>()}),
    )
}

#[cfg(test)]
#[path = "photo_map_tests.rs"]
mod tests;
