//! The airports a flight can start or end at: the large and medium airports of
//! OurAirports (public domain), as the web app's `public/airports.json` lists them.
//! `data/airports.tsv` keeps only an ident, an IATA code and a position for each, since the
//! apps hold the names. `scripts/update-airports.sh` rebuilds it.

use std::sync::OnceLock;

use crate::model::{EARTH_RADIUS_M, distance_m};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Airport {
    /// The ICAO code where the airport has one, such as `EGLL`, or else OurAirports' own
    /// ident, such as `AR-0767`.
    pub ident: &'static str,
    /// Empty when the airport has none.
    pub iata: &'static str,
    pub lat: f64,
    pub lon: f64,
}

/// An index into `all()`. It changes when the table is rebuilt, so storage keeps the ident.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct AirportId(u16);

impl AirportId {
    /// Its place in the table, for a key that sorts by airport.
    pub fn index(self) -> u16 {
        self.0
    }

    /// The airport at a place `index` gave, in the same table.
    pub fn from_index(index: u16) -> AirportId {
        AirportId(index)
    }

    pub fn get(self) -> &'static Airport {
        &table().by_ident[usize::from(self.0)]
    }
}

struct Table {
    /// Sorted by ident, as the file is.
    by_ident: Vec<Airport>,
    /// Every airport's position and id, sorted by latitude, so a search reads one band.
    by_lat: Vec<(f64, f64, AirportId)>,
}

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut by_ident: Vec<Airport> = include_str!("../data/airports.tsv")
            .lines()
            .filter_map(|line| {
                let mut cols = line.split('\t');
                let (ident, iata) = (cols.next()?, cols.next()?);
                let (lat, lon) = (cols.next()?.parse().ok()?, cols.next()?.parse().ok()?);
                Some(Airport { ident, iata, lat, lon })
            })
            .collect();
        by_ident.sort_unstable_by_key(|a| a.ident);
        by_ident.truncate(usize::from(u16::MAX));
        let mut by_lat: Vec<(f64, f64, AirportId)> =
            by_ident.iter().enumerate().map(|(i, a)| (a.lat, a.lon, AirportId(i as u16))).collect();
        by_lat.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        Table { by_ident, by_lat }
    })
}

pub fn all() -> &'static [Airport] {
    &table().by_ident
}

/// The airport with this ident or IATA code, ignoring case. An ident wins over an IATA code.
pub fn find(code: &str) -> Option<AirportId> {
    let code = code.trim().to_ascii_uppercase();
    let t = table();
    let by_ident = t.by_ident.binary_search_by(|a| a.ident.cmp(code.as_str())).ok();
    let i = by_ident.or_else(|| t.by_ident.iter().position(|a| !a.iata.is_empty() && a.iata == code))?;
    Some(AirportId(i as u16))
}

/// The airport with exactly this ident, as storage keeps it.
pub fn find_ident(ident: &str) -> Option<AirportId> {
    table().by_ident.binary_search_by(|a| a.ident.cmp(ident)).ok().map(|i| AirportId(i as u16))
}

/// The airport nearest to a place and at most `max_km` from it, with the distance in km.
pub fn nearest(lat: f64, lon: f64, max_km: f64) -> Option<(AirportId, f64)> {
    reached(lat, lon, max_km).min_by(|a, b| a.1.total_cmp(&b.1))
}

/// Whether any airport is at most `max_km` from a place. It stops at the first one found.
pub fn within(lat: f64, lon: f64, max_km: f64) -> bool {
    reached(lat, lon, max_km).next().is_some()
}

/// The airports at most `max_km` from a place, each with its distance in km, from south to
/// north.
fn reached(lat: f64, lon: f64, max_km: f64) -> impl Iterator<Item = (AirportId, f64)> {
    let t = table();
    let band = (max_km * 1000.0 / EARTH_RADIUS_M).to_degrees();
    let from = t.by_lat.partition_point(|&(l, _, _)| l < lat - band);
    // Most of a band is far to the east or west. Twice the reach in longitude, at the band's
    // higher latitude, leaves those out before any distance is worked out. Near a pole a
    // degree of longitude is short, and nothing is left out.
    let cos = (lat.abs() + band).min(90.0).to_radians().cos();
    let side = if cos > 0.05 { 2.0 * band / cos } else { 360.0 };
    t.by_lat[from..]
        .iter()
        .take_while(move |&&(l, _, _)| l <= lat + band)
        .filter(move |&&(_, airport_lon, _)| ((airport_lon - lon + 540.0).rem_euclid(360.0) - 180.0).abs() <= side)
        .map(move |&(l, airport_lon, id)| (id, distance_m(lat, lon, l, airport_lon) / 1000.0))
        .filter(move |&(_, km)| km <= max_km)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_parses_whole_and_finds_airports_by_either_code() {
        let lines = include_str!("../data/airports.tsv").lines().count();
        assert_eq!(all().len(), lines);
        assert!(lines > 5_000);
        assert!(all().windows(2).all(|w| w[0].ident < w[1].ident), "idents are sorted and unique");
        let lhr = find("egll").unwrap();
        assert_eq!((lhr.get().ident, lhr.get().iata), ("EGLL", "LHR"));
        assert_eq!(find("LHR"), Some(lhr));
        assert_eq!(find(" bcn ").map(|a| a.get().ident), Some("LEBL"));
        assert_eq!(find("ZZZZ"), None);
        assert_eq!(find(""), None);
    }

    #[test]
    fn nearest_picks_the_closest_airport_within_the_distance() {
        // Heathrow's northern runway, 1.2 km from the reference point.
        let (id, km) = nearest(51.4775, -0.4614, 7.0).unwrap();
        assert_eq!(id.get().ident, "EGLL");
        assert!((0.5..1.5).contains(&km), "{km}");
        // Mid-Atlantic, and a place 20 km from Heathrow with a 7 km reach.
        assert_eq!(nearest(45.0, -30.0, 15.0), None);
        assert_eq!((within(45.0, -30.0, 500.0), within(45.0, -30.0, 1_000.0)), (false, true), "the Azores");
        assert_eq!((within(51.65, -0.46, 7.0), within(51.65, -0.46, 25.0)), (false, true));
        assert_eq!(nearest(51.65, -0.46, 7.0), None);
        // What the longitude test leaves out is never the answer: the same as looking at all.
        for (i, a) in all().iter().enumerate().step_by(13) {
            let (lat, lon) = (a.lat + (i % 7) as f64 * 0.02 - 0.06, a.lon + (i % 5) as f64 * 0.04 - 0.08);
            for max_km in [7.0, 15.0] {
                let slow = all()
                    .iter()
                    .map(|b| distance_m(lat, lon, b.lat, b.lon) / 1000.0)
                    .filter(|km| *km <= max_km)
                    .min_by(|x, y| x.total_cmp(y));
                assert_eq!(nearest(lat, lon, max_km).map(|(_, km)| km), slow, "{} {max_km}", a.ident);
            }
        }
        // Across the antimeridian: Labasa, Fiji, at 179.34 E, from 70 km east of it at 180 and
        // from just past it, where the longitudes differ by almost 360.
        assert_eq!(nearest(-16.4667, 180.0, 80.0).map(|(id, _)| id.get().ident), Some("NFNL"));
        assert_eq!(nearest(-16.4667, -179.99, 80.0).map(|(id, _)| id.get().ident), Some("NFNL"));
        // Every airport is its own nearest.
        for a in all().iter().step_by(97) {
            let (id, km) = nearest(a.lat, a.lon, 1.0).unwrap();
            assert!(km < 0.01 || id.get().ident == a.ident, "{} got {}", a.ident, id.get().ident);
        }
    }
}
