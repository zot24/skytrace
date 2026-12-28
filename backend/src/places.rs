//! The places a helicopter or a light aircraft lands that `airports` does not list: the
//! heliports and small airfields of OurAirports (public domain), 66,130 of them, in
//! `data/places.tsv`, which `scripts/update-places.sh` rebuilds. The apps hold no copy, so
//! each has its name here.
//!
//! They are a table of their own, not more rows of `airports`: an `AirportId` is 16 bits
//! in the keys of the learned routes and of the prediction scores, and the two tables
//! together have more rows than that. It also keeps a heliport out of everything that
//! works on airports: no route is learned to one, nothing is predicted to one, and no
//! airliner is given one.
//!
//! `build.rs` packs the table into one block of bytes that is searched in place, so it
//! takes no heap and no time at a start:
//!
//! - a `u32`, little-endian: how many places follow
//! - the places, sorted by latitude: 20 bytes each. The latitude and the longitude as `i32`
//!   in 1/10,000 of a degree, a `u32` whose low 31 bits are where the name starts in the
//!   names and whose top bit is set for a heliport, and the ident in 8 bytes, padded with
//!   zeros. A name ends where the next place's starts.
//! - the place numbers as `u32`, sorted by ident
//! - the names, UTF-8, one after another

use crate::airports::{self, AirportId};
use crate::model::{EARTH_RADIUS_M, distance_m};

static BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/places.bin"));

const RECORD: usize = 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Heliport,
    /// A small airfield: OurAirports' `small_airport`.
    Airfield,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Heliport => "heliport",
            Kind::Airfield => "airfield",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Place {
    /// The ICAO code where the place has one, such as `EGLW`, or else OurAirports' own
    /// ident, such as `GB-0343`.
    pub ident: &'static str,
    pub kind: Kind,
    pub lat: f64,
    pub lon: f64,
    pub name: &'static str,
}

/// A place's number in the table. It changes when the table is rebuilt, so storage keeps
/// the ident.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct PlaceId(u32);

fn u32_at(at: usize) -> u32 {
    BYTES.get(at..at + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

pub fn len() -> usize {
    u32_at(0) as usize
}

fn lat_e4(i: usize) -> i32 {
    u32_at(4 + i * RECORD) as i32
}

fn lon_e4(i: usize) -> i32 {
    u32_at(8 + i * RECORD) as i32
}

fn ident(i: usize) -> &'static str {
    let cell = &BYTES[16 + i * RECORD..24 + i * RECORD];
    let len = cell.iter().position(|b| *b == 0).unwrap_or(cell.len());
    std::str::from_utf8(&cell[..len]).unwrap_or("")
}

fn kind(i: usize) -> Kind {
    if u32_at(12 + i * RECORD) >> 31 == 1 { Kind::Heliport } else { Kind::Airfield }
}

impl PlaceId {
    pub fn get(self) -> Place {
        let i = self.0 as usize;
        let names = &BYTES[4 + len() * (RECORD + 4)..];
        let start = |i: usize| if i < len() { (u32_at(12 + i * RECORD) & 0x7fff_ffff) as usize } else { names.len() };
        Place {
            ident: ident(i),
            kind: kind(i),
            lat: f64::from(lat_e4(i)) / 1e4,
            lon: f64::from(lon_e4(i)) / 1e4,
            name: names.get(start(i)..start(i + 1)).and_then(|n| std::str::from_utf8(n).ok()).unwrap_or(""),
        }
    }
}

/// The place with exactly this ident, as storage keeps it.
pub fn find_ident(code: &str) -> Option<PlaceId> {
    let n = len();
    let at = |k: usize| u32_at(4 + n * RECORD + k * 4) as usize;
    let (mut lo, mut hi) = (0, n);
    while lo < hi {
        let mid = (lo + hi) / 2;
        match ident(at(mid)).cmp(code) {
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
            std::cmp::Ordering::Equal => return Some(PlaceId(at(mid) as u32)),
        }
    }
    None
}

/// The place of `kind` nearest to a point and at most `max_km` from it, with the distance
/// in km. It reads the band of latitudes the reach covers, and works a distance out only
/// for the places whose longitude is in reach too.
pub fn nearest(lat: f64, lon: f64, max_km: f64, of: Kind) -> Option<(PlaceId, f64)> {
    let band = (max_km * 1000.0 / EARTH_RADIUS_M).to_degrees();
    let cos = (lat.abs() + band).min(90.0).to_radians().cos();
    let side = if cos > 0.05 { 2.0 * band / cos } else { 360.0 };
    let (south, north) = (((lat - band) * 1e4).floor() as i32, ((lat + band) * 1e4).ceil() as i32);
    let (mut lo, mut hi) = (0, len());
    while lo < hi {
        let mid = (lo + hi) / 2;
        if lat_e4(mid) < south { lo = mid + 1 } else { hi = mid }
    }
    (lo..len())
        .take_while(|&i| lat_e4(i) <= north)
        .filter(|&i| ((f64::from(lon_e4(i)) / 1e4 - lon + 540.0).rem_euclid(360.0) - 180.0).abs() <= side)
        .filter(|&i| kind(i) == of)
        .map(|i| {
            (PlaceId(i as u32), distance_m(lat, lon, f64::from(lat_e4(i)) / 1e4, f64::from(lon_e4(i)) / 1e4) / 1000.0)
        })
        .filter(|&(_, km)| km <= max_km)
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

/// What an aircraft can land at, by what it is.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Lands {
    /// Airports alone: an airliner, a business jet, and anything not known to be one of
    /// the other two.
    Airports,
    /// A light aircraft, a glider or an ultralight: small airfields too, never a heliport.
    Airfields,
    /// A helicopter: heliports and small airfields too.
    Anywhere,
}

impl Lands {
    /// From the type code and the ADS-B emitter category. `A1` is an aircraft under 7 t,
    /// `B1` a glider and `B4` an ultralight.
    pub fn of(type_code: Option<&str>, category: Option<&str>) -> Lands {
        if crate::model::is_rotorcraft(type_code, category) {
            Lands::Anywhere
        } else if matches!(category, Some("A1" | "B1" | "B4")) {
            Lands::Airfields
        } else {
            Lands::Airports
        }
    }
}

/// Where a leg began or ended: an airport of `airports`, or a place of this table.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stop {
    Airport(AirportId),
    Place(PlaceId),
}

impl Stop {
    pub fn airport(self) -> Option<AirportId> {
        match self {
            Stop::Airport(id) => Some(id),
            Stop::Place(_) => None,
        }
    }

    pub fn place(self) -> Option<PlaceId> {
        match self {
            Stop::Airport(_) => None,
            Stop::Place(id) => Some(id),
        }
    }

    pub fn ident(self) -> &'static str {
        match self {
            Stop::Airport(id) => id.get().ident,
            Stop::Place(id) => id.get().ident,
        }
    }

    /// Its latitude and longitude.
    pub fn position(self) -> (f64, f64) {
        match self {
            Stop::Airport(id) => (id.get().lat, id.get().lon),
            Stop::Place(id) => (id.get().lat, id.get().lon),
        }
    }

    /// Of the two a leg keeps, at most one of which is set.
    pub fn of(airport: Option<AirportId>, place: Option<PlaceId>) -> Option<Stop> {
        airport.map(Stop::Airport).or(place.map(Stop::Place))
    }

    /// The airport or place with exactly this ident, as storage keeps it.
    pub fn find_ident(ident: &str) -> Option<Stop> {
        airports::find_ident(ident).map(Stop::Airport).or_else(|| find_ident(ident).map(Stop::Place))
    }
}

/// How far each kind of place reaches.
#[derive(Clone, Copy, Debug)]
pub struct Reach {
    pub airport_km: f64,
    pub airfield_km: f64,
    pub heliport_km: f64,
}

/// The airport or place nearest to a point, of those `lands` can land at and each within
/// its reach. So a helicopter on a hospital's pad is at the pad and not at the airport
/// 4 km away, one parked on an airport's apron is at the airport, and an airliner is only
/// ever at an airport. An airport wins a tie. With the distance in km.
pub fn stop(lat: f64, lon: f64, lands: Lands, reach: Reach) -> Option<(Stop, f64)> {
    let airport = airports::nearest(lat, lon, reach.airport_km).map(|(id, km)| (Stop::Airport(id), km));
    let place = |km, kind| nearest(lat, lon, km, kind).map(|(id, km)| (Stop::Place(id), km));
    let airfield = (lands != Lands::Airports).then(|| place(reach.airfield_km, Kind::Airfield)).flatten();
    let heliport = (lands == Lands::Anywhere).then(|| place(reach.heliport_km, Kind::Heliport)).flatten();
    [airport, airfield, heliport].into_iter().flatten().min_by(|a, b| a.1.total_cmp(&b.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GROUND: Reach = Reach { airport_km: 7.0, airfield_km: 2.0, heliport_km: 0.5 };

    fn named(stop: Option<(Stop, f64)>) -> Option<&'static str> {
        stop.map(|(stop, _)| stop.ident())
    }

    #[test]
    fn the_table_packs_whole_and_finds_every_place_by_its_ident() {
        let lines: Vec<&str> = include_str!("../data/places.tsv").lines().collect();
        assert_eq!(len(), lines.len());
        assert!(len() > 60_000);
        assert_eq!(
            BYTES.len(),
            4 + len() * (RECORD + 4) + lines.iter().map(|l| l.split('\t').nth(4).unwrap().len()).sum::<usize>()
        );
        assert!((1..len()).all(|i| lat_e4(i - 1) <= lat_e4(i)), "sorted by latitude");
        for line in lines.iter().step_by(7) {
            let cols: Vec<&str> = line.split('\t').collect();
            let p = find_ident(cols[0]).unwrap_or_else(|| panic!("{}", cols[0])).get();
            assert_eq!((p.ident, p.kind == Kind::Heliport, p.name), (cols[0], cols[1] == "H", cols[4]));
            assert_eq!((format!("{:.4}", p.lat), format!("{:.4}", p.lon)), (cols[2].to_string(), cols[3].to_string()));
            assert!(airports::find(cols[0]).is_none(), "{} is an airport's ident or IATA code", cols[0]);
        }
        let royal = find_ident("GB-0343").unwrap().get();
        assert_eq!((royal.name, royal.kind), ("The Royal London Hospital Helipad", Kind::Heliport));
        assert_eq!(find_ident("EGLM").unwrap().get().kind, Kind::Airfield);
        assert_eq!((find_ident("EGLL"), find_ident(""), find_ident("gb-0343")), (None, None, None));
    }

    #[test]
    fn nearest_is_the_same_as_looking_at_every_place() {
        let all: Vec<Place> = (0..len()).map(|i| PlaceId(i as u32).get()).collect();
        for (i, a) in all.iter().enumerate().step_by(997) {
            let (lat, lon) = (a.lat + (i % 7) as f64 * 0.004 - 0.012, a.lon + (i % 5) as f64 * 0.008 - 0.016);
            for (max_km, kind) in [(0.5, Kind::Heliport), (2.0, Kind::Airfield), (3.0, Kind::Heliport)] {
                let slow = all
                    .iter()
                    .filter(|b| b.kind == kind)
                    .map(|b| distance_m(lat, lon, b.lat, b.lon) / 1000.0)
                    .filter(|km| *km <= max_km)
                    .min_by(|x, y| x.total_cmp(y));
                assert_eq!(nearest(lat, lon, max_km, kind).map(|(_, km)| km), slow, "{} {max_km}", a.ident);
            }
        }
        assert_eq!(nearest(45.0, -30.0, 50.0, Kind::Heliport), None, "mid-Atlantic");
        // Across the antimeridian: Taveuni's airfield in Fiji, at 179.87 W, from the meridian
        // under both its names.
        let fiji = |lon| nearest(-16.69, lon, 30.0, Kind::Airfield).map(|(id, _)| id.get().ident);
        assert_eq!((fiji(180.0), fiji(-180.0)), (Some("NFNM"), Some("NFNM")));
    }

    #[test]
    fn a_helicopter_stands_at_the_pad_and_an_airliner_only_ever_at_an_airport() {
        // The Royal London Hospital's helipad, 8 km from London City and in nobody's 7 km.
        let royal = (51.51791, -0.05835);
        assert_eq!(named(stop(royal.0, royal.1, Lands::Anywhere, GROUND)), Some("GB-0343"));
        assert_eq!(named(stop(royal.0, royal.1, Lands::Airfields, GROUND)), None);
        assert_eq!(named(stop(royal.0, royal.1, Lands::Airports, GROUND)), None);
        // London Heliport at Battersea, which has an ICAO code.
        assert_eq!(named(stop(51.46989, -0.17937, Lands::Anywhere, GROUND)), Some("EGLW"));
        // Adeje's heliport on Tenerife, 19 km from Tenerife South.
        assert_eq!(named(stop(28.1243, -16.7430, Lands::Anywhere, GROUND)), Some("GCAD"));
        // On Heathrow's apron every aircraft is at Heathrow.
        for lands in [Lands::Airports, Lands::Airfields, Lands::Anywhere] {
            assert_eq!(named(stop(51.4706, -0.4619, lands, GROUND)), Some("EGLL"), "{lands:?}");
        }
        // White Waltham's grass, 21 km from Heathrow: an airfield for a light aircraft and a
        // helicopter, and nowhere for an airliner.
        let waltham = (51.4952, -0.7732);
        assert_eq!(named(stop(waltham.0, waltham.1, Lands::Airfields, GROUND)), Some("EGLM"));
        assert_eq!(named(stop(waltham.0, waltham.1, Lands::Anywhere, GROUND)), Some("EGLM"));
        assert_eq!(named(stop(waltham.0, waltham.1, Lands::Airports, GROUND)), None);
        // A field with no place by it stays unnamed, whatever stands there.
        assert_eq!(named(stop(51.8056, 0.9170, Lands::Anywhere, GROUND)), None);
    }

    /// What a lookup costs, at 20,000 points by the places of the table, where the table is
    /// densest: the airport alone, as before this table, and then a helicopter's stop.
    #[test]
    #[ignore = "timing: cargo test --release places_cost -- --ignored --nocapture"]
    fn places_cost() {
        let points: Vec<(f64, f64)> = (0..len())
            .step_by(len() / 20_000)
            .map(|i| PlaceId(i as u32).get())
            .map(|p| (p.lat + 0.003, p.lon - 0.004))
            .collect();
        let time = |what: &str, look: &dyn Fn(f64, f64) -> bool| {
            let start = std::time::Instant::now();
            let found = points.iter().filter(|p| look(p.0, p.1)).count();
            let ns = start.elapsed().as_nanos() / points.len() as u128;
            println!("{what}: {ns} ns a lookup, {found} of {} found", points.len());
        };
        time("airport within 7 km", &|lat, lon| airports::nearest(lat, lon, 7.0).is_some());
        time("an airliner's stop on the ground", &|lat, lon| stop(lat, lon, Lands::Airports, GROUND).is_some());
        time("a light aircraft's stop on the ground", &|lat, lon| stop(lat, lon, Lands::Airfields, GROUND).is_some());
        time("a helicopter's stop on the ground", &|lat, lon| stop(lat, lon, Lands::Anywhere, GROUND).is_some());
        let air = Reach { airport_km: 5.0, airfield_km: 3.0, heliport_km: 1.0 };
        time("a helicopter's stop on an approach", &|lat, lon| stop(lat, lon, Lands::Anywhere, air).is_some());
        println!("{} places in {} bytes, none of them on the heap", len(), BYTES.len());
    }

    #[test]
    fn what_lands_where_follows_the_type_and_the_category() {
        assert_eq!(Lands::of(Some("EC35"), None), Lands::Anywhere);
        assert_eq!(Lands::of(None, Some("A7")), Lands::Anywhere);
        assert_eq!(Lands::of(Some("C172"), Some("A1")), Lands::Airfields);
        assert_eq!(Lands::of(None, Some("B1")), Lands::Airfields);
        assert_eq!(Lands::of(Some("C172"), None), Lands::Airports, "not known to be light");
        assert_eq!(Lands::of(Some("A320"), Some("A3")), Lands::Airports);
        assert_eq!(Lands::of(None, None), Lands::Airports);
    }
}
