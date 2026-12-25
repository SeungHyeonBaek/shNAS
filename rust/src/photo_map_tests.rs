use super::*;

fn photo(latitude: f64, longitude: f64, newest: i64) -> Group {
    Group::one((latitude, longitude), newest, format!("{newest}.jpg"), None)
}
const SEOUL: Position = (37.5665, 126.978);
const SUWON: Position = (37.2636, 127.0286);
const PARIS: Position = (48.8566, 2.3522);

#[test]
fn what_is_close_together_is_one_picture() {
    let photos = || [SEOUL, SUWON, SEOUL, PARIS].into_iter().zip(1..).map(|((a, b), newest)| photo(a, b, newest));
    let counts = |zoom| grouped(photos(), zoom).iter().map(|group| group.count).collect::<Vec<_>>();
    assert_eq!(counts(0.0), [3, 1], "even with the whole world on a stamp");
    assert_eq!(counts(10.0), [2, 1, 1]);
    let korea = &grouped(photos(), 4.0)[0];
    assert_eq!((korea.newest, korea.cover.as_str()), (3, "3.jpg"), "the newest one is shown");
    assert_eq!(korea.part.area(), [SEOUL.1, SUWON.0, SUWON.1, SEOUL.0]);
    // Two that a line of the squares runs between, at any zoom.
    for zoom in 0..18 {
        let zoom = f64::from(zoom);
        let beside = 5.0 / (256.0 * zoom.exp2()) * 360.0;
        let number = grouped([photo(10.0, -beside, 1), photo(10.0, beside, 2)].into_iter(), zoom).len();
        assert_eq!(number, 1, "{zoom}");
    }
}

#[test]
fn an_area_is_read_strictly() {
    assert_eq!(places::area("126.5,37,127.5,38"), Some([126.5, 37.0, 127.5, 38.0]));
    assert!(places::area("170,-20,-170,0").is_some(), "across the date line");
    for wrong in [
        "",
        "1,2,3",
        "1,2,3,4,5",
        "a,b,c,d",
        "0,10,1,9",
        "-181,0,0,1",
        "0,-91,1,0",
        "NaN,0,1,1",
        "0,NaN,1,1",
        "0,0,inf,1",
    ] {
        assert_eq!(places::area(wrong), None, "{wrong}");
    }
}

#[test]
fn an_opened_group_has_the_photos_that_were_counted() {
    // The same numbers every time, spread over a town, with some spots that many share.
    let mut seed = 7u64;
    let mut next = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 40) as f64 / (1u64 << 24) as f64
    };
    let spots = (0..600).map(|_| (37.3 + next() * 0.5, 126.7 + next() * 0.6)).collect::<Vec<_>>();
    for zoom in [6.0, 8.5, 9.5, 11.0] {
        let groups = grouped(spots.iter().zip(1..).map(|((a, b), newest)| photo(*a, *b, newest)), zoom);
        assert_eq!(groups.iter().map(|group| group.count).sum::<u64>(), 600);
        for group in &groups {
            let [west, south, east, north] = group.part.area();
            let inside = |spot: &&Position| (south..=north).contains(&spot.0) && (west..=east).contains(&spot.1);
            assert_eq!(spots.iter().filter(inside).count() as u64, group.count, "{zoom}");
        }
        for (number, group) in groups.iter().enumerate() {
            assert!(groups[..number].iter().all(|other| !other.part.touches(&group.part)));
        }
    }
}

#[test]
fn the_date_line_is_no_border() {
    let grouped = |places: &[Position], zoom| {
        let mut photos = places.iter().zip(1..).map(|((a, b), newest)| photo(*a, *b, newest)).collect::<Vec<_>>();
        unroll(&mut photos);
        let groups = super::grouped(photos.into_iter(), zoom);
        groups.iter().map(|group| (group.count, group.part.area())).collect::<Vec<_>>()
    };
    let taveuni = [(-16.8, 179.98), (-16.9, -179.95)];
    assert_eq!(grouped(&taveuni, 8.0), [(2, [179.98, -16.9, -179.95, -16.8])]);
    assert_eq!(grouped(&[taveuni[0], taveuni[1], SEOUL, PARIS], 5.0).len(), 3);
    assert_eq!(grouped(&[SEOUL], 5.0), [(1, [SEOUL.1, SEOUL.0, SEOUL.1, SEOUL.0])]);
    // The numbers come back as they were stored: this one is another after adding and taking away 360.
    let (tokyo, new_york) = ((35.68, 139.69), (40.758, -73.9857));
    let alone = |(latitude, longitude): Position| (1, [longitude, latitude, longitude, latitude]);
    assert_eq!(grouped(&[tokyo, new_york], 3.0), [alone(tokyo), alone(new_york)]);
    assert_eq!(grouped(&[(0.0, 179.9), (0.0, -180.0)], 3.0), [(2, [179.9, 0.0, -180.0, 0.0])]);
    unroll(&mut []);
}
