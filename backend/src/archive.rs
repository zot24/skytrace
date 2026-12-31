//! Flights from before this backend heard anything, read from adsb.lol's open archive.
//!
//! adsb.lol publishes every aircraft's trace of each UTC day as a release of
//! `github.com/adsblol/globe_history_<year>`, under the Open Database License 1.0: one tar a
//! day of gzipped `trace_full_<icao>.json` files, as readsb writes them. A Worker cannot read
//! gigabytes of tar, so `src/bin/skytrace-archive.rs` does, on a machine, and this module is
//! what the two share: `parse` reads a trace, `Walk` steps the leg reducer of `flight` over
//! it and cuts the track with the simplifier of `track`, and `encode` and `decode` pack a
//! leg's points for the batch the importer writes and the row the Worker stores.
//!
//! What comes out is kept apart from what this backend heard itself: other tables, a
//! `source` on every leg, and no part in the feed switches. The archive is adsb.lol's
//! database, not a feed that can be switched off.

use std::collections::BTreeMap;

use serde::de::{self, IgnoredAny, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};

use crate::flight::{FlightRow, Flights, GroundRef, LOST_MS, RECENT_MS, Status, TOUCH_AND_GO_MS, Who};
use crate::model::{self, Class, Fix, FixKind, Icao, SourceId, Telemetry, Text};
use crate::track::{self, Point};
use crate::tracker::Write;

/// What every archive leg carries as `source`. A leg this backend heard has no such key.
pub const SOURCE: &str = "adsb.lol archive";
pub const LICENCE: &str = "ODbL-1.0";
pub const LICENCE_URL: &str = "https://opendatacommons.org/licenses/odbl/1-0/";
/// Where the database is published. Each year has its own repository beside this one.
pub const DATABASE_URL: &str = "https://github.com/adsblol";
/// The notice the licence asks for wherever something made from the database is shown
/// (section 4.3), in the words of its own example.
pub const NOTICE: &str = "Contains information from adsb.lol globe_history, which is made available here under the \
    Open Database License (ODbL).";

const DAY_MS: i64 = 86_400_000;
/// How long after a silence the callsign that ends it may come. In the trace of the AFL1943
/// of `tests/fixtures/archive/joined` it came 21 seconds after the first fix.
const RENAMED_WITHIN_MS: i64 = 10 * 60_000;

/// The UTC day a time lies in, as days since 1970.
pub fn day_of(ms: i64) -> i64 {
    ms.div_euclid(DAY_MS)
}

/// `2026-12-26` for a day since 1970, by the civil calendar.
pub fn day_name(day: i64) -> String {
    // Howard Hinnant's `civil_from_days`.
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// The day since 1970 of `2026-12-26`. `None` for anything else.
pub fn parse_day(name: &str) -> Option<i64> {
    let mut parts = name.split('-');
    let (y, m, d) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || y.len() != 4 || m.len() != 2 || d.len() != 2 {
        return None;
    }
    let (y, m, d) = (y.parse::<i64>().ok()?, m.parse::<i64>().ok()?, d.parse::<i64>().ok()?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let day = era * 146_097 + doe - 719_468;
    (day_name(day) == name).then_some(day)
}

/// One row of a trace: a fix, and the callsign and category when the row carries them.
#[derive(Clone, PartialEq, Debug)]
pub struct Heard {
    pub fix: Fix,
    pub callsign: Option<Text>,
    pub category: Option<Text>,
}

/// A `trace_full_<icao>.json` of one aircraft and one UTC day.
#[derive(Clone, PartialEq, Debug)]
pub struct Trace {
    pub icao: Icao,
    pub reg: Option<Text>,
    pub type_code: Option<Text>,
    /// 00:00 UTC of the day, which the rows count their seconds from.
    pub day_start_ms: i64,
    pub rows: Vec<Heard>,
}

#[derive(Deserialize)]
struct RawTrace {
    icao: String,
    r: Option<String>,
    t: Option<String>,
    timestamp: f64,
    trace: Vec<RawRow>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawAlt {
    Feet(f64),
    /// `"ground"`.
    Word(String),
}

#[derive(Deserialize)]
struct RawDetail {
    flight: Option<String>,
    category: Option<String>,
}

/// `[seconds after timestamp, lat, lon, altitude in feet or "ground", ground speed, track,
/// flags, vertical rate, aircraft object or null, type, geometric altitude, ...]`, as
/// readsb's README-json.md gives it. Later elements are not read, and a shorter row is taken
/// as far as it goes.
struct RawRow {
    after_s: f64,
    lat: f64,
    lon: f64,
    alt: Option<RawAlt>,
    gs_kt: Option<f32>,
    track: Option<f32>,
    flags: u64,
    rate_fpm: Option<f64>,
    detail: Option<RawDetail>,
    kind: Option<String>,
    alt_geom_ft: Option<f64>,
}

impl<'de> Deserialize<'de> for RawRow {
    fn deserialize<D: de::Deserializer<'de>>(d: D) -> Result<RawRow, D::Error> {
        struct Row;
        impl<'de> Visitor<'de> for Row {
            type Value = RawRow;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a trace row")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<RawRow, A::Error> {
                let missing = |i| de::Error::invalid_length(i, &"a trace row of at least 3 elements");
                let row = RawRow {
                    after_s: seq.next_element()?.ok_or_else(|| missing(0))?,
                    lat: seq.next_element()?.ok_or_else(|| missing(1))?,
                    lon: seq.next_element()?.ok_or_else(|| missing(2))?,
                    alt: seq.next_element()?.flatten(),
                    gs_kt: seq.next_element()?.flatten(),
                    track: seq.next_element()?.flatten(),
                    flags: seq.next_element::<Option<u64>>()?.flatten().unwrap_or(0),
                    rate_fpm: seq.next_element()?.flatten(),
                    detail: seq.next_element()?.flatten(),
                    kind: seq.next_element()?.flatten(),
                    alt_geom_ft: seq.next_element()?.flatten(),
                };
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(row)
            }
        }
        d.deserialize_seq(Row)
    }
}

/// Bit 2 of a row's flags: its vertical rate is geometric, not barometric.
const FLAG_GEOM_RATE: u64 = 4;

/// Reads a trace. `Ok(None)` for one that flies no legs here: an address that is not an
/// ICAO one (readsb writes those with `~`), or a surface vehicle or tower transmitter.
///
/// A row's time is rounded to the second, so that a leg's id and its points are whole
/// seconds. Rows that do not come later than the one before, or lie off the globe, are left
/// out.
pub fn parse(json: &[u8]) -> Result<Option<Trace>, String> {
    let raw: RawTrace = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    let Some(icao) = Icao::parse(&raw.icao) else { return Ok(None) };
    let text = |s: Option<String>| s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(Text::new);
    let (reg, type_code) = (text(raw.r), text(raw.t));
    if !raw.timestamp.is_finite() || raw.timestamp < 0.0 {
        return Err("timestamp is not a time".into());
    }
    let day_start_ms = (raw.timestamp * 1000.0).round() as i64;
    let mut rows: Vec<Heard> = Vec::with_capacity(raw.trace.len());
    let mut vehicle = Class::of(type_code.as_deref(), None) != Class::Aircraft;
    for r in raw.trace {
        if !(r.after_s.is_finite() && (-90.0..=90.0).contains(&r.lat) && (-180.0..=180.0).contains(&r.lon)) {
            continue;
        }
        let at_ms = ((raw.timestamp + r.after_s).round() as i64) * 1000;
        if rows.last().is_some_and(|last| at_ms <= last.fix.at_ms) {
            continue;
        }
        let feet = |v: f64| v.is_finite().then(|| v.round() as i32);
        let (ground, alt_ft) = match r.alt {
            Some(RawAlt::Word(w)) => (w == "ground", None),
            Some(RawAlt::Feet(ft)) => (false, feet(ft)),
            None => (false, None),
        };
        let alt_geom_ft = r.alt_geom_ft.and_then(feet);
        let rate = r.rate_fpm.filter(|v| v.is_finite()).map(|v| v.clamp(-32_000.0, 32_000.0) as i16);
        let mut tele = Telemetry { alt_geom_ft, ..Telemetry::default() };
        if r.flags & FLAG_GEOM_RATE != 0 {
            tele.geom_rate_fpm = rate;
        } else {
            tele.baro_rate_fpm = rate;
        }
        let kind = r.kind.as_deref().map_or(FixKind::Other, FixKind::from_readsb);
        let (callsign, category) = match r.detail {
            Some(d) => (d.flight.as_deref().and_then(model::callsign), d.category.as_deref().map(Text::new)),
            None => (None, None),
        };
        vehicle |= Class::of(None, category.as_deref()) != Class::Aircraft;
        let fix = Fix {
            source: SourceId::AdsbLol,
            icao,
            at_ms,
            lat: r.lat,
            lon: r.lon,
            alt_ft: if ground { None } else { alt_ft.or(alt_geom_ft) },
            ground,
            gs_kt: r.gs_kt.filter(|v| v.is_finite()),
            track_deg: r.track.filter(|v| v.is_finite()),
            kind,
            epu_m: model::epu_m(kind, None),
            tele,
        };
        rows.push(Heard { fix, callsign, category });
    }
    Ok((!vehicle).then_some(Trace { icao, reg, type_code, day_start_ms, rows }))
}

/// A leg as the importer hands it on: its row, and its track cut by `track::simplify`.
#[derive(Clone, PartialEq, Debug)]
pub struct Leg {
    pub row: FlightRow,
    pub points: Vec<Point>,
}

/// What one aircraft takes from the end of a day into the next: its latest leg when that is
/// in the air or ended in the last `RECENT_MS`, the points of that leg so far, and where it
/// was last on the ground. The next day's walk begins from it as the backend begins from its
/// stored legs after a restart, so a flight across midnight is one leg.
#[derive(Clone, PartialEq, Debug, Default, Deserialize, Serialize)]
pub struct Carry {
    pub icao: u32,
    pub row: Option<FlightRow>,
    /// `[t_ms, lat, lon, alt_ft, gs_kt, track]`.
    pub points: Vec<(i64, f64, f64, i32, f32, f32)>,
    /// `(at_ms, lat, lon)`.
    pub ground: Option<(i64, f64, f64)>,
    pub callsign: Option<String>,
}

fn carried(p: &Point) -> (i64, f64, f64, i32, f32, f32) {
    (p.t_ms, p.lat, p.lon, p.alt_ft, p.gs_kt, p.track)
}

fn point((t_ms, lat, lon, alt_ft, gs_kt, track): (i64, f64, f64, i32, f32, f32)) -> Point {
    Point { t_ms, lat, lon, alt_ft, gs_kt, track }
}

/// The points of the leg an aircraft is flying, thinned as an open segment thins them.
#[derive(Default)]
struct Trail {
    started_ms: i64,
    kept: Vec<Point>,
    tail: Option<Point>,
}

impl Trail {
    fn push(&mut self, p: Point) {
        match self.kept.last() {
            Some(last) if p.t_ms <= self.tail.as_ref().unwrap_or(last).t_ms => {}
            Some(last) if !track::changed(last, &p) => self.tail = Some(p),
            _ => {
                self.kept.push(p);
                self.tail = None;
            }
        }
    }

    fn all(&self) -> Vec<Point> {
        self.kept.iter().copied().chain(self.tail).collect()
    }
}

/// One aircraft's walk through a day of its trace.
pub struct Walk {
    icao: Icao,
    flights: Flights,
    /// The latest write of each leg, by `started_ms`.
    rows: BTreeMap<i64, FlightRow>,
    /// The tracks of the legs that are no longer the latest.
    done: BTreeMap<i64, Vec<Point>>,
    trail: Option<Trail>,
    ground: Option<GroundRef>,
    /// The point of the fix `ground` is from, which begins a leg whose take-off was heard.
    ground_point: Option<Point>,
    callsign: Option<Text>,
    last_ms: Option<i64>,
    /// The leg the day before handed over, as it was then. It was returned that day if it
    /// had ended, so it is returned again only when it went on.
    handed: Option<FlightRow>,
}

impl Walk {
    /// Begins at `day_start_ms` from what the day before left, if anything.
    pub fn begin(icao: Icao, carry: Option<Carry>, day_start_ms: i64) -> Walk {
        let mut walk = Walk {
            icao,
            flights: Flights::default(),
            rows: BTreeMap::new(),
            done: BTreeMap::new(),
            trail: None,
            ground: None,
            ground_point: None,
            callsign: None,
            last_ms: None,
            handed: None,
        };
        let Some(carry) = carry else { return walk };
        walk.ground = carry.ground.map(|(at_ms, lat, lon)| GroundRef { at_ms, lat, lon, heard: true });
        walk.callsign = carry.callsign.as_deref().map(Text::new);
        if let Some(row) = carry.row {
            walk.last_ms = Some(row.last_ms);
            walk.trail = Some(Trail {
                started_ms: row.started_ms,
                kept: carry.points.into_iter().map(point).collect(),
                tail: None,
            });
            walk.rows.insert(row.started_ms, row.clone());
            walk.handed = Some(row.clone());
            walk.flights.restore(vec![row], 0, day_start_ms);
        }
        walk
    }

    fn take(&mut self, writes: Vec<Write>) {
        for w in writes {
            if let Write::UpsertFlight { row, .. } = w {
                self.rows.insert(row.started_ms, *row);
            }
        }
    }

    /// Closes what the backend's sweep, run every minute, would have closed in a silence
    /// that ends at `now_ms`: the leg is lost `LOST_MS` after its last fix, and forgotten
    /// `RECENT_MS` after it.
    fn silence(&mut self, now_ms: i64) {
        let Some(last_ms) = self.last_ms.filter(|last| now_ms - last >= LOST_MS) else { return };
        let mut out = Vec::new();
        self.flights.sweep(last_ms + LOST_MS, &mut out);
        self.flights.sweep(now_ms, &mut out);
        self.take(out);
    }

    /// True when the aircraft is heard under another callsign after a silence than before it:
    /// `rows` begin with the first fix after the silence. That row often has no callsign
    /// yet, so the first one within `RENAMED_WITHIN_MS` of it is taken.
    fn renamed(&self, rows: &[Heard]) -> bool {
        let Some((first, before)) = rows.first().zip(self.callsign.as_deref()) else { return false };
        let within = rows.iter().take_while(|r| r.fix.at_ms - first.fix.at_ms <= RENAMED_WITHIN_MS);
        within.filter_map(|r| r.callsign.as_deref()).next().is_some_and(|after| after != before)
    }

    /// Takes the day's rows, in the order of the trace.
    pub fn feed(&mut self, trace: &Trace) {
        for (i, heard) in trace.rows.iter().enumerate() {
            let fix = &heard.fix;
            if self.last_ms.is_some_and(|last| fix.at_ms <= last) {
                continue;
            }
            self.silence(fix.at_ms);
            // The backend takes a lost leg up again within `RECENT_MS`, since it cannot tell a
            // flight that crossed an ocean from one that landed unheard and left again. The
            // archive can: an airline gives each flight its own number, so a leg that was lost
            // and is heard again under another callsign has ended, and this is the next one.
            // Forgetting the leg is what the backend's sweep does `RECENT_MS` after its end.
            if let Some(last) = self.last_ms.filter(|last| fix.at_ms - last >= LOST_MS)
                && self.renamed(&trace.rows[i..])
            {
                let mut out = Vec::new();
                self.flights.sweep(last + RECENT_MS + 1, &mut out);
                self.take(out);
            }
            if heard.callsign.is_some() {
                self.callsign.clone_from(&heard.callsign);
            }
            let who = Who {
                callsign: self.callsign.as_deref(),
                reg: trace.reg.as_deref(),
                type_code: trace.type_code.as_deref(),
                category: None,
            };
            let mut out = Vec::new();
            self.flights.on_fix(&who, self.ground, fix, &mut out);
            self.take(out);
            self.last_ms = Some(fix.at_ms);
            let p = Point::from_fix(fix);
            // The fix belongs to the latest leg when that leg's last fix is this one: it is
            // in the air, or it landed here.
            if let Some(f) = self.flights.latest(self.icao).filter(|f| f.last_ms == fix.at_ms) {
                if self.trail.as_ref().is_none_or(|t| t.started_ms != f.started_ms) {
                    let lead = self.ground_point.filter(|g| g.t_ms == f.started_ms && g.t_ms < p.t_ms);
                    let next = Trail { started_ms: f.started_ms, kept: lead.into_iter().collect(), tail: None };
                    if let Some(old) = self.trail.replace(next) {
                        self.done.insert(old.started_ms, old.all());
                    }
                }
                self.trail.as_mut().expect("set above").push(p);
            }
            if fix.ground {
                self.ground = Some(GroundRef { at_ms: fix.at_ms, lat: fix.lat, lon: fix.lon, heard: true });
                self.ground_point = Some(p);
            }
        }
    }

    /// Ends the day at `day_end_ms`. Returns the legs that have ended, each with its track,
    /// oldest first, and what goes into the next day. A leg still in the air is not
    /// returned: it is in the carry, and comes out of the day it ends in.
    pub fn end(mut self, day_end_ms: i64) -> (Vec<Leg>, Option<Carry>) {
        self.silence(day_end_ms);
        let latest = self.flights.latest(self.icao).map(|f| f.row());
        if let Some(row) = &latest {
            self.rows.insert(row.started_ms, row.clone());
        }
        let trail = self.trail.take();
        let open: Vec<Point> = trail.as_ref().map_or_else(Vec::new, Trail::all);
        if let Some(t) = &trail {
            self.done.insert(t.started_ms, open.clone());
        }
        let mut legs = Vec::new();
        for (started_ms, row) in &self.rows {
            // A leg that covered no distance is one fix, or an aircraft that did not move:
            // not a flight anyone looks for.
            if row.status == 0 || self.handed.as_ref() == Some(row) || row.dist_km <= 0.0 {
                continue;
            }
            let mut points = self.done.remove(started_ms).unwrap_or_default();
            points.retain(|p| (row.started_ms..=row.last_ms).contains(&p.t_ms));
            legs.push(Leg { row: row.clone(), points: track::simplify(&points) });
        }
        let recent = |at_ms: i64| day_end_ms - at_ms <= RECENT_MS;
        // A leg can go on while it is in the air, for `RECENT_MS` after it was lost, and for
        // `TOUCH_AND_GO_MS` after it landed.
        let row = latest.filter(|r| match r.status {
            0 => true,
            1 => day_end_ms - r.last_ms <= TOUCH_AND_GO_MS,
            _ => recent(r.last_ms),
        });
        let ground = self.ground.filter(|g| recent(g.at_ms)).map(|g| (g.at_ms, g.lat, g.lon));
        let carry = (row.is_some() || ground.is_some()).then(|| Carry {
            icao: self.icao.0,
            // Simplified already: the day it ends in simplifies the whole leg once more.
            points: if row.is_some() { track::simplify(&open).iter().map(carried).collect() } else { Vec::new() },
            row,
            ground,
            callsign: self.callsign.as_deref().map(str::to_string),
        });
        (legs, carry)
    }
}

/// Walks one aircraft's day: the legs that ended in it, and what the next day begins from.
pub fn walk(trace: &Trace, carry: Option<Carry>) -> (Vec<Leg>, Option<Carry>) {
    let mut w = Walk::begin(trace.icao, carry, trace.day_start_ms);
    w.feed(trace);
    w.end(trace.day_start_ms + DAY_MS)
}

/// Ends the day for an aircraft that the day before left in the carry and that has no trace
/// today: a leg still in the air was not heard again, and is returned as `lost`.
pub fn unheard(carry: Carry, day_start_ms: i64) -> (Vec<Leg>, Option<Carry>) {
    Walk::begin(Icao(carry.icao), Some(carry), day_start_ms).end(day_start_ms + DAY_MS)
}

/// The first byte of a packed track.
const CODEC: u8 = 1;

pub(crate) fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8 & 0x7f) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

pub(crate) fn put_signed(out: &mut Vec<u8>, v: i64) {
    put_varint(out, ((v << 1) ^ (v >> 63)) as u64);
}

pub(crate) fn get_varint(bytes: &[u8], at: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let b = *bytes.get(*at)?;
        *at += 1;
        v |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

pub(crate) fn get_signed(bytes: &[u8], at: &mut usize) -> Option<i64> {
    let v = get_varint(bytes, at)?;
    Some((v >> 1) as i64 ^ -((v & 1) as i64))
}

/// What a point is stored as: whole seconds, 1e-5 degrees, feet, tenths of a knot and of a
/// degree. That is what a point is served as, so nothing a client sees is lost.
fn quantised(p: &Point) -> [i64; 6] {
    [
        p.t_ms.div_euclid(1000),
        (p.lat * 1e5).round() as i64,
        (p.lon * 1e5).round() as i64,
        i64::from(p.alt_ft),
        (f64::from(p.gs_kt) * 10.0).round() as i64,
        (f64::from(p.track) * 10.0).round() as i64,
    ]
}

/// Packs a track: a version byte, the number of points, then each point as six varints, the
/// difference from the point before. About 11 bytes a point where the JSON takes 48.
pub fn encode(points: &[Point]) -> Vec<u8> {
    let mut out = vec![CODEC];
    put_varint(&mut out, points.len() as u64);
    let mut last = [0i64; 6];
    for p in points {
        let q = quantised(p);
        for i in 0..6 {
            put_signed(&mut out, q[i] - last[i]);
        }
        last = q;
    }
    out
}

/// Unpacks a track. `None` for bytes that `encode` did not write.
pub fn decode(bytes: &[u8]) -> Option<Vec<Point>> {
    let mut at = 1;
    if *bytes.first()? != CODEC {
        return None;
    }
    let count = usize::try_from(get_varint(bytes, &mut at)?).ok()?;
    // Six bytes a point at least, so a count the bytes cannot hold is refused before any room
    // is made for it.
    if count > bytes.len() / 6 {
        return None;
    }
    let mut points = Vec::with_capacity(count);
    let mut last = [0i64; 6];
    for _ in 0..count {
        for v in &mut last {
            *v = v.checked_add(get_signed(bytes, &mut at)?)?;
        }
        points.push(Point {
            t_ms: last[0].checked_mul(1000)?,
            lat: last[1] as f64 / 1e5,
            lon: last[2] as f64 / 1e5,
            alt_ft: i32::try_from(last[3]).ok()?,
            gs_kt: last[4] as f32 / 10.0,
            track: last[5] as f32 / 10.0,
        });
    }
    (at == bytes.len()).then_some(points)
}

const HEX: &[u8; 16] = b"0123456789abcdef";

/// Bytes as hex digits: how a packed track travels in a batch, and how SQLite hands it back
/// with `hex()`.
pub fn to_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(HEX[usize::from(b >> 4)] as char);
        s.push(HEX[usize::from(b & 15)] as char);
    }
    s
}

/// `None` for anything but an even number of hex digits, in either case.
pub fn from_hex(s: &str) -> Option<Vec<u8>> {
    let digit = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let s = s.as_bytes();
    if !s.len().is_multiple_of(2) {
        return None;
    }
    s.chunks(2).map(|c| Some(digit(c[0])? << 4 | digit(c[1])?)).collect()
}

/// A leg in a batch: its row, and its packed track as hex. An empty track is a leg imported
/// without one, by `skytrace-archive --no-tracks`: it is listed, and has no replay.
#[derive(Clone, PartialEq, Debug, Deserialize, Serialize)]
pub struct BatchLeg {
    #[serde(flatten)]
    pub row: FlightRow,
    pub track: String,
}

/// What a day held, sent last. A day is listed once this has come.
#[derive(Clone, PartialEq, Debug, Deserialize, Serialize)]
pub struct Manifest {
    /// Trace files read, and those of them that flew a leg.
    pub aircraft: i64,
    pub flights: i64,
    pub points: i64,
    /// Bytes of the packed tracks.
    pub track_bytes: i64,
}

/// The body of `POST /v1/archive/import`: some legs of a day, or the day's manifest.
#[derive(Clone, PartialEq, Debug, Deserialize, Serialize)]
pub struct Batch {
    /// `2026-12-26`.
    pub day: String,
    /// The release the day was read from, such as `v2026.12.26-planes-readsb-prod-0`.
    pub release: String,
    #[serde(default)]
    pub flights: Vec<BatchLeg>,
    #[serde(default)]
    pub manifest: Option<Manifest>,
}

impl BatchLeg {
    pub fn of(leg: &Leg) -> BatchLeg {
        BatchLeg { row: leg.row.clone(), track: to_hex(&encode(&leg.points)) }
    }
}

/// A leg of a batch as the Worker stores it. An empty `track` is stored as no track.
#[derive(Clone, PartialEq, Debug)]
pub struct Stored {
    pub row: FlightRow,
    pub track: Vec<u8>,
}

/// Reads a batch as the import route takes it: the day, the release, the legs to store and
/// the manifest. Refuses the whole batch for a day that is not one, a leg that this code
/// could not serve, or a track that does not unpack: an import is all of what the importer
/// wrote or none of it.
pub fn read_batch(body: &str) -> Result<(i64, String, Vec<Stored>, Option<Manifest>), String> {
    let batch: Batch = serde_json::from_str(body).map_err(|e| format!("not a batch: {e}"))?;
    let day = parse_day(&batch.day).ok_or_else(|| format!("day must be like 2026-12-26, not {:?}", batch.day))?;
    if batch.release.is_empty() || batch.release.len() > 80 {
        return Err("release must name the archive release the day was read from".into());
    }
    let mut legs = Vec::with_capacity(batch.flights.len());
    for leg in batch.flights {
        let id = format!("{:06x}-{}", leg.row.icao, leg.row.started_ms);
        if !(0..=0xff_ffff).contains(&leg.row.icao) || leg.row.started_ms < 0 || leg.row.last_ms < leg.row.started_ms {
            return Err(format!("leg {id} has no address or no time"));
        }
        if Status::from_code(leg.row.status).is_none_or(|(status, _)| status == Status::Airborne) {
            return Err(format!("leg {id} has not ended"));
        }
        let track = from_hex(&leg.track).filter(|t| t.is_empty() || decode(t).is_some());
        legs.push(Stored {
            row: leg.row,
            track: track.ok_or_else(|| format!("leg {id} has a track that does not unpack"))?,
        });
    }
    Ok((day, batch.release, legs, batch.manifest))
}

/// True when `given` is the import key. Every byte is compared, whatever the first
/// difference.
pub fn key_matches(given: &str, key: &str) -> bool {
    let (a, b) = (given.as_bytes(), key.as_bytes());
    !b.is_empty() && a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

#[cfg(test)]
pub mod tests {
    use std::io::Read;

    use super::*;
    use crate::flight::GAP_MS;

    /// 00:00 UTC on 25 and on 26 December 2026.
    pub const DAY_25: i64 = 20_812 * DAY_MS;
    pub const DAY_26: i64 = 20_813 * DAY_MS;
    /// The flight of `tests/fixtures/archive` that crosses midnight: its first fix, on the
    /// ground at Van Nuys at 23:40:37 on the 25th.
    pub const CROSSING_MS: i64 = 1_798_242_037_000;

    /// A trace of `tests/fixtures/archive`, as the archive stores it: gzipped.
    pub fn trace(day: &str) -> Trace {
        let path = format!("{}/tests/fixtures/archive/{day}/trace_full_4d20f6.json.gz", env!("CARGO_MANIFEST_DIR"));
        let stored = std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let mut json = Vec::new();
        flate2::read::MultiGzDecoder::new(stored.as_slice()).read_to_end(&mut json).unwrap();
        parse(&json).unwrap().expect("an aircraft")
    }

    /// The two days imported in order, as the importer does: the legs each day handed on.
    pub fn two_days() -> (Vec<Leg>, Vec<Leg>) {
        let (first, carry) = walk(&trace("2026-12-25"), None);
        let (second, _) = walk(&trace("2026-12-26"), carry);
        (first, second)
    }

    fn at(ms: i64) -> String {
        let s = ms.div_euclid(1000);
        format!("{} {:02}:{:02}:{:02}", day_name(day_of(ms)), s / 3600 % 24, s / 60 % 60, s % 60)
    }

    #[test]
    fn a_trace_of_the_archive_is_read_as_fixes() {
        let t = trace("2026-12-25");
        assert_eq!((t.icao, t.reg.as_deref(), t.type_code.as_deref()), (Icao(0x4d20f6), Some("9H-VJN"), Some("GLEX")));
        assert_eq!((t.day_start_ms, day_name(day_of(t.day_start_ms))), (DAY_25, "2026-12-25".to_string()));
        assert_eq!(t.rows.len(), 1460);
        // [1.75,38.401154,-108.762545,40000,423.9,248.0,0,0,null,"adsb_icao",40250,192,null,null]
        let first = &t.rows[0].fix;
        assert_eq!((first.at_ms, first.lat, first.lon), (DAY_25 + 2_000, 38.401154, -108.762545));
        assert_eq!(
            (first.alt_ft, first.ground, first.gs_kt, first.track_deg),
            (Some(40_000), false, Some(423.9), Some(248.0))
        );
        assert_eq!(
            (first.kind, first.tele.baro_rate_fpm, first.tele.alt_geom_ft),
            (FixKind::Adsb, Some(0), Some(40_250))
        );
        // [21.52,...,4,64,...]: flag 4 says the rate is geometric.
        let second = &t.rows[1].fix;
        assert_eq!((second.tele.baro_rate_fpm, second.tele.geom_rate_fpm), (None, Some(64)));
        // Times only go forward, a second at a time at most.
        assert!(t.rows.windows(2).all(|w| w[1].fix.at_ms >= w[0].fix.at_ms + 1000));
        assert!(t.rows.iter().all(|r| (DAY_25..DAY_25 + DAY_MS + 1000).contains(&r.fix.at_ms)));
        // The callsign comes with some rows only, without the padding the transponder sends.
        let named: Vec<&str> = t.rows.iter().filter_map(|r| r.callsign.as_deref()).collect();
        assert!(!named.is_empty() && named.len() < t.rows.len() && named.iter().all(|c| *c == "VJT861"), "{named:?}");
        assert!(t.rows.iter().any(|r| r.fix.ground) && t.rows.iter().any(|r| !r.fix.ground));
    }

    #[test]
    fn what_is_no_aircraft_or_no_trace_is_left_out() {
        let row = r#"[10.0,51.47,-0.45,"ground",5.0,90.0,0,null,{"flight":"SQUID32 ","category":"C2"},"adsb_icao",null,null,null,null]"#;
        let file = |icao: &str, t: &str, rows: &str| {
            format!(r#"{{"icao":"{icao}","r":"X","t":"{t}","timestamp":1798243200.000,"trace":[{rows}]}}"#)
        };
        // readsb's name for an address that is not an ICAO one.
        assert_eq!(parse(file("~27d715", "B738", row).as_bytes()), Ok(None));
        // A vehicle by its type, and one by the category it sends.
        assert_eq!(parse(file("425957", "GND", "").as_bytes()), Ok(None));
        assert_eq!(parse(file("425957", "B738", row).as_bytes()), Ok(None));
        assert!(parse(b"{\"icao\":\"4ca6fb\"}").is_err());
        assert!(parse(b"not json").is_err());
        // A short row, a row with more than is read, one off the globe and one out of order.
        let rows = r#"[5.2,51.5,-0.4],[9.9,51.6,-0.4,3000,200.0,10.0,0,640,null,"mlat",3100,640,250,1.5,"more"],
            [12.0,91.0,0.0,3000],[9.0,51.7,-0.4,3100]"#;
        let t = parse(file("4ca6fb", "B738", rows).as_bytes()).unwrap().unwrap();
        assert_eq!(t.rows.iter().map(|r| r.fix.at_ms - DAY_26).collect::<Vec<_>>(), [5_000, 10_000]);
        assert_eq!((t.rows[0].fix.alt_ft, t.rows[0].fix.ground, t.rows[0].fix.gs_kt), (None, false, None));
        assert_eq!((t.rows[1].fix.kind, t.rows[1].fix.tele.baro_rate_fpm), (FixKind::Mlat, Some(640)));
    }

    #[test]
    fn the_first_day_hands_on_what_ended_and_carries_the_flight_in_the_air() {
        let (legs, carry) = walk(&trace("2026-12-25"), None);
        // In the air when the day began: no take-off and no origin, landed at Van Nuys.
        let [leg] = legs.as_slice() else { panic!("{legs:?}") };
        let r = &leg.row;
        assert_eq!((at(r.started_ms).as_str(), at(r.last_ms).as_str()), ("2026-12-25 00:00:02", "2026-12-25 01:25:54"));
        assert_eq!(
            (r.status, r.takeoff_ms, r.landed_ms, r.origin.as_deref(), r.dest.as_deref()),
            (1, None, Some(r.last_ms), None, Some("KVNY"))
        );
        assert_eq!(
            (r.callsign.as_deref(), r.reg.as_deref(), r.type_code.as_deref()),
            (Some("VJT861"), Some("9H-VJN"), Some("GLEX"))
        );
        assert_eq!((leg.points.first().unwrap().t_ms, leg.points.last().unwrap().t_ms), (r.started_ms, r.last_ms));
        // It left again at 23:40 and is in the air at midnight: carried, not handed on.
        let carry = carry.expect("a flight in the air");
        let open = carry.row.as_ref().expect("its leg");
        assert_eq!((open.status, open.started_ms, open.takeoff_ms), (0, CROSSING_MS, Some(CROSSING_MS + 1000)));
        assert_eq!((open.origin.as_deref(), open.dest.as_deref()), (Some("KVNY"), None));
        assert_eq!(carry.points.first().map(|p| (p.0, p.3)), Some((CROSSING_MS, 0)));
        assert!(carry.points.last().is_some_and(|p| p.0 == open.last_ms && DAY_26 - p.0 < 60_000));
        assert_eq!(carry.callsign.as_deref(), Some("VJT861"));
    }

    #[test]
    fn a_flight_across_midnight_is_one_leg_with_one_track() {
        let (_, legs) = two_days();
        let [leg] = legs.as_slice() else { panic!("{legs:?}") };
        let r = &leg.row;
        assert_eq!(format!("{:06x}-{}", r.icao, r.started_ms), format!("4d20f6-{CROSSING_MS}"));
        assert_eq!(
            [r.started_ms, r.takeoff_ms.unwrap(), r.landed_ms.unwrap(), r.last_ms].map(at),
            ["2026-12-25 23:40:37", "2026-12-25 23:40:38", "2026-12-26 01:11:54", "2026-12-26 01:11:54"]
        );
        assert_eq!((r.status, r.origin.as_deref(), r.dest.as_deref()), (1, Some("KVNY"), Some("KAPA")));
        assert_eq!((r.max_alt_ft, r.touch_and_goes, r.last_alt_ft), (Some(41_025), 0, Some(0)));
        // Van Nuys to Centennial is 1,340 km on the great circle.
        assert!((1_340.0..1_450.0).contains(&r.dist_km), "{}", r.dist_km);
        // One track from the runway at Van Nuys to the runway at Centennial, through midnight.
        let p = &leg.points;
        assert_eq!(
            (p[0].t_ms, p[0].alt_ft, p[p.len() - 1].t_ms, p[p.len() - 1].alt_ft),
            (r.started_ms, 0, r.last_ms, 0)
        );
        assert!(p.windows(2).all(|w| w[0].t_ms < w[1].t_ms));
        let (before, after) =
            (p.iter().filter(|p| p.t_ms < DAY_26).count(), p.iter().filter(|p| p.t_ms >= DAY_26).count());
        assert!(before >= 5 && after >= 20, "{before} before midnight, {after} after");
        // The step over midnight is not a silence, and neither is any other.
        let longest = p.windows(2).map(|w| w[1].t_ms - w[0].t_ms).max().unwrap();
        assert!(longest <= GAP_MS, "{longest}");
        assert!(p.len() < 80, "{} points", p.len());
        // Nothing is left to carry: it landed 22 hours before the day ended.
        assert_eq!(walk(&trace("2026-12-26"), walk(&trace("2026-12-25"), None).1).1, None);
    }

    #[test]
    fn the_day_after_alone_has_only_the_end_of_that_flight() {
        let (legs, _) = walk(&trace("2026-12-26"), None);
        let [leg] = legs.as_slice() else { panic!("{legs:?}") };
        let r = &leg.row;
        // First heard in level flight: no take-off, no origin. The carry is what knows them.
        assert!(r.started_ms >= DAY_26 && r.started_ms < DAY_26 + 60_000);
        assert_eq!((r.takeoff_ms, r.origin.as_deref(), r.dest.as_deref(), r.status), (None, None, Some("KAPA"), 1));
    }

    /// RA-73xxx on 26 December 2026: AFL1942 into Almaty, last heard at 02:30 at 2,875 ft, then
    /// nothing for 9 hours 35 minutes, then AFL1943 over Moscow. The backend's rule made one
    /// leg of the two flights, and with the day before in the carry one of nearly 14 hours
    /// from Moscow to Moscow.
    #[test]
    fn a_leg_heard_again_under_another_flight_number_is_two_flights() {
        let path = format!("{}/tests/fixtures/archive/joined/trace_full_151ff6.json.gz", env!("CARGO_MANIFEST_DIR"));
        let mut json = Vec::new();
        flate2::read::MultiGzDecoder::new(std::fs::read(&path).unwrap().as_slice()).read_to_end(&mut json).unwrap();
        let trace = parse(&json).unwrap().expect("an aircraft");
        let (legs, _) = walk(&trace, None);
        let seen: Vec<(Option<&str>, String, String, Option<&str>)> = legs
            .iter()
            .map(|l| (l.row.callsign.as_deref(), at(l.row.started_ms), at(l.row.last_ms), l.row.dest.as_deref()))
            .collect();
        // Two more flights follow in the day, under their own numbers.
        let [(Some("AFL1942"), _, almaty, Some("UAAA")), (Some("AFL1943"), moscow, _, Some("UUEE")), ..] =
            seen.as_slice()
        else {
            panic!("{seen:?}")
        };
        assert_eq!(seen.len(), 4, "{seen:?}");
        assert_eq!((almaty.as_str(), moscow.as_str()), ("2026-12-26 02:30:19", "2026-12-26 12:04:59"));
        assert!(legs.iter().all(|l| l.row.last_ms - l.row.started_ms < 3 * 3_600_000 && l.row.dist_km > 0.0));
        // The same silence under the same callsign is still one leg: an ocean crossing.
        let mut same = trace.clone();
        same.rows.iter_mut().filter(|r| r.callsign.is_some()).for_each(|r| r.callsign = Some(Text::new("AFL1942")));
        assert_eq!(walk(&same, None).0.len(), 3);
    }

    #[test]
    fn two_days_in_two_runs_find_the_flight_one_run_over_both_finds() {
        let (_, carried) = two_days();
        let mut whole = Walk::begin(Icao(0x4d20f6), None, DAY_25);
        whole.feed(&trace("2026-12-25"));
        whole.feed(&trace("2026-12-26"));
        let (legs, _) = whole.end(DAY_26 + DAY_MS);
        let [_, one] = legs.as_slice() else { panic!("{legs:?}") };
        let (a, b) = (&carried[0].row, &one.row);
        assert_eq!(
            (a.started_ms, a.takeoff_ms, a.landed_ms, a.last_ms, &a.origin, &a.dest, a.status, a.max_alt_ft),
            (b.started_ms, b.takeoff_ms, b.landed_ms, b.last_ms, &b.origin, &b.dest, b.status, b.max_alt_ft)
        );
        // The carry holds the distance to 100 m and the track already simplified.
        assert!((a.dist_km - b.dist_km).abs() <= 0.2, "{} {}", a.dist_km, b.dist_km);
        assert!(carried[0].points.len().abs_diff(one.points.len()) <= 3);
    }

    #[test]
    fn a_flight_never_heard_again_ends_as_lost_the_day_after() {
        let (_, carry) = walk(&trace("2026-12-25"), None);
        let (legs, carry) = unheard(carry.unwrap(), DAY_26);
        let [leg] = legs.as_slice() else { panic!("{legs:?}") };
        assert_eq!((leg.row.status, leg.row.started_ms, leg.row.dest.as_deref()), (2, CROSSING_MS, None));
        assert!(leg.row.last_ms < DAY_26 && leg.points.last().unwrap().t_ms == leg.row.last_ms);
        assert_eq!(carry, None);
        // A leg that had ended before midnight was handed on that day, and is not again.
        let ended = Carry { icao: 0x4d20f6, row: Some(FlightRow { status: 2, ..leg.row.clone() }), ..Carry::default() };
        assert_eq!(unheard(ended, DAY_26), (Vec::new(), None));
    }

    #[test]
    fn a_packed_track_unpacks_to_the_points_that_are_served() {
        let (_, legs) = two_days();
        let points = &legs[0].points;
        let packed = encode(points);
        let back = decode(&packed).expect("unpacks");
        assert_eq!(serde_json::to_string(&back).unwrap(), serde_json::to_string(points).unwrap());
        let json = serde_json::to_string(points).unwrap().len();
        assert!(packed.len() < points.len() * 13 && packed.len() * 4 < json, "{} bytes, {json} as JSON", packed.len());
        assert_eq!(from_hex(&to_hex(&packed)), Some(packed.clone()));
        assert_eq!(from_hex(&to_hex(&packed).to_uppercase()), Some(packed.clone()));
        assert_eq!(decode(&encode(&[])), Some(Vec::new()));
        // Cut short, with more after it, of another version, or claiming more than it holds.
        assert_eq!(decode(&packed[..packed.len() - 1]), None);
        assert_eq!(decode(&[packed.as_slice(), &[0]].concat()), None);
        assert_eq!(decode(&[&[9u8], &packed[1..]].concat()), None);
        assert_eq!(decode(&[CODEC, 0xff, 0xff, 0xff, 0x7f]), None);
        assert_eq!(decode(&[]), None);
        assert_eq!((from_hex("abc"), from_hex("zz")), (None, None));
    }

    #[test]
    fn days_are_named_by_the_calendar() {
        assert_eq!(
            (day_name(0), day_name(20_813), day_name(19_782)),
            ("1970-01-01".into(), "2026-12-26".into(), "2024-02-29".into())
        );
        for day in [0, 59, 19_782, 20_812, 20_813, 20_818, 47_540] {
            assert_eq!(parse_day(&day_name(day)), Some(day));
        }
        for bad in ["2026-02-30", "2026-13-01", "2026-1-01", "20261226", "2026-12-26T00", ""] {
            assert_eq!(parse_day(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_batch_is_taken_whole_or_refused() {
        let (first, second) = two_days();
        let legs: Vec<BatchLeg> = first.iter().chain(&second).map(BatchLeg::of).collect();
        let batch = |day: &str, flights: Vec<BatchLeg>, manifest: Option<Manifest>| {
            serde_json::to_string(&Batch {
                day: day.into(),
                release: "v2026.12.26-planes-readsb-prod-0".into(),
                flights,
                manifest,
            })
            .unwrap()
        };
        let (day, release, stored, manifest) = read_batch(&batch("2026-12-26", legs.clone(), None)).unwrap();
        assert_eq!(
            (day, release.as_str(), stored.len(), manifest),
            (20_813, "v2026.12.26-planes-readsb-prod-0", 2, None)
        );
        assert_eq!(
            (&stored[1].row, decode(&stored[1].track).map(|p| p.len())),
            (&second[0].row, Some(second[0].points.len()))
        );
        let listed = Manifest { aircraft: 1, flights: 2, points: 93, track_bytes: 1068 };
        assert_eq!(read_batch(&batch("2026-12-26", Vec::new(), Some(listed.clone()))).unwrap().3, Some(listed));
        let with = |change: &dyn Fn(&mut BatchLeg)| {
            let mut bad = legs.clone();
            change(&mut bad[1]);
            read_batch(&batch("2026-12-26", bad, None)).unwrap_err()
        };
        // A leg read with --no-tracks has an empty track, and is taken as it is.
        let mut bare = legs.clone();
        bare[1].track.clear();
        assert_eq!(read_batch(&batch("2026-12-26", bare, None)).unwrap().2[1].track, Vec::<u8>::new());
        assert!(with(&|l| l.row.status = 0).contains("has not ended"));
        assert!(with(&|l| l.row.status = 6).contains("has not ended"));
        // A landing nobody heard is an end too: the importer infers it as the backend does.
        for status in 1..=5 {
            let mut ended = legs.clone();
            ended[1].row.status = status;
            assert_eq!(read_batch(&batch("2026-12-26", ended, None)).unwrap().2[1].row.status, status);
        }
        assert!(with(&|l| l.track.push_str("00")).contains("does not unpack"));
        assert!(with(&|l| l.row.icao = 1 << 24).contains("no address"));
        assert!(read_batch(&batch("26 December", legs, None)).unwrap_err().contains("2026-12-26"));
        assert!(read_batch("[]").is_err());
    }

    #[test]
    fn only_the_whole_key_opens_the_import() {
        assert!(key_matches("s3cret-key", "s3cret-key"));
        for given in ["", "s3cret-ke", "s3cret-key1", "S3cret-key"] {
            assert!(!key_matches(given, "s3cret-key"), "{given}");
        }
        assert!(!key_matches("", ""));
    }
}
