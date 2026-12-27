//! Published routes by callsign: the routes table of
//! [VRS standing data](https://github.com/vradarserver/standing-data) (CC0), from the
//! snapshot in `data/vrs-routes.txt.gz`, which `scripts/update-vrs-routes.sh` writes. The
//! apps hold no copy: they ask `/v1/routes/{callsign}`. People keep the data
//! by hand, so a route in it can be years old. It says where a callsign is meant to fly, and
//! nothing here is observed.
//!
//! `build.rs` packs it into one block of bytes that is searched in place, so it takes no
//! heap and no time at a start:
//!
//! - 10 bytes: the snapshot's date, `2026-10-24`
//! - three `u32`, little-endian: how many airports, airlines and records follow
//! - the airports: 4 bytes each, an ident as VRS writes it, padded with spaces
//! - the airlines, sorted: 3 letters, a zero byte, and the `u32` index of the first record
//! - the records, sorted by callsign within an airline: 6 bytes each, little-endian. From
//!   the top bit: 21 bits of the callsign's rest in base 37, then 13 and 13 bits for the
//!   airports the step leaves and reaches, as indexes into the airports above.
//!
//! A route with a stop in between is one record per step, and the records of one callsign
//! lie in the route's order: `A-B-A` is `A-B` and then `B-A`. The order is where the records
//! lie and takes no bits. An airport that `data/airports.tsv` lacks is kept by its ident, so
//! [`stops`] can name every stop, while [`steps`] gives only the steps between two airports
//! of that table.

use std::sync::OnceLock;

use crate::airports::{self, AirportId};

static BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/standing_routes.bin"));

const HEADER: usize = 10 + 3 * 4;
const AIRPORT: usize = 4;
const AIRLINE: usize = 8;
const RECORD: usize = 6;

struct Table {
    /// The id of each airport of the block, or `None` for one the airports table lacks.
    airports: Vec<Option<AirportId>>,
    airlines: &'static [u8],
    records: &'static [u8],
}

fn u32_at(bytes: &[u8], at: usize) -> usize {
    bytes.get(at..at + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
}

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| {
        let (n_airports, n_airlines, n_records) = (u32_at(BYTES, 10), u32_at(BYTES, 14), u32_at(BYTES, 18));
        let airlines_at = HEADER + n_airports * AIRPORT;
        let records_at = airlines_at + n_airlines * AIRLINE;
        if BYTES.len() != records_at + n_records * RECORD {
            return Table { airports: Vec::new(), airlines: &[], records: &[] };
        }
        let airports = BYTES[HEADER..airlines_at]
            .as_chunks::<AIRPORT>()
            .0
            .iter()
            .map(|ident| airports::find(std::str::from_utf8(ident).ok()?.trim_end()))
            .collect();
        Table { airports, airlines: &BYTES[airlines_at..records_at], records: &BYTES[records_at..] }
    })
}

/// The date of the snapshot, such as `2026-10-24`, or `None` when the build had none.
pub fn as_of() -> Option<&'static str> {
    BYTES.get(..10).and_then(|d| std::str::from_utf8(d).ok()).map(str::trim_end).filter(|d| !d.is_empty())
}

/// How many steps the table holds.
pub fn len() -> usize {
    table().records.len() / RECORD
}

/// A callsign as the table keys it: the airline's three letters, and the rest as a number.
/// The rest is 1 to 4 digits and letters that start with a digit, after the leading zeros
/// of its number are dropped, as `search::Key::canon` drops them: `IBE0317` is `IBE317`.
/// `None` for anything else, such as a registration flown as a callsign.
pub fn key(callsign: &str) -> Option<([u8; 3], u32)> {
    let b = callsign.trim().as_bytes();
    if b.len() < 4 || !b[..3].iter().all(u8::is_ascii_uppercase) {
        return None;
    }
    Some(([b[0], b[1], b[2]], rest_code(&b[3..])?))
}

/// The same function as `rest_code` in `build.rs`.
fn rest_code(b: &[u8]) -> Option<u32> {
    if b.is_empty() || !b[0].is_ascii_digit() || !b.iter().all(|c| c.is_ascii_digit() || c.is_ascii_uppercase()) {
        return None;
    }
    let zeros = b.iter().take_while(|&&c| c == b'0').count();
    let keep = if b.get(zeros).is_some_and(u8::is_ascii_digit) { zeros } else { zeros - 1 };
    let b = &b[keep..];
    if b.len() > 4 {
        return None;
    }
    let digit = |c: u8| u32::from(if c.is_ascii_digit() { c - b'0' + 1 } else { c - b'A' + 11 });
    Some((0..4).fold(0, |code, i| code * 37 + b.get(i).map_or(0, |&c| digit(c))))
}

fn record(records: &[u8], i: usize) -> u64 {
    let b = &records[i * RECORD..(i + 1) * RECORD];
    u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], 0, 0])
}

/// The first index from `lo` up to `hi` at which `reached` holds, when it holds from there on.
fn first(mut lo: usize, mut hi: usize, reached: impl Fn(usize) -> bool) -> usize {
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if reached(mid) { hi = mid } else { lo = mid + 1 }
    }
    lo
}

/// One stop of a published route: the ident VRS gives it, and the airport when
/// `data/airports.tsv` has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stop {
    pub ident: &'static str,
    pub airport: Option<AirportId>,
}

/// The records of a callsign, in the route's order.
fn records_of(callsign: &str) -> Vec<u64> {
    let t = table();
    let Some((airline, rest)) = key(callsign) else { return Vec::new() };
    let airlines = t.airlines.len() / AIRLINE;
    let entry = |i: usize| &t.airlines[i * AIRLINE..(i + 1) * AIRLINE];
    let at = first(0, airlines, |i| entry(i)[..3] >= airline[..]);
    if at == airlines || entry(at)[..3] != airline[..] {
        return Vec::new();
    }
    let from = u32_at(entry(at), 4);
    let to = if at + 1 < airlines { u32_at(entry(at + 1), 4) } else { t.records.len() / RECORD };
    let rest = u64::from(rest);
    let lo = first(from, to, |i| record(t.records, i) >> 26 >= rest);
    (lo..to).map(|i| record(t.records, i)).take_while(|r| r >> 26 == rest).collect()
}

fn airport(index: u64) -> Option<AirportId> {
    table().airports.get((index & 0x1fff) as usize).copied().flatten()
}

fn stop(index: u64) -> Stop {
    let at = HEADER + (index & 0x1fff) as usize * AIRPORT;
    let ident = BYTES.get(at..at + AIRPORT).and_then(|b| std::str::from_utf8(b).ok()).map_or("", str::trim_end);
    Stop { ident, airport: airport(index) }
}

/// The steps published for a callsign, as `(from, to)`, in the route's order: one for a
/// direct route, one per leg for a route with stops. A step to or from an airport that is
/// not in `data/airports.tsv` is left out, and a step the route flies twice is listed once,
/// where it first comes.
pub fn steps(callsign: &str) -> Vec<(AirportId, AirportId)> {
    let mut steps = Vec::new();
    for step in records_of(callsign).into_iter().filter_map(|r| Some((airport(r >> 13)?, airport(r)?))) {
        if !steps.contains(&step) {
            steps.push(step);
        }
    }
    steps
}

/// The stops published for a callsign, in the route's order, every one of them: `A-B-A` is
/// three stops. Empty when nothing is published.
pub fn stops(callsign: &str) -> Vec<Stop> {
    let records = records_of(callsign);
    let mut stops: Vec<Stop> = records.first().map(|r| stop(r >> 13)).into_iter().collect();
    stops.extend(records.iter().map(|r| stop(*r)));
    stops
}

/// Where the callsign's published route goes next from `origin`. `None` when the route
/// does not call there, or leaves it for two places.
pub fn next_stop(callsign: &str, origin: AirportId) -> Option<AirportId> {
    let mut from_here = steps(callsign).into_iter().filter(|(from, _)| *from == origin);
    let (_, to) = from_here.next()?;
    from_here.next().is_none().then_some(to)
}

/// The two ends of a callsign's published route when it is one direct flight.
pub fn direct(callsign: &str) -> Option<(AirportId, AirportId)> {
    let steps = steps(callsign);
    (steps.len() == 1).then(|| steps[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ident(a: AirportId) -> &'static str {
        a.get().ident
    }

    #[test]
    fn the_table_is_built_in_and_finds_a_route_by_callsign() {
        assert!(len() > 600_000, "{} steps: was data/vrs-routes.txt.gz there at the build?", len());
        assert_eq!(BYTES.len(), HEADER + table().airports.len() * 4 + table().airlines.len() + table().records.len());
        assert!(as_of().is_some_and(|d| d.len() == 10 && d.starts_with("20")), "{:?}", as_of());
        let known = table().airports.iter().filter(|a| a.is_some()).count();
        assert!(known > 3_000 && known < table().airports.len(), "{known} of {} airports", table().airports.len());
        // The first lines of the snapshot: AAE127 is EBLG-VHHH, and AAE124 stops on the way.
        let pairs = |cs: &str| -> Vec<_> { steps(cs).into_iter().map(|(a, b)| (ident(a), ident(b))).collect() };
        assert_eq!(pairs("AAE127"), [("EBLG", "VHHH")]);
        assert_eq!(pairs("AAE124"), [("VHHH", "UACC"), ("UACC", "EBLG")]);
        let find = |code: &str| airports::find(code).unwrap();
        assert_eq!(direct("AAE127").map(|(a, b)| (ident(a), ident(b))), Some(("EBLG", "VHHH")));
        assert_eq!(direct("AAE124"), None);
        assert_eq!(next_stop("AAE124", find("VHHH")).map(ident), Some("UACC"));
        assert_eq!(next_stop("AAE124", find("UACC")).map(ident), Some("EBLG"));
        assert_eq!(next_stop("AAE124", find("EBLG")), None);
        assert_eq!(next_stop("AAE127", find("VHHH")), None, "the way back has another number");
    }

    #[test]
    fn a_route_keeps_the_order_of_its_stops() {
        let idents = |cs: &str| -> Vec<_> { stops(cs).into_iter().map(|s| s.ident).collect() };
        let pairs = |cs: &str| -> Vec<_> { steps(cs).into_iter().map(|(a, b)| (ident(a), ident(b))).collect() };
        assert_eq!(idents("AAE127"), ["EBLG", "VHHH"]);
        assert_eq!(idents("AAE124"), ["VHHH", "UACC", "EBLG"]);
        assert_eq!(idents("UAL1398"), ["KCOS", "KORD", "KATL"]);
        // Out and back: sorted by airport, the steps read Atlanta, Dallas, Atlanta.
        assert_eq!(idents("AAL1008"), ["KDFW", "KATL", "KDFW"]);
        assert_eq!(pairs("AAL1008"), [("KDFW", "KATL"), ("KATL", "KDFW")]);
        assert_eq!(idents("GABCD"), [] as [&str; 0]);
        // Over every route: the stops are one more than the records, each step starts where
        // the one before ended, and a stop without an airport still has its ident.
        let t = table();
        let (mut routes, mut unknown) = (0, 0);
        let airlines = t.airlines.len() / AIRLINE;
        for a in 0..airlines {
            let from = u32_at(&t.airlines[a * AIRLINE..], 4);
            let to = if a + 1 < airlines { u32_at(&t.airlines[(a + 1) * AIRLINE..], 4) } else { len() };
            for i in from..to {
                let r = record(t.records, i);
                if i > from && record(t.records, i - 1) >> 26 == r >> 26 {
                    assert_eq!(r >> 13 & 0x1fff, record(t.records, i - 1) & 0x1fff, "record {i}");
                } else {
                    routes += 1;
                }
                let s = stop(r);
                assert!((1..=4).contains(&s.ident.len()), "record {i}");
                unknown += usize::from(s.airport.is_none());
            }
        }
        assert!(routes > 600_000 && unknown > 0, "{routes} routes, {unknown} stops without an airport");
        // One with a stop the airports table lacks: the stop is named, and no step touches it.
        let odd = (0..len()).map(|i| record(t.records, i)).find(|r| airport(*r).is_none()).unwrap();
        assert_eq!(stop(odd).airport, None);
    }

    #[test]
    fn a_callsign_is_keyed_by_its_airline_and_its_number_without_leading_zeros() {
        assert_eq!(key("IBE0317"), key("IBE317"));
        assert_eq!(key(" IBE317 "), key("IBE317"));
        assert_eq!(key("IBE0000"), key("IBE0"));
        assert_eq!(key("IBE00AB"), key("IBE0AB"));
        assert_ne!(key("IBE317"), key("IBE3170"));
        assert_ne!(key("IBE31"), key("IBE310"));
        assert_ne!(key("EZY12KP"), key("EZY12K"));
        assert!(key("EZY12KP").is_some());
        // Registrations, short names, and a rest of five.
        for not in ["GABCD", "N123AB", "RYR", "RY1234", "IBE12345", "IBE-12", "ibe317", ""] {
            assert_eq!(key(not), None, "{not}");
        }
        assert_eq!(steps("GABCD"), []);
        assert_eq!(steps("ZZZ9999"), []);
        // Every callsign of an airline's block is found again: the search agrees with the sort.
        let t = table();
        for i in (0..len()).step_by(997) {
            let r = record(t.records, i);
            let airline = (0..t.airlines.len() / AIRLINE)
                .rev()
                .map(|a| &t.airlines[a * AIRLINE..(a + 1) * AIRLINE])
                .find(|a| u32_at(a, 4) <= i)
                .unwrap();
            let mut rest = r >> 26;
            let mut text = Vec::new();
            for _ in 0..4 {
                let d = (rest % 37) as u8;
                rest /= 37;
                if d > 0 {
                    text.push(if d <= 10 { b'0' + d - 1 } else { b'A' + d - 11 });
                }
            }
            text.extend(airline[..3].iter().rev());
            text.reverse();
            let callsign = String::from_utf8(text).unwrap();
            let want = (stop(r >> 13).ident, stop(r).ident);
            let found: Vec<&str> = stops(&callsign).into_iter().map(|s| s.ident).collect();
            assert!(found.windows(2).any(|w| (w[0], w[1]) == want), "{callsign}");
        }
    }
}
