//! All per-aircraft state, in memory. Turns fixes into decisions, stays, segments and
//! source statistics, and says which rows to write.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::aim::{ActiveView, Aim, Circle, ServedFix, ViewedCell};
use crate::airports::{self, AirportId};
use crate::feeds::{self, Call, Config, Coverage, PollOutcome, Scheduler, SourceSchedule};
use crate::flight::{self, FlightRow, Flights, GroundRef, Inferred, Who};
use crate::fuse::{self, Decision, fuse};
use crate::habits::HabitRow;
use crate::model::{self, Bbox, Class, Fix, Icao, Latest, Report, SourceId, Telemetry, Text};
use crate::motion::{self, Motion, StayEvent};
use crate::routes::RouteRow;
use crate::score::{MissRow, ScoreRow};
use crate::search::Names;
use crate::track::{Point, Segment};

/// No fix for this long, while not stationary, means the aircraft is gone.
pub const LOST_MS: i64 = flight::LOST_MS;
/// An open stay is written again at most this often to refresh `last_seen_ms`.
pub const STAY_REFRESH_MS: i64 = 30 * 60_000;
/// An open stay is closed as expired once the aircraft has not been heard for this long,
/// and from then on nothing lists it as parked. A stay otherwise ends only when a feed
/// sees the aircraft leave, so one that left unheard, or was scrapped, sold or re-registered
/// under another address, stayed parked for good. On 24 December 2026 the backend held
/// 21,597 open ground stays in a database 19.8 days old, growing by about 800 a day:
/// 7,355 last heard under a day ago, 9,889 from 1 to 7 days ago, and 4,353 over 7 days ago.
/// The count last heard on each day back fell from 2,832 on the first to 936 on the
/// seventh. Seven days keeps an airliner over a weekend or a short maintenance visit and
/// drops the fifth of the list that is least likely to still be there. An aircraft that
/// was there all along parks again within 5 minutes of its next fix, as a new stay.
pub const PARKED_EXPIRE_MS: i64 = 30 * 24 * HOUR_MS;
/// At most this many stays expire in one sweep, so the first sweep after a restart that
/// brought back thousands of old stays does not write them all in one tick. Until a stay's
/// turn comes, `api` already leaves it out by its age.
const MAX_EXPIRED_PER_SWEEP: usize = 500;
/// Fixes this far ahead of our clock are dropped: one would block every real fix after it.
const MAX_FUTURE_MS: i64 = 10_000;
const HOUR_MS: i64 = 3_600_000;
/// A feed's vertical rate, headings, speeds, selected altitude, wind and temperature count
/// only while its fix is at most this much older than the newest fix held. They change
/// within seconds, so an older feed's values would describe another moment of the flight.
pub const FLIGHT_LAG_MS: i64 = 30_000;
/// A feed's squawk and emergency status count while its fix is at most this much older than
/// the newest fix held: one OpenSky cycle, as `api::LIVE_MAX_AGE_MS`. A crew sets a squawk
/// for minutes, so the code of a feed that polls less often still holds.
pub const CODES_LAG_MS: i64 = 180_000;

#[derive(Clone, PartialEq, Debug)]
pub enum Write {
    UpsertStay {
        icao: Icao,
        started_ms: i64,
        lat: f64,
        lon: f64,
        ground: bool,
        last_seen_ms: i64,
        ended_ms: Option<i64>,
        callsign: Option<String>,
        reg: Option<String>,
        type_code: Option<String>,
        category: Option<String>,
        /// The stay was closed because the aircraft was not heard for too long, not because
        /// it was seen to leave. `ended_ms` is then when the tracker gave up.
        expired: bool,
    },
    UpsertSegment {
        icao: Icao,
        started_ms: i64,
        ended_ms: i64,
        points_json: String,
    },
    /// `renamed` is true when the row exists and its callsign changed, so the write must
    /// set the callsign too. Any other write leaves it, and with it the callsign index, alone.
    UpsertFlight {
        row: Box<FlightRow>,
        renamed: bool,
    },
    /// A learned route as it is now. See `routes`.
    UpsertRoute {
        row: Box<RouteRow>,
    },
    /// A learned route whose only leg flew on after all.
    DeleteRoute {
        callsign: String,
        origin: String,
        dest: String,
    },
    UpsertSourceHour {
        hour_ms: i64,
        source: SourceId,
        polls: u32,
        errors: u32,
        fixes: u32,
        compared: u32,
        outliers: u32,
        dev_p50_m: Option<f64>,
        dev_p90_m: Option<f64>,
        age_p50_s: Option<f64>,
    },
    /// The `feed_last` row of a feed. See `FeedMark`.
    UpsertFeedLast {
        source: SourceId,
        mark: FeedMark,
    },
    /// One day's tally of how the predictions turned out, as it is now. See `score`.
    UpsertScore {
        row: Box<ScoreRow>,
    },
    /// One day's count of how the flights listed as due by their habit turned out, as it is
    /// now. See `habits::Watch`.
    UpsertHabitScore {
        row: HabitRow,
    },
    /// A prediction that was wrong, kept to look at.
    InsertMiss {
        row: Box<MissRow>,
    },
    /// An aircraft taken to stand where its landing was inferred. See `InferredStand`.
    UpsertInferred {
        row: Box<InferredRow>,
    },
    /// It was heard again, or not for `PARKED_EXPIRE_MS`.
    DeleteInferred {
        icao: Icao,
    },
}

/// An aircraft that is taken to stand at an airport though no feed heard it on the ground
/// there: its leg was closed as landed from its last fixes in the air, by an approach or by a
/// descent towards the airport it was predicted to. It is never a stay: nothing measured it,
/// so no route lists it among the parked aircraft, and each lists it apart, marked. It ends
/// with the first fix of the aircraft, anywhere, and after `PARKED_EXPIRE_MS` of silence.
#[derive(Clone, PartialEq, Debug)]
pub struct InferredStand {
    pub icao: Icao,
    pub airport: AirportId,
    pub how: Inferred,
    /// The leg that came down: its first fix, which is its key.
    pub started_ms: i64,
    /// The last fix of that leg, in the air: when and where the aircraft was last heard.
    pub since_ms: i64,
    pub last_lat: f64,
    pub last_lon: f64,
    pub last_alt_ft: Option<i32>,
    pub callsign: Option<Text>,
    pub reg: Option<Text>,
    pub type_code: Option<Text>,
    pub category: Option<Text>,
}

impl InferredStand {
    /// Where the aircraft is taken to be on the ground. It names the origin of its next leg.
    pub fn ground_ref(&self) -> GroundRef {
        let a = self.airport.get();
        GroundRef { at_ms: self.since_ms, lat: a.lat, lon: a.lon, heard: false }
    }

    pub fn row(&self) -> InferredRow {
        let text = |s: &Option<Text>| s.as_deref().map(str::to_string);
        InferredRow {
            icao: i64::from(self.icao.0),
            since_ms: self.since_ms,
            started_ms: self.started_ms,
            airport: self.airport.get().ident.to_string(),
            how: match self.how {
                Inferred::Approach => 3,
                Inferred::Descent => 4,
                Inferred::Departure => 5,
            },
            last_lat: self.last_lat,
            last_lon: self.last_lon,
            last_alt_ft: self.last_alt_ft.map(i64::from),
            callsign: text(&self.callsign),
            reg: text(&self.reg),
            type_code: text(&self.type_code),
            category: text(&self.category),
        }
    }

    /// `None` for a row whose address, airport or kind this code does not know.
    pub fn from_row(r: InferredRow) -> Option<InferredStand> {
        let text = |s: Option<String>| s.map(Text::from);
        Some(InferredStand {
            icao: Icao(u32::try_from(r.icao).ok()?),
            airport: airports::find_ident(&r.airport)?,
            how: Inferred::from_code(r.how)?,
            started_ms: r.started_ms,
            since_ms: r.since_ms,
            last_lat: r.last_lat,
            last_lon: r.last_lon,
            last_alt_ft: r.last_alt_ft.and_then(|a| i32::try_from(a).ok()),
            callsign: r.callsign.as_deref().and_then(model::callsign),
            reg: text(r.reg),
            type_code: text(r.type_code),
            category: text(r.category),
        })
    }
}

/// An `inferred_stands` row, as written and as read back.
#[derive(Clone, PartialEq, Debug, Deserialize, Serialize)]
pub struct InferredRow {
    pub icao: i64,
    pub since_ms: i64,
    pub started_ms: i64,
    /// The airport's ident, as in `airports`.
    pub airport: String,
    /// As a leg's `status`: 3 from an approach, 4 from a descent.
    pub how: i64,
    pub last_lat: f64,
    pub last_lon: f64,
    pub last_alt_ft: Option<i64>,
    pub callsign: Option<String>,
    pub reg: Option<String>,
    pub type_code: Option<String>,
    pub category: Option<String>,
}

/// A `stays` row as read back from storage.
#[derive(Clone, PartialEq, Debug, Deserialize, Serialize)]
pub struct StayRow {
    pub icao: i64,
    pub started_ms: i64,
    pub lat: f64,
    pub lon: f64,
    pub ground: i64,
    pub last_seen_ms: i64,
    pub ended_ms: Option<i64>,
    pub callsign: Option<String>,
    /// Null in a row written before these were stored, until the aircraft is heard again.
    #[serde(default)]
    pub reg: Option<String>,
    #[serde(default)]
    pub type_code: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    /// 1 when the stay was closed for silence. See `Write::UpsertStay::expired`.
    #[serde(default)]
    pub expired: i64,
}

/// A row of `store::FIRST_STANDS`: where an aircraft first stood on the ground after a leg.
#[derive(Clone, PartialEq, Debug, Deserialize, Serialize)]
pub struct StandRow {
    pub icao: i64,
    pub started_ms: i64,
    pub lat: f64,
    pub lon: f64,
}

/// A `source_hours` row as read back from storage.
#[derive(Clone, PartialEq, Debug, Deserialize, Serialize)]
pub struct SourceHourRow {
    pub hour_ms: i64,
    pub source: String,
    pub polls: i64,
    pub errors: i64,
    pub fixes: i64,
    pub compared: i64,
    pub outliers: i64,
    pub dev_p50_m: Option<f64>,
    pub dev_p90_m: Option<f64>,
    pub age_p50_s: Option<f64>,
}

/// What storage says of when a feed last gave a fix: its `feed_last` row.
///
/// `last_ms` is when the feed last gave a fix, or a time after it, or a start that came
/// within `fuse::MAX_AGE_MS` of it: what began more than `fuse::MAX_AGE_MS` after `last_ms`
/// holds nothing of the feed. That is so for as long as the last `source_hours` row that
/// counts a fix of the feed is the one of `hour_ms`, with `fixes` in it. A build from before this table goes on counting fixes and leaves this row as it was,
/// and after it the two differ: then the row says nothing. See `Tracker::restore_feed_last`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Deserialize, Serialize)]
pub struct FeedMark {
    pub last_ms: i64,
    /// The last hour `source_hours` counts a fix of the feed in, and the count. Both 0 when
    /// no hour counts one.
    pub hour_ms: i64,
    pub fixes: i64,
}

/// What a start reads of one feed, for `Tracker::restore_feed_last`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FeedLastRow {
    pub source: SourceId,
    /// The last hour `source_hours` counts a fix of the feed in, and the count.
    pub hour: Option<(i64, i64)>,
    /// The feed's `feed_last` row.
    pub stored: Option<FeedMark>,
    /// What the operator says in `FEED_LAST_FIX_MS`: the feed gave no fix after this.
    pub told_ms: Option<i64>,
}

#[cfg(test)]
impl FeedLastRow {
    /// A feed of which storage holds only the last hour it gave a fix in.
    pub fn of_hour(source: SourceId, hour_ms: i64) -> Self {
        FeedLastRow { source, hour: Some((hour_ms, 1)), stored: None, told_ms: None }
    }
}

/// Reads `FEED_LAST_FIX_MS`: `opensky=1798244100061`, and more of them after a comma, a
/// semicolon or a space. A part that names no one feed or gives no time is left out, and
/// that feed is then withheld as far as storage says.
pub fn told_feed_last(text: &str) -> Vec<(SourceId, i64)> {
    let part = |part: &str| {
        let (name, ms) = part.split_once('=')?;
        let (named, unknown) = feeds::disabled_feeds(name);
        let mut hit = SourceId::ALL.into_iter().filter(|s| named[s.index()]);
        let source = hit.next().filter(|_| unknown.is_empty() && hit.next().is_none())?;
        Some((source, ms.parse::<i64>().ok().filter(|ms| *ms > 0)?))
    };
    text.split([',', ';', ' ', '\n', '\r']).filter_map(part).collect()
}

/// Fixed-bucket histogram. Quantiles interpolate inside a bucket.
#[derive(Clone, Debug)]
struct Histogram {
    edges: &'static [f32],
    counts: Vec<u32>,
}

const DEV_EDGES_M: &[f32] = &[
    1.0, 2.0, 3.0, 5.0, 7.0, 10.0, 15.0, 20.0, 30.0, 40.0, 50.0, 70.0, 100.0, 150.0, 200.0, 300.0, 500.0, 700.0,
    1_000.0, 1_500.0, 2_000.0, 3_000.0, 5_000.0, 10_000.0, 20_000.0, 50_000.0,
];
const AGE_EDGES_S: &[f32] = &[0.25, 0.5, 1.0, 1.5, 2.0, 3.0, 4.0, 5.0, 7.0, 10.0, 15.0, 20.0, 30.0, 45.0, 60.0];

impl Histogram {
    fn new(edges: &'static [f32]) -> Self {
        Histogram { edges, counts: vec![0; edges.len() + 1] }
    }

    fn add(&mut self, v: f32) {
        let i = self.edges.iter().position(|&e| v < e).unwrap_or(self.edges.len());
        self.counts[i] += 1;
    }

    fn quantile(&self, q: f32) -> Option<f32> {
        let total: u32 = self.counts.iter().sum();
        if total == 0 {
            return None;
        }
        let rank = q * total as f32;
        let mut below = 0u32;
        for (i, &c) in self.counts.iter().enumerate() {
            if c > 0 && (below + c) as f32 >= rank {
                let Some(&hi) = self.edges.get(i) else { return self.edges.last().copied() };
                let lo = if i == 0 { 0.0 } else { self.edges[i - 1] };
                let within = ((rank - below as f32) / c as f32).clamp(0.0, 1.0);
                return Some(lo + (hi - lo) * within);
            }
            below += c;
        }
        self.edges.last().copied()
    }
}

/// Counters for one source in one UTC hour.
#[derive(Clone, Debug)]
pub struct HourStats {
    pub hour_ms: i64,
    pub polls: u32,
    pub errors: u32,
    /// Fixes accepted: newer than the one already held for that aircraft.
    pub fixes: u32,
    /// Decisions where this source had a candidate and another source's fix was served.
    pub compared: u32,
    pub outliers: u32,
    dev: Histogram,
    age: Histogram,
    dirty: bool,
}

impl HourStats {
    fn new(hour_ms: i64) -> Self {
        HourStats {
            hour_ms,
            polls: 0,
            errors: 0,
            fixes: 0,
            compared: 0,
            outliers: 0,
            dev: Histogram::new(DEV_EDGES_M),
            age: Histogram::new(AGE_EDGES_S),
            dirty: false,
        }
    }

    pub fn dev_p50_m(&self) -> Option<f32> {
        self.dev.quantile(0.5)
    }

    pub fn dev_p90_m(&self) -> Option<f32> {
        self.dev.quantile(0.9)
    }

    pub fn age_p50_s(&self) -> Option<f32> {
        self.age.quantile(0.5)
    }

    fn write(&self, source: SourceId) -> Write {
        Write::UpsertSourceHour {
            hour_ms: self.hour_ms,
            source,
            polls: self.polls,
            errors: self.errors,
            fixes: self.fixes,
            compared: self.compared,
            outliers: self.outliers,
            dev_p50_m: self.dev_p50_m().map(round1),
            dev_p90_m: self.dev_p90_m().map(round1),
            age_p50_s: self.age_p50_s().map(round1),
        }
    }
}

fn round1(v: f32) -> f64 {
    (f64::from(v) * 10.0).round() / 10.0
}

fn hour_of(ms: i64) -> i64 {
    ms.div_euclid(HOUR_MS) * HOUR_MS
}

/// Per-source hour counters. A new hour flushes the old one into `pending`.
#[derive(Clone, Debug)]
struct Stats {
    hours: [HourStats; SourceId::COUNT],
    pending: Vec<Write>,
}

impl Stats {
    fn get(&mut self, source: SourceId, now_ms: i64) -> &mut HourStats {
        let h = &mut self.hours[source.index()];
        if h.hour_ms != hour_of(now_ms) {
            if h.dirty {
                self.pending.push(h.write(source));
            }
            *h = HourStats::new(hour_of(now_ms));
        }
        h.dirty = true;
        h
    }

    fn record(&mut self, d: &Decision, now_ms: i64) {
        for (source, dev) in d.deviations.iter() {
            if source == d.fix.source {
                continue;
            }
            let outlier = d.outliers.contains(source);
            let h = self.get(source, now_ms);
            h.compared += 1;
            h.outliers += u32::from(outlier);
            h.dev.add(dev);
        }
    }
}

#[derive(Clone, Debug)]
pub struct Craft {
    pub icao: Icao,
    /// The newest fix of each source.
    pub latest: Latest,
    /// The last decision. Its fix is the served fix.
    pub decision: Option<Decision>,
    pub motion: Motion,
    pub segment: Option<Segment>,
    pub callsign: Option<Text>,
    pub reg: Option<Text>,
    pub type_code: Option<Text>,
    /// The first emitter category any feed gave. It does not change in flight, and a feed
    /// without one does not clear it.
    pub category: Option<Text>,
    /// The callsign, registration and address as a search matches them.
    pub names: Names,
    dirty: bool,
    /// `last_seen_ms` of the open stay as last written.
    stay_written_ms: i64,
}

impl Craft {
    fn new(icao: Icao) -> Self {
        Craft {
            icao,
            latest: Latest::default(),
            decision: None,
            motion: Motion::default(),
            segment: None,
            callsign: None,
            reg: None,
            type_code: None,
            category: None,
            names: Names::new(None, None, icao),
            dirty: false,
            stay_written_ms: i64::MIN,
        }
    }

    pub fn served(&self) -> Option<&Fix> {
        self.decision.as_ref().map(|d| &d.fix)
    }

    /// What the aircraft reports besides its position, merged over the feeds: for each
    /// field the newest fix that has it wins, so a feed that lacks a field does not erase
    /// another's. A fix older than the newest by more than `CODES_LAG_MS` gives nothing,
    /// and one older by more than `FLIGHT_LAG_MS` gives only its squawk and emergency.
    pub fn telemetry(&self) -> Telemetry {
        let mut fixes: Vec<&Fix> = self.latest.iter().collect();
        fixes.sort_unstable_by_key(|f| std::cmp::Reverse(f.at_ms));
        let mut merged = Telemetry::default();
        let Some(newest) = fixes.first().map(|f| f.at_ms) else { return merged };
        for f in fixes {
            let lag = newest - f.at_ms;
            if lag <= CODES_LAG_MS {
                merged.fill_codes(&f.tele);
            }
            if lag <= FLIGHT_LAG_MS {
                merged.fill_flight(&f.tele);
            }
        }
        merged
    }

    /// An aircraft, a surface vehicle or a fixed transmitter.
    pub fn class(&self) -> Class {
        Class::of(self.type_code.as_deref(), self.category.as_deref())
    }

    fn who(&self) -> Who<'_> {
        Who {
            callsign: self.callsign.as_deref(),
            reg: self.reg.as_deref(),
            type_code: self.type_code.as_deref(),
            category: self.category.as_deref(),
        }
    }

    /// Where the aircraft is known to be on the ground: at its served fix, or parked.
    pub fn ground_ref(&self) -> Option<GroundRef> {
        match (self.served(), self.motion) {
            (Some(f), _) if f.ground && f.gs_kt.is_none_or(|gs| gs <= flight::GROUND_MAX_KT) => {
                Some(GroundRef { at_ms: f.at_ms, lat: f.lat, lon: f.lon, heard: true })
            }
            (None, Motion::Stationary { anchor, last_seen_ms, ground: true, .. }) => {
                Some(GroundRef { at_ms: last_seen_ms, lat: anchor.0, lon: anchor.1, heard: true })
            }
            _ => None,
        }
    }

    fn last_heard_ms(&self) -> i64 {
        let newest = self.latest.iter().map(|f| f.at_ms).max();
        newest.unwrap_or(i64::MIN).max(self.motion.last_ms())
    }

    /// No fix for `LOST_MS` while not stationary.
    fn is_lost(&self, now_ms: i64) -> bool {
        !self.motion.is_stationary() && now_ms - self.last_heard_ms() >= LOST_MS
    }

    fn stay_write(
        &self,
        since_ms: i64,
        anchor: (f64, f64),
        ground: bool,
        last_seen_ms: i64,
        ended_ms: Option<i64>,
        expired: bool,
    ) -> Write {
        Write::UpsertStay {
            icao: self.icao,
            started_ms: since_ms,
            lat: anchor.0,
            lon: anchor.1,
            ground,
            last_seen_ms,
            ended_ms,
            callsign: self.callsign.as_deref().map(str::to_string),
            reg: self.reg.as_deref().map(str::to_string),
            type_code: self.type_code.as_deref().map(str::to_string),
            category: self.category.as_deref().map(str::to_string),
            expired,
        }
    }

    fn close_segment(&mut self, out: &mut Vec<Write>) {
        if let Some(closed) = self.segment.take().and_then(Segment::close) {
            out.push(Write::UpsertSegment {
                icao: self.icao,
                started_ms: closed.started_ms,
                ended_ms: closed.ended_ms,
                points_json: closed.points_json(),
            });
        }
    }

    /// Records movement. A segment only starts on a fix that is not still, so an aircraft
    /// first seen parked does not leave a one-place segment behind.
    fn track(&mut self, fix: &Fix, out: &mut Vec<Write>) {
        let p = Point::from_fix(fix);
        match &mut self.segment {
            Some(seg) => {
                if let Some(closed) = seg.push(p) {
                    out.push(Write::UpsertSegment {
                        icao: self.icao,
                        started_ms: closed.started_ms,
                        ended_ms: closed.ended_ms,
                        points_json: closed.points_json(),
                    });
                }
            }
            None if !motion::is_still(fix) => self.segment = Some(Segment::start(p)),
            None => {}
        }
    }

    /// Steps motion and the track with a newly served fix.
    fn advance(&mut self, fix: &Fix, out: &mut Vec<Write>) {
        let before = self.motion;
        if fix.at_ms <= before.last_ms() {
            return;
        }
        let (after, event) = motion::step(before, fix);
        self.motion = after;
        match event {
            Some(StayEvent::Opened { since_ms, anchor, ground }) => {
                self.track(fix, out);
                self.close_segment(out);
                out.push(self.stay_write(since_ms, anchor, ground, fix.at_ms, None, false));
                self.stay_written_ms = fix.at_ms;
            }
            Some(StayEvent::Closed { since_ms, ended_ms, last_seen_ms }) => {
                if let Motion::Stationary { anchor, ground, .. } = before {
                    out.push(self.stay_write(since_ms, anchor, ground, last_seen_ms, Some(ended_ms), false));
                }
                self.track(fix, out);
            }
            None => match after {
                Motion::Stationary { anchor, since_ms, last_seen_ms, ground } => {
                    if last_seen_ms - self.stay_written_ms >= STAY_REFRESH_MS {
                        out.push(self.stay_write(since_ms, anchor, ground, last_seen_ms, None, false));
                        self.stay_written_ms = last_seen_ms;
                    }
                }
                _ => self.track(fix, out),
            },
        }
    }
}

#[derive(Clone, Debug)]
pub struct Tracker {
    /// Each aircraft in a block of its own, so the table holds a pointer for it and the
    /// room the table keeps spare is room for pointers.
    crafts: HashMap<Icao, Box<Craft>>,
    dirty: Vec<Icao>,
    /// The successful circle calls whose fixes are not settled yet: the feed and the centre.
    /// `settle` empties it, so it holds one call.
    calls: Vec<(SourceId, (f64, f64))>,
    stats: Stats,
    pub sched: Scheduler,
    aim: Aim,
    pub flights: Flights,
    /// The aircraft taken to stand where their landing was inferred. See `InferredStand`.
    inferred: HashMap<Icao, InferredStand>,
    /// Per feed, when a fix of it was last taken in, or 0 when none was. After a restart it
    /// is what `restore_feed_last` made of storage: a time the feed gave no fix after.
    feed_last_ms: [i64; SourceId::COUNT],
    /// Per feed, the last hour its stored `source_hours` rows count a fix in, and the count.
    feed_hour: [(i64, i64); SourceId::COUNT],
    /// Per feed, its `feed_last` row as the writes handed out so far leave it.
    feed_stored: [Option<FeedMark>; SourceId::COUNT],
    /// The feeds that are switched off: `Config::disabled`. What they gave is not served.
    barred: [bool; SourceId::COUNT],
}

impl Default for Tracker {
    fn default() -> Self {
        Self::new()
    }
}

impl Tracker {
    pub fn new() -> Self {
        Tracker {
            crafts: HashMap::new(),
            dirty: Vec::new(),
            calls: Vec::new(),
            stats: Stats { hours: std::array::from_fn(|_| HourStats::new(0)), pending: Vec::new() },
            sched: Scheduler::default(),
            aim: Aim::default(),
            flights: Flights::default(),
            inferred: HashMap::new(),
            feed_last_ms: [0; SourceId::COUNT],
            feed_hour: [(0, 0); SourceId::COUNT],
            feed_stored: [None; SourceId::COUNT],
            barred: [false; SourceId::COUNT],
        }
    }

    /// Says which feeds are switched off. Their fixes leave memory at once, so no aircraft
    /// is served from one, and what was stored while they ran is withheld: see `withholds`.
    pub fn bar(&mut self, barred: [bool; SourceId::COUNT]) {
        if barred == self.barred {
            return;
        }
        self.barred = barred;
        for c in self.crafts.values_mut() {
            c.latest.retain(|source| !barred[source.index()]);
            if c.decision.as_ref().is_some_and(|d| barred[d.fix.source.index()]) {
                c.decision = None;
            }
        }
    }

    /// Puts back when each feed last gave a fix, from what storage says of it. Call it at a
    /// start, at `now_ms`.
    ///
    /// The feed's `feed_last` row says it to the tick, when the row still fits the feed's
    /// hours: see `FeedMark`. Without it, as on a database from before that table, or when a
    /// build from before it has counted fixes since, all that is known is the last hour
    /// `source_hours` counts a fix in. The feed is then taken to have run to the end of that
    /// hour, or to what `FEED_LAST_FIX_MS` says when that lies in the hour. The hour alone
    /// hid up to an hour of legs flown under permitted feeds at every start after one that
    /// had switched a feed off in the middle of an hour.
    ///
    /// Whatever storage says, the fix was fused for `fuse::MAX_AGE_MS` more but never after
    /// this start: memory began empty here. So what a feed that is off gave is withheld up to
    /// the start and no further. A minute more would hide the leg of every aircraft heard in
    /// the first minute after a deployment that switches a feed off, for as long as it
    /// flies: on 26 December 2026 that was every arrival at JFK for 45 minutes, though only
    /// permitted feeds had been polled since the start.
    pub fn restore_feed_last(&mut self, rows: &[FeedLastRow], now_ms: i64) {
        for row in rows {
            let i = row.source.index();
            let hour_end = row.hour.map(|(hour_ms, _)| hour_ms + HOUR_MS);
            let fits = |m: &FeedMark| row.hour.is_none_or(|hour| hour == (m.hour_ms, m.fixes));
            let last = match (row.stored, hour_end) {
                (Some(m), _) if fits(&m) => m.last_ms,
                // Fixes were counted that the row does not know of: the later of the two.
                (Some(m), Some(end)) => end.max(m.last_ms),
                (None, Some(end)) => row.told_ms.filter(|told| (end - HOUR_MS..=end).contains(told)).unwrap_or(end),
                (_, None) => continue,
            };
            self.feed_last_ms[i] = self.feed_last_ms[i].max(last.min(now_ms - fuse::MAX_AGE_MS));
            self.feed_hour[i] = row.hour.or(row.stored.map(|m| (m.hour_ms, m.fixes))).unwrap_or_default();
            self.feed_stored[i] = row.stored;
        }
    }

    /// Call it before the fixes of a call to `source` are taken in at `now_ms`, and run the
    /// write it returns before any other. The feed's `feed_last` row then says no fix came
    /// after `ahead_ms` from now, so it is never behind a fix that a stored leg, stay or
    /// segment may hold, wherever the tick is cut off. `sweep` writes the time of the last
    /// fix over it.
    pub fn feed_ahead(&mut self, source: SourceId, now_ms: i64, ahead_ms: i64) -> Option<Write> {
        let i = source.index();
        let (hour_ms, fixes) = self.feed_hour[i];
        if self.feed_stored[i].is_some_and(|m| m.last_ms >= now_ms && (m.hour_ms, m.fixes) == (hour_ms, fixes)) {
            return None;
        }
        let mark = FeedMark { last_ms: now_ms + ahead_ms, hour_ms, fixes };
        self.feed_stored[i] = Some(mark);
        Some(Write::UpsertFeedLast { source, mark })
    }

    /// Adds to `out`, the writes of a sweep, the `feed_last` rows that changed with them.
    fn feed_last_writes(&mut self, out: &mut Vec<Write>) {
        for w in out.iter() {
            if let Write::UpsertSourceHour { hour_ms, source, fixes, .. } = w
                && *fixes > 0
                && *hour_ms >= self.feed_hour[source.index()].0
            {
                self.feed_hour[source.index()] = (*hour_ms, i64::from(*fixes));
            }
        }
        for source in SourceId::ALL {
            let i = source.index();
            let (hour_ms, fixes) = self.feed_hour[i];
            let mark = FeedMark { last_ms: self.feed_last_ms[i], hour_ms, fixes };
            if mark.last_ms > 0 && self.feed_stored[i] != Some(mark) {
                self.feed_stored[i] = Some(mark);
                out.push(Write::UpsertFeedLast { source, mark });
            }
        }
    }

    /// True for a stay, a track segment or a leg that began at `began_ms` and may hold a
    /// position of a feed that is switched off now. No route serves it. Nothing is deleted:
    /// it is served again once the feed is permitted again.
    ///
    /// A stored row does not say which feeds it came from, since one served fix is chosen
    /// from all of them. So every row that began before a switched-off feed's last fix could
    /// no longer be fused, `fuse::MAX_AGE_MS` after it came in, is withheld.
    pub fn withholds(&self, began_ms: i64) -> bool {
        self.withheld_to_ms().is_some_and(|to_ms| began_ms <= to_ms)
    }

    /// What began up to this time is withheld, or `None` when nothing is. See `withholds`.
    pub fn withheld_to_ms(&self) -> Option<i64> {
        let last = |s: SourceId| Some(self.feed_last_ms[s.index()]).filter(|at| self.barred[s.index()] && *at > 0);
        SourceId::ALL.into_iter().filter_map(last).max().map(|at| at + fuse::MAX_AGE_MS)
    }

    /// The legs held that may be served, in no order.
    pub fn legs(&self) -> impl Iterator<Item = &flight::Flight> {
        self.flights.all().filter(|f| !self.withholds(f.started_ms))
    }

    /// The latest leg of an aircraft, when it is held and may be served.
    pub fn leg(&self, icao: Icao) -> Option<&flight::Flight> {
        self.flights.latest(icao).filter(|f| !self.withholds(f.started_ms))
    }

    /// Starts a tick. Returns the sources of its calls, in order.
    pub fn claim(&mut self, now_ms: i64, cfg: &Config) -> Vec<SourceId> {
        self.aim.start_tick();
        self.bar(cfg.disabled);
        let slots = self.sched.claim(now_ms, cfg);
        // A follower is alone in a tick its lead makes no call in: switched off, or waiting
        // out a failure. Either way nothing explores for it.
        let absent = |lead: SourceId| !slots.contains(&lead);
        self.aim.set_alone(SourceId::ALL.map(|s| feeds::spec(s).follows.is_some_and(absent)));
        slots
    }

    /// How long the next call of `source` must wait, as `Scheduler::wait_ms` says.
    pub fn wait_ms(&self, source: SourceId, now_ms: i64) -> i64 {
        self.sched.wait_ms(source, now_ms)
    }

    /// Picks where the next call of `source` goes, from every fix ingested so far, and
    /// records that the call starts now. Call it just before the fetch, after `wait_ms`.
    pub fn aim(&mut self, source: SourceId, now_ms: i64) -> Call {
        self.sched.started(source, now_ms);
        let served = self.crafts.values().filter(|c| !c.is_lost(now_ms)).filter_map(|c| {
            let f = c.served()?;
            Some(ServedFix {
                lat: f.lat,
                lon: f.lon,
                at_ms: f.at_ms,
                growth_m_per_s: fuse::err_growth_m_per_s(f.gs_kt),
                heard_ms: c.latest.get(source).map_or(i64::MIN, |h| h.at_ms),
            })
        });
        let centre = self.aim.aim(source, served, now_ms);
        Call { source, url: feeds::spec(source).url(centre), centre }
    }

    /// The centres aimed at so far in this tick.
    pub fn tick_centres(&self, source: SourceId) -> &[(f64, f64)] {
        self.aim.tick_centres(source)
    }

    /// Records where a map request looked, so aiming favours the places people watch, and
    /// serves the circle it shows while it is watched.
    pub fn note_view(&mut self, boxes: &[Bbox], circle: Circle, now_ms: i64) {
        self.aim.note_view(boxes, circle, now_ms);
    }

    /// The places watched now.
    pub fn active_views(&self, now_ms: i64) -> impl Iterator<Item = &ActiveView> {
        self.aim.active_views(now_ms)
    }

    /// The `limit` cells with the most view weight, heaviest first.
    pub fn viewed_cells(&self, now_ms: i64, limit: usize) -> Vec<ViewedCell> {
        self.aim.viewed_cells(now_ms, limit)
    }

    /// Records what a reply of `source` said of its quotas. Returns true when one is spent and
    /// the source must make no more calls until it starts again.
    pub fn note_usage(&mut self, source: SourceId, now_ms: i64, usage: &feeds::Usage) -> bool {
        self.sched.note_usage(source, now_ms, usage)
    }

    /// Records when the reply to the last call of `source` began to arrive, or when the
    /// call ended without one. The source's next call waits its `reply_gap_ms` from then.
    pub fn replied(&mut self, source: SourceId, at_ms: i64) {
        self.sched.replied(source, at_ms);
    }

    /// Records how a call ended. Returns whether the source's round goes on in this tick,
    /// as `Scheduler::record` decides.
    pub fn note_poll(&mut self, call: &Call, now_ms: i64, outcome: &PollOutcome) -> bool {
        let source = call.source;
        let goes_on = self.sched.record(source, now_ms, outcome);
        if let (PollOutcome::Ok { .. }, Some(centre)) = (outcome, call.centre) {
            self.aim.note_polled(source, centre, now_ms);
            self.calls.push((source, centre));
        }
        let h = self.stats.get(source, now_ms);
        h.polls += 1;
        h.errors += u32::from(matches!(outcome, PollOutcome::Failed { .. }));
        goes_on
    }

    /// Keeps the newest fix per aircraft and source, and the names that came with it, once
    /// per aircraft. Never replaces a fix with an older one. Returns the number of fixes
    /// accepted.
    pub fn ingest(&mut self, reports: impl IntoIterator<Item = impl Into<Report>>, now_ms: i64) -> usize {
        let mut accepted = 0;
        for report in reports {
            let Report { fix, callsign, reg, type_code, category } = report.into();
            if fix.at_ms < now_ms - fuse::MAX_AGE_MS || fix.at_ms > now_ms + MAX_FUTURE_MS {
                continue;
            }
            // A feed that is switched off gets no calls, so this is a reply that was on its way.
            if self.barred[fix.source.index()] {
                continue;
            }
            // A fix measured before the switch would begin a leg, a stay or a track segment at
            // a time that is withheld, and they would stay hidden as long as they last. Only
            // the fixes of the first minute after the switch can be that old, and the aircraft
            // is heard again within the tick.
            if self.withholds(fix.at_ms) {
                continue;
            }
            let craft = self.crafts.entry(fix.icao).or_insert_with(|| Box::new(Craft::new(fix.icao)));
            if !craft.latest.put(fix) {
                continue;
            }
            let renamed = (callsign.is_some() && callsign != craft.callsign) || (reg.is_some() && reg != craft.reg);
            for (held, new) in
                [(&mut craft.callsign, callsign), (&mut craft.reg, reg), (&mut craft.type_code, type_code)]
            {
                if new.is_some() {
                    *held = new;
                }
            }
            if renamed {
                craft.names = Names::new(craft.callsign.as_deref(), craft.reg.as_deref(), craft.icao);
            }
            if craft.category.is_none() {
                craft.category = category;
            }
            self.feed_last_ms[fix.source.index()] = self.feed_last_ms[fix.source.index()].max(now_ms);
            let h = self.stats.get(fix.source, now_ms);
            h.fixes += 1;
            h.age.add((now_ms - fix.at_ms).max(0) as f32 / 1000.0);
            if !craft.dirty {
                craft.dirty = true;
                self.dirty.push(craft.icao);
            }
            accepted += 1;
        }
        accepted
    }

    /// Decides the served fix of every aircraft that got a new fix, and steps its motion,
    /// its track and its flight legs. Surface vehicles and fixed transmitters fly no legs.
    pub fn settle(&mut self, now_ms: i64) -> Vec<Write> {
        let mut out = Vec::new();
        for icao in std::mem::take(&mut self.dirty) {
            let Some(craft) = self.crafts.get_mut(&icao) else { continue };
            craft.dirty = false;
            let cands: Vec<&Fix> = craft.latest.iter().collect();
            let Some(d) = fuse(&cands, craft.served(), now_ms) else { continue };
            self.stats.record(&d, now_ms);
            let fix = d.fix;
            // Heard again, anywhere: it no longer stands where its landing was inferred, and
            // that airport is where a leg that opens now left from.
            let stood = self.inferred.remove(&icao);
            if stood.is_some() {
                out.push(Write::DeleteInferred { icao });
            }
            let ground = craft.ground_ref().or(stood.map(|s| s.ground_ref()));
            craft.decision = Some(d);
            craft.advance(&fix, &mut out);
            if craft.class() == Class::Aircraft {
                self.flights.on_fix(&craft.who(), ground, &fix, &mut out);
            }
        }
        // Only now does a leg's last fix say whether a call returned its aircraft.
        for (source, centre) in std::mem::take(&mut self.calls) {
            if let Coverage::Circles { radius_km } = feeds::spec(source).coverage {
                self.flights.on_call(source, centre, radius_km * 1000.0, now_ms, &mut out);
            }
        }
        self.stand_unheard(&HashMap::new(), &mut out);
        out
    }

    /// Stands each aircraft whose leg was just closed as landed unheard at that leg's
    /// destination. `gone` holds the emitter category of the aircraft dropped in this sweep,
    /// which a leg does not keep.
    fn stand_unheard(&mut self, gone: &HashMap<Icao, Option<Text>>, out: &mut Vec<Write>) {
        for icao in self.flights.take_unheard() {
            let Some(f) = self.flights.latest(icao) else { continue };
            let (Some(airport), Some(how)) = (f.dest, f.inferred) else { continue };
            let category = self.crafts.get(&icao).map(|c| c.category.clone()).or_else(|| gone.get(&icao).cloned());
            let stand = InferredStand {
                icao,
                airport,
                how,
                started_ms: f.started_ms,
                since_ms: f.last_ms,
                last_lat: f.last_lat,
                last_lon: f.last_lon,
                last_alt_ft: f.last_alt_ft,
                callsign: f.callsign.clone(),
                reg: f.reg.clone(),
                type_code: f.type_code.clone(),
                category: category.flatten(),
            };
            out.push(Write::UpsertInferred { row: Box::new(stand.row()) });
            self.inferred.insert(icao, stand);
        }
    }

    /// Puts the inferred stands back after a restart.
    pub fn restore_inferred(&mut self, rows: Vec<InferredRow>) {
        self.inferred.extend(rows.into_iter().filter_map(InferredStand::from_row).map(|s| (s.icao, s)));
    }

    /// The aircraft taken to stand where their landing was inferred, in no order: those not
    /// heard since, for less than `PARKED_EXPIRE_MS`, whose leg may be served.
    pub fn inferred(&self, now_ms: i64) -> impl Iterator<Item = &InferredStand> {
        self.inferred.values().filter(move |s| now_ms - s.since_ms < PARKED_EXPIRE_MS && !self.withholds(s.started_ms))
    }

    /// The inferred stand of one aircraft, as `inferred` lists it.
    pub fn inferred_one(&self, icao: Icao, now_ms: i64) -> Option<&InferredStand> {
        self.inferred.get(&icao).filter(|s| now_ms - s.since_ms < PARKED_EXPIRE_MS && !self.withholds(s.started_ms))
    }

    /// Applies silence to every aircraft, expires stays not heard for `PARKED_EXPIRE_MS`,
    /// drops lost aircraft, closes the flight legs gone silent, and flushes source counters.
    /// Call once per tick.
    pub fn sweep(&mut self, now_ms: i64) -> Vec<Write> {
        let mut out = std::mem::take(&mut self.stats.pending);
        let mut icaos: Vec<Icao> = self.crafts.keys().copied().collect();
        icaos.sort_unstable();
        let mut expired = 0;
        let mut gone: HashMap<Icao, Option<Text>> = HashMap::new();
        for icao in icaos {
            let craft = self.crafts.get_mut(&icao).expect("listed");
            let (after, event) = motion::silence(craft.motion, now_ms);
            craft.motion = after;
            if let Some(StayEvent::Opened { since_ms, anchor, ground }) = event {
                craft.close_segment(&mut out);
                let last = after.last_ms();
                out.push(craft.stay_write(since_ms, anchor, ground, last, None, false));
                craft.stay_written_ms = last;
            }
            if let Motion::Stationary { anchor, since_ms, last_seen_ms, ground } = craft.motion
                && now_ms - last_seen_ms >= PARKED_EXPIRE_MS
                && expired < MAX_EXPIRED_PER_SWEEP
            {
                out.push(craft.stay_write(since_ms, anchor, ground, last_seen_ms, Some(now_ms), true));
                craft.motion = Motion::Moving { last_ms: last_seen_ms };
                expired += 1;
            }
            if craft.is_lost(now_ms) {
                craft.close_segment(&mut out);
                if let Some(c) = self.crafts.remove(&icao) {
                    gone.insert(icao, c.category);
                }
            }
        }
        self.flights.sweep(now_ms, &mut out);
        self.stand_unheard(&gone, &mut out);
        // An inferred stand expires as a stay does, within the same bound a sweep.
        let mut old: Vec<Icao> =
            self.inferred.values().filter(|s| now_ms - s.since_ms >= PARKED_EXPIRE_MS).map(|s| s.icao).collect();
        old.sort_unstable();
        for icao in old.into_iter().take(MAX_EXPIRED_PER_SWEEP - expired) {
            self.inferred.remove(&icao);
            out.push(Write::DeleteInferred { icao });
        }
        for source in SourceId::ALL {
            let h = &mut self.stats.hours[source.index()];
            if h.dirty {
                out.push(h.write(source));
                h.dirty = false;
            }
        }
        self.feed_last_writes(&mut out);
        out
    }

    /// Puts aircraft with an open stay back after a restart.
    pub fn restore_open_stays(&mut self, rows: Vec<StayRow>) {
        for r in rows {
            if r.ended_ms.is_some() {
                continue;
            }
            let Ok(raw) = u32::try_from(r.icao) else { continue };
            let craft = self.crafts.entry(Icao(raw)).or_insert_with(|| Box::new(Craft::new(Icao(raw))));
            if craft.motion.since_ms().is_some_and(|s| s > r.started_ms) {
                continue;
            }
            craft.motion = Motion::Stationary {
                anchor: (r.lat, r.lon),
                since_ms: r.started_ms,
                last_seen_ms: r.last_seen_ms,
                ground: r.ground != 0,
            };
            craft.stay_written_ms = r.last_seen_ms;
            let text = |s: Option<String>| s.map(Text::from);
            (craft.callsign, craft.reg, craft.type_code, craft.category) =
                (r.callsign.as_deref().and_then(model::callsign), text(r.reg), text(r.type_code), text(r.category));
            craft.names = Names::new(craft.callsign.as_deref(), craft.reg.as_deref(), craft.icao);
        }
    }

    /// After a start put the legs back: ends each leg whose aircraft stood on the ground
    /// soon after the leg's last fix. `stands` is `store::FIRST_STANDS`: for each leg not seen
    /// to land, the first stay on the ground that began after it, open or closed. The stay
    /// the aircraft is in now would be the wrong one once it has flown on since. See
    /// `Flights::on_parked`.
    pub fn land_parked(&mut self, stands: &[StandRow]) -> Vec<Write> {
        let mut out = Vec::new();
        let mut stands: Vec<&StandRow> = stands.iter().collect();
        stands.sort_unstable_by_key(|s| (s.icao, s.started_ms));
        for s in stands {
            let Ok(raw) = u32::try_from(s.icao) else { continue };
            self.flights.on_parked(Icao(raw), s.started_ms, s.lat, s.lon, &mut out);
        }
        out
    }

    /// Carries the current hour's counters across a restart. The histograms start empty.
    pub fn restore_source_hours(&mut self, rows: Vec<SourceHourRow>, now_ms: i64) {
        for r in rows.into_iter().filter(|r| r.hour_ms == hour_of(now_ms)) {
            let Some(source) = SourceId::from_name(&r.source) else { continue };
            let h = &mut self.stats.hours[source.index()];
            *h = HourStats::new(r.hour_ms);
            let n = |v: i64| u32::try_from(v).unwrap_or(0);
            (h.polls, h.errors, h.fixes, h.compared, h.outliers) =
                (n(r.polls), n(r.errors), n(r.fixes), n(r.compared), n(r.outliers));
        }
    }

    /// What the tracker holds, part by part. See `mem`.
    #[cfg(any(test, feature = "replay"))]
    pub fn memory(&self) -> crate::mem::Memory {
        use crate::mem::{Memory, Parts, Sizes, table_bytes};
        let text = |s: &Option<Text>| s.as_ref().map_or(0, Text::heap_bytes);
        let entry = size_of::<(Icao, Box<Craft>)>();
        let decision = size_of::<Option<Decision>>();
        let n = self.crafts.len();
        let mut bytes = Parts {
            crafts: n * (entry + size_of::<Craft>() - decision),
            craft_table_slack: table_bytes(self.crafts.capacity(), entry) - n * entry,
            decisions: n * decision,
            aim: self.aim.memory(),
            ..Parts::default()
        };
        let (mut tracks, mut points) = (0, 0);
        for c in self.crafts.values() {
            bytes.names += text(&c.callsign) + text(&c.reg) + text(&c.type_code) + text(&c.category);
            bytes.source_fixes += c.latest.heap_bytes();
            if let Some(seg) = &c.segment {
                let (room, held) = seg.memory();
                tracks += 1;
                points += held;
                bytes.track_points += held * size_of::<Point>();
                bytes.track_slack += room - held * size_of::<Point>();
            }
        }
        let (legs, held, slack) = self.flights.memory();
        (bytes.legs, bytes.leg_slack) = (held, slack);
        let (routes, held, slack) = self.flights.routes.memory();
        bytes.routes = held + slack;
        Memory {
            aircraft: n,
            tracks,
            track_points: points,
            legs,
            routes,
            sizes: Sizes {
                craft: size_of::<Craft>(),
                fix: size_of::<Fix>(),
                decision: size_of::<Decision>(),
                telemetry: size_of::<Telemetry>(),
                motion: size_of::<Motion>(),
                segment: size_of::<Segment>(),
                point: size_of::<Point>(),
                names: size_of::<Names>(),
                flight: size_of::<flight::Flight>(),
            },
            bytes: bytes.sum(),
        }
    }

    pub fn craft(&self, icao: Icao) -> Option<&Craft> {
        self.crafts.get(&icao).map(|c| &**c)
    }

    pub fn crafts(&self) -> impl Iterator<Item = &Craft> {
        self.crafts.values().map(|c| &**c)
    }

    pub fn hour_stats(&self, source: SourceId) -> &HourStats {
        &self.stats.hours[source.index()]
    }

    pub fn schedule(&self, source: SourceId) -> &SourceSchedule {
        &self.sched.sources[source.index()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feeds::{parse_adsbfi, parse_adsblol, parse_opensky};
    use crate::fuse::project;
    use crate::model::{EARTH_RADIUS_M, FixKind};

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    const MIN: i64 = 60_000;

    #[test]
    fn re_ingesting_the_same_batch_writes_nothing_new() {
        // The Frankfurt samples are moved back in time to line up with the London one.
        let now = 1_795_826_477_000;
        let shift = 1_795_826_661_000 - now;
        let mut batch = parse_adsbfi(&fixture("fra-adsbfi.json")).unwrap();
        batch.extend(parse_adsblol(&fixture("fra-adsblol.json")).unwrap());
        batch.extend(parse_opensky(&fixture("fra-opensky.json")).unwrap());
        batch.iter_mut().for_each(|f| f.at_ms -= shift);
        batch.extend(parse_adsbfi(&fixture("lon-adsbfi.json")).unwrap());
        let later = now + 4 * MIN;

        let mut t = Tracker::new();
        assert_eq!(t.ingest(batch.clone(), now), batch.len());
        let mut first = t.settle(now);
        first.extend(t.sweep(later));
        let parked = first.iter().filter(|w| matches!(w, Write::UpsertStay { ended_ms: None, .. })).count();
        assert!(parked >= 5, "ground aircraft standing still should park: {first:?}");

        assert_eq!(t.ingest(batch.clone(), now), 0);
        assert_eq!(t.settle(later), []);
        assert_eq!(t.sweep(later), []);
    }

    #[derive(Clone, Copy)]
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }

        fn unit(&mut self) -> f64 {
            (self.next() >> 11) as f64 / (1u64 << 53) as f64
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    /// Polls of the six airborne Frankfurt aircraft for 15 minutes, one batch per poll.
    /// One source reports one aircraft 5 km off between minutes 4 and 11.
    fn traffic(rng: &mut Rng, t0: i64) -> Vec<(i64, Vec<Fix>)> {
        let truth = parse_adsbfi(&fixture("fra-adsbfi.json")).unwrap();
        let truth: Vec<Fix> = truth.into_iter().map(|r| r.fix).filter(|f| !f.ground).collect();
        let feeds = [
            (SourceId::AdsbFi, 0, 3_000.0),
            (SourceId::AdsbLol, 30_000, 3_000.0),
            (SourceId::OpenSky, 15_000, 15_000.0),
        ];
        let spoofed = (truth[rng.below(truth.len())].icao, feeds[rng.below(feeds.len())].0);
        let mut batches = Vec::new();
        for (source, offset_ms, max_age_ms) in feeds {
            let mut poll = t0 + offset_ms;
            while poll < t0 + 15 * MIN {
                let batch = truth
                    .iter()
                    .map(|base| {
                        let measured = poll - (rng.unit() * max_age_ms) as i64;
                        let (mut lat, lon) = project(base, measured);
                        lat += (rng.unit() - 0.5) * 2.0 * (15.0 / EARTH_RADIUS_M).to_degrees();
                        if (base.icao, source) == spoofed && (4 * MIN..11 * MIN).contains(&(poll - t0)) {
                            lat += (5_000.0 / EARTH_RADIUS_M).to_degrees();
                        }
                        // OpenSky timestamps are whole seconds.
                        let at_ms = if source == SourceId::OpenSky { measured / 1000 * 1000 } else { measured };
                        let epu_m = if source == SourceId::OpenSky { 100.0 } else { 10.0 };
                        Fix { source, at_ms, lat, lon, kind: FixKind::Adsb, epu_m, ..*base }
                    })
                    .collect();
                batches.push((poll + (rng.unit() * 30_000.0) as i64, batch));
                poll += MIN;
            }
        }
        batches
    }

    #[test]
    fn the_served_fix_time_only_goes_back_when_out_voted() {
        let base = parse_adsbfi(&fixture("fra-adsbfi.json")).unwrap()[0].at_ms;
        let (mut went_back, mut decisions) = (0, 0);
        for seed in 0..300 {
            let mut rng = Rng(seed);
            let mut batches = traffic(&mut rng, base);
            batches.sort_by_key(|(t, _)| *t);
            for i in 1..batches.len() {
                if rng.unit() < 0.3 {
                    batches.swap(i - 1, i);
                }
            }
            let mut t = Tracker::new();
            let mut served: HashMap<Icao, i64> = HashMap::new();
            let mut now = 0;
            for (arrival, batch) in batches {
                now = now.max(arrival);
                t.ingest(batch, now);
                t.settle(now);
                for c in t.crafts() {
                    let Some(d) = &c.decision else { continue };
                    decisions += 1;
                    if let Some(&prev) = served.get(&c.icao)
                        && d.fix.at_ms < prev
                    {
                        assert_eq!(
                            d.served_agrees,
                            Some(false),
                            "seed {seed}: {} went back without being out-voted",
                            c.icao
                        );
                        went_back += 1;
                    }
                    served.insert(c.icao, d.fix.at_ms);
                }
            }
        }
        assert!(decisions > 10_000);
        assert!(went_back > 0, "the 5 km reports should be out-voted at least once");
        println!("{went_back} of {decisions} served fixes went back after being out-voted");
    }

    fn ground_fix(at_ms: i64, gs: f32, lat: f64) -> Report {
        Report {
            callsign: Some("BAW5GU".into()),
            ..Report::from(Fix {
                source: SourceId::AdsbLol,
                icao: Icao(0x40649f),
                at_ms,
                lat,
                lon: -0.4803,
                alt_ft: None,
                ground: true,
                gs_kt: Some(gs),
                track_deg: Some(270.0),
                kind: FixKind::Adsb,
                epu_m: 10.0,
                tele: crate::model::Telemetry::default(),
            })
        }
    }

    #[test]
    fn arrival_stay_and_departure_produce_rows() {
        let t0 = 1_800_000_000_000;
        let mut t = Tracker::new();
        let mut writes = Vec::new();
        let feed = |t: &mut Tracker, f: Report| {
            let now = f.at_ms + 1_000;
            t.ingest(vec![f], now);
            let mut w = t.settle(now);
            w.extend(t.sweep(now));
            w
        };
        // Taxi in for 5 minutes, then stand at the gate for an hour, then push back.
        for i in 0..10 {
            writes.extend(feed(&mut t, ground_fix(t0 + i * 30_000, 15.0, 51.47 + i as f64 * 0.0005)));
        }
        for i in 0..120 {
            writes.extend(feed(&mut t, ground_fix(t0 + 5 * MIN + i * 30_000, 0.0, 51.4745)));
        }
        writes.extend(feed(&mut t, ground_fix(t0 + 66 * MIN, 9.0, 51.4745)));
        writes.retain(|w| !matches!(w, Write::UpsertSourceHour { .. }));

        let stays: Vec<_> = writes
            .iter()
            .filter_map(|w| match w {
                Write::UpsertStay { started_ms, last_seen_ms, ended_ms, callsign, .. } => {
                    Some((*started_ms - t0, *last_seen_ms - t0, ended_ms.map(|e| e - t0), callsign.clone()))
                }
                _ => None,
            })
            .collect();
        let cs = Some("BAW5GU".to_string());
        assert_eq!(
            stays,
            [
                (5 * MIN, 10 * MIN, None, cs.clone()),
                (5 * MIN, 40 * MIN, None, cs.clone()),
                (5 * MIN, 64 * MIN + 30_000, Some(66 * MIN), cs),
            ]
        );
        let segments: Vec<_> = writes
            .iter()
            .filter_map(|w| match w {
                Write::UpsertSegment { started_ms, ended_ms, .. } => Some((*started_ms - t0, *ended_ms - t0)),
                _ => None,
            })
            .collect();
        assert_eq!(segments, [(0, 10 * MIN)]);
        assert!(t.craft(Icao(0x40649f)).unwrap().segment.is_some());
    }

    #[test]
    fn the_first_emitter_category_stays_when_later_feeds_lack_one() {
        let t0 = 1_800_000_000_000;
        let mut t = Tracker::new();
        let heli = |at_ms: i64, source: SourceId, category: Option<&str>| {
            let mut f = Report { category: category.map(Text::from), ..ground_fix(at_ms, 0.0, 51.47) };
            f.source = source;
            f
        };
        t.ingest(vec![heli(t0, SourceId::OpenSky, None)], t0);
        assert_eq!(t.craft(Icao(0x40649f)).unwrap().category, None);
        t.ingest(vec![heli(t0 + 1_000, SourceId::AdsbFi, Some("A7"))], t0 + 1_000);
        t.ingest(vec![heli(t0 + 2_000, SourceId::OpenSky, None)], t0 + 2_000);
        t.ingest(vec![heli(t0 + 3_000, SourceId::AdsbLol, Some("A1"))], t0 + 3_000);
        assert_eq!(t.craft(Icao(0x40649f)).unwrap().category.as_deref(), Some("A7"));
    }

    #[test]
    fn telemetry_takes_each_field_from_the_newest_feed_that_has_it() {
        let t0 = 1_800_000_000_000;
        let mut t = Tracker::new();
        let flying = |at_ms: i64, source: SourceId, tele: Telemetry| Report {
            fix: Fix { source, ground: false, gs_kt: Some(400.0), tele, ..*ground_fix(at_ms, 0.0, 51.47) },
            ..ground_fix(at_ms, 0.0, 51.47)
        };
        let squawk = |code: u16| Some(crate::model::Squawk(code));
        let full =
            Telemetry { squawk: squawk(7700), baro_rate_fpm: Some(-1500), mach: Some(0.78), ..Telemetry::default() };
        t.ingest(vec![flying(t0, SourceId::AdsbFi, full)], t0);
        let craft = |t: &Tracker| t.craft(Icao(0x40649f)).unwrap().telemetry();
        assert_eq!(craft(&t), full);
        // A newer feed without a squawk or Mach number does not erase them, and its own
        // vertical rate wins.
        let partial = Telemetry { baro_rate_fpm: Some(-900), ..Telemetry::default() };
        t.ingest(vec![flying(t0 + 20_000, SourceId::OpenSky, partial)], t0 + 20_000);
        assert_eq!(craft(&t), Telemetry { baro_rate_fpm: Some(-900), ..full });
        // 100 s on, the older feed's Mach number is stale, and its squawk still holds.
        t.ingest(vec![flying(t0 + 100_000, SourceId::OpenSky, partial)], t0 + 100_000);
        assert_eq!(craft(&t), Telemetry { squawk: squawk(7700), ..partial });
        // Past 180 s it gives nothing, and a newer squawk replaces an older one at once.
        t.ingest(vec![flying(t0 + 181_000, SourceId::OpenSky, partial)], t0 + 181_000);
        assert_eq!(craft(&t), partial);
        let normal = Telemetry { squawk: squawk(2000), ..Telemetry::default() };
        t.ingest(vec![flying(t0 + 190_000, SourceId::AdsbFi, normal)], t0 + 190_000);
        assert_eq!(craft(&t), Telemetry { squawk: squawk(2000), ..partial });
        assert_eq!(Craft::new(Icao(1)).telemetry(), Telemetry::default());
    }

    #[test]
    fn search_names_follow_a_new_callsign_and_keep_the_old_registration() {
        let t0 = 1_800_000_000_000;
        let mut t = Tracker::new();
        let named = |t: &Tracker, q: &str| {
            crate::search::Query::parse(q).unwrap().find(&t.craft(Icao(0x40649f)).unwrap().names).is_some()
        };
        t.ingest(vec![Report { reg: Some("G-EUYK".into()), ..ground_fix(t0, 0.0, 51.47) }], t0);
        assert!(named(&t, "BAW5GU") && named(&t, "GEUYK"));
        t.ingest(vec![Report { callsign: Some("BAW6HX".into()), ..ground_fix(t0 + 1_000, 0.0, 51.47) }], t0 + 1_000);
        assert!(named(&t, "BAW6HX") && !named(&t, "BAW5GU") && named(&t, "G-EUYK"));
        // A feed without a callsign keeps the one held.
        t.ingest(vec![Report { callsign: None, ..ground_fix(t0 + 2_000, 0.0, 51.47) }], t0 + 2_000);
        assert!(named(&t, "BAW6HX"));
    }

    #[test]
    fn a_lost_aircraft_closes_its_segment_and_is_dropped() {
        let t0 = 1_800_000_000_000;
        let mut t = Tracker::new();
        for i in 0..5 {
            let mut f = ground_fix(t0 + i * MIN, 0.0, 51.4 + i as f64 * 0.05);
            (f.gs_kt, f.ground) = (Some(200.0), false);
            t.ingest(vec![f], t0 + i * MIN);
            assert!(t.settle(t0 + i * MIN).iter().all(|w| matches!(w, Write::UpsertFlight { .. })));
        }
        assert!(t.sweep(t0 + 4 * MIN + LOST_MS - 1).iter().all(|w| !matches!(w, Write::UpsertSegment { .. })));
        let mut w = t.sweep(t0 + 4 * MIN + LOST_MS);
        w.retain(|w| !matches!(w, Write::UpsertFlight { .. }));
        assert!(
            matches!(w.as_slice(), [Write::UpsertSegment { started_ms, ended_ms, .. }] if *started_ms == t0 && *ended_ms == t0 + 4 * MIN)
        );
        assert!(t.craft(Icao(0x40649f)).is_none());
    }

    #[test]
    fn a_stay_stored_with_a_filler_callsign_comes_back_with_none() {
        let t0 = 1_800_000_000_000;
        let mut t = Tracker::new();
        t.restore_open_stays(vec![StayRow {
            icao: 0x40649f,
            started_ms: t0,
            lat: 51.4745,
            lon: -0.4803,
            ground: 1,
            last_seen_ms: t0 + MIN,
            ended_ms: None,
            callsign: Some("00000000".into()),
            reg: Some("G-EUYK".into()),
            type_code: None,
            category: None,
            expired: 0,
        }]);
        let c = t.craft(Icao(0x40649f)).unwrap();
        assert_eq!((c.callsign.as_deref(), c.reg.as_deref()), (None, Some("G-EUYK")));
    }

    #[test]
    fn restored_stays_survive_silence_and_close_on_departure() {
        let t0 = 1_800_000_000_000;
        let mut t = Tracker::new();
        t.restore_open_stays(vec![StayRow {
            icao: 0x40649f,
            started_ms: t0,
            lat: 51.4745,
            lon: -0.4803,
            ground: 1,
            last_seen_ms: t0 + MIN,
            ended_ms: None,
            callsign: Some("BAW5GU".into()),
            reg: Some("G-EUYK".into()),
            type_code: Some("A320".into()),
            category: Some("A3".into()),
            expired: 0,
        }]);
        assert_eq!(t.sweep(t0 + 48 * 60 * MIN), []);
        let c = t.craft(Icao(0x40649f)).unwrap();
        assert!(c.motion.is_stationary());
        // What names the aircraft comes back with the stay, and a search finds it by them.
        assert_eq!(
            (c.callsign.as_deref(), c.reg.as_deref(), c.type_code.as_deref(), c.category.as_deref()),
            (Some("BAW5GU"), Some("G-EUYK"), Some("A320"), Some("A3"))
        );
        assert!(crate::search::Query::parse("geuyk").unwrap().find(&c.names).is_some());
        let now = t0 + 49 * 60 * MIN;
        t.ingest(vec![ground_fix(now, 12.0, 51.4745)], now);
        let w = t.settle(now);
        assert!(
            matches!(w.as_slice(), [Write::UpsertStay { ended_ms: Some(e), last_seen_ms, expired: false, .. }] if *e == now && *last_seen_ms == t0 + MIN)
        );
        // The fix that closed it had no registration or type: the write carries those held.
        let [Write::UpsertStay { reg, type_code, category, .. }] = w.as_slice() else { panic!("{w:?}") };
        assert_eq!(
            (reg.as_deref(), type_code.as_deref(), category.as_deref()),
            (Some("G-EUYK"), Some("A320"), Some("A3"))
        );
    }

    fn silent_stay(icao: u32, since_ms: i64, last_seen_ms: i64) -> StayRow {
        StayRow {
            icao: i64::from(icao),
            started_ms: since_ms,
            lat: 51.4745,
            lon: -0.4803,
            ground: 1,
            last_seen_ms,
            ended_ms: None,
            callsign: Some("BAW5GU".into()),
            reg: None,
            type_code: Some("A320".into()),
            category: None,
            expired: 0,
        }
    }

    #[test]
    fn a_stay_not_heard_for_7_days_expires_and_the_aircraft_is_dropped() {
        let t0 = 1_800_000_000_000;
        let mut t = Tracker::new();
        // Two aircraft parked at t0. One is heard at its stand on day 3.
        t.restore_open_stays(vec![silent_stay(0x40649f, t0, t0 + MIN), silent_stay(0x4ca6fb, t0, t0 + MIN)]);
        let day3 = t0 + 3 * 24 * 60 * MIN;
        let mut other = ground_fix(day3, 0.0, 51.4745);
        other.icao = Icao(0x4ca6fb);
        t.ingest(vec![other], day3);
        t.settle(day3);
        let silent_for_7_days = t0 + MIN + PARKED_EXPIRE_MS;
        let stays = |w: Vec<Write>| w.into_iter().filter(|w| matches!(w, Write::UpsertStay { .. })).collect::<Vec<_>>();
        assert_eq!(stays(t.sweep(silent_for_7_days - 1)), []);
        let w = stays(t.sweep(silent_for_7_days));
        // It closes at the sweep that gave up, marked expired, with when it was last heard.
        let [Write::UpsertStay { icao, started_ms, last_seen_ms, ended_ms, expired, type_code, .. }] = w.as_slice()
        else {
            panic!("{w:?}")
        };
        assert_eq!((*icao, *started_ms, *last_seen_ms), (Icao(0x40649f), t0, t0 + MIN));
        assert_eq!((*ended_ms, *expired, type_code.as_deref()), (Some(silent_for_7_days), true, Some("A320")));
        assert!(t.craft(Icao(0x40649f)).is_none());
        assert!(t.craft(Icao(0x4ca6fb)).unwrap().motion.is_stationary());
        assert_eq!(stays(t.sweep(silent_for_7_days + MIN)), []);
        // The other expires 7 days after it was last heard.
        assert_eq!(stays(t.sweep(day3 + PARKED_EXPIRE_MS)).len(), 1);
        assert_eq!(t.crafts().count(), 0);
    }

    #[test]
    fn a_restart_with_many_old_stays_expires_500_a_sweep() {
        let t0 = 1_800_000_000_000;
        let mut t = Tracker::new();
        t.restore_open_stays((0..1_200).map(|i| silent_stay(0x400000 + i, t0, t0)).collect());
        let now = t0 + 2 * PARKED_EXPIRE_MS;
        let mut sizes = Vec::new();
        for tick in 0..4 {
            let w = t.sweep(now + tick * MIN);
            assert!(w.iter().all(|w| matches!(w, Write::UpsertStay { expired: true, ended_ms: Some(_), .. })));
            sizes.push((w.len(), t.crafts().count()));
        }
        assert_eq!(sizes, [(500, 700), (500, 200), (200, 0), (0, 0)]);
    }

    #[test]
    fn source_hours_roll_over_and_count_comparisons() {
        let fra = || {
            let mut b = parse_adsbfi(&fixture("fra-adsbfi.json")).unwrap();
            b.extend(parse_adsblol(&fixture("fra-adsblol.json")).unwrap());
            b.extend(parse_opensky(&fixture("fra-opensky.json")).unwrap());
            b
        };
        let now = 1_795_826_661_000;
        let mut t = Tracker::new();
        for s in SourceId::ALL {
            let call = t.aim(s, now);
            t.note_poll(&call, now, &PollOutcome::Ok { fixes: 1 });
        }
        t.ingest(fra(), now);
        t.settle(now);
        let os = t.hour_stats(SourceId::OpenSky);
        assert_eq!((os.polls, os.fixes, os.compared, os.outliers), (1, 6, 6, 0));
        assert!(os.dev_p50_m().unwrap() < 150.0);
        let mut rows = t.sweep(now);
        rows.retain(|w| matches!(w, Write::UpsertSourceHour { .. }));
        assert_eq!(rows.len(), SourceId::COUNT);
        assert_eq!(t.sweep(now), []);

        let next_hour = hour_of(now) + HOUR_MS;
        let call = t.aim(SourceId::AdsbFi, next_hour);
        t.note_poll(&call, next_hour, &PollOutcome::Failed { error: "timeout".into(), retry_after_ms: None });
        let mut rows = t.sweep(next_hour);
        rows.retain(|w| matches!(w, Write::UpsertSourceHour { .. }));
        assert!(
            matches!(rows.as_slice(), [Write::UpsertSourceHour { hour_ms, polls: 1, errors: 1, .. }] if *hour_ms == next_hour)
        );
    }

    /// OpenSky's Frankfurt fixes as a call at `now` would give them.
    fn opensky_fixes(now: i64) -> Vec<Report> {
        let mut batch = parse_opensky(&fixture("fra-opensky.json")).unwrap();
        batch.iter_mut().for_each(|f| f.at_ms += now - 1_795_826_661_000);
        batch
    }

    /// A tick at `now` in which OpenSky answers, as the shell runs it on `db`. `feed_last` is
    /// false for the build from before that table, which writes all the rest.
    fn opensky_tick(t: &mut Tracker, db: &rusqlite::Connection, now: i64, feed_last: bool) {
        let mut writes: Vec<Write> = t.feed_ahead(SourceId::OpenSky, now, 73_000).into_iter().collect();
        assert!(t.ingest(opensky_fixes(now), now) > 0);
        writes.extend(t.settle(now));
        writes.extend(t.sweep(now));
        writes.retain(|w| feed_last || !matches!(w, Write::UpsertFeedLast { .. }));
        crate::store::testing::apply(db, &writes);
    }

    /// A tracker started at `now` on `db` with OpenSky off, and the writes of its first sweep.
    fn start_without_opensky(db: &rusqlite::Connection, now: i64, told: &str) -> Tracker {
        let mut t = Tracker::new();
        t.restore_feed_last(&crate::store::testing::feed_last(db, &told_feed_last(told)), now);
        t.bar(feeds::switches(None, Some("adsb.fi")).off);
        crate::store::testing::apply(db, &t.sweep(now + MIN));
        t
    }

    const NOON: i64 = 1_798_286_400_000;

    #[test]
    fn a_start_knows_a_switched_off_feeds_last_fix_to_the_tick() {
        let db = crate::store::testing::open();
        let mut t = Tracker::new();
        opensky_tick(&mut t, &db, NOON + 14 * MIN, true);
        opensky_tick(&mut t, &db, NOON + 15 * MIN, true);
        // Hours later, and at every start after it, what began a minute after OpenSky's last
        // fix is served. The hour alone withheld it up to 13:01.
        for start in [NOON + 16 * MIN, NOON + 3 * HOUR_MS, NOON + 50 * HOUR_MS] {
            let t = start_without_opensky(&db, start, "");
            assert_eq!(t.withheld_to_ms(), Some(NOON + 16 * MIN), "{start}");
            assert!(t.withholds(NOON + 16 * MIN) && !t.withholds(NOON + 16 * MIN + 1));
        }
        // A start within the minute withholds up to itself, as before.
        let t = start_without_opensky(&db, NOON + 15 * MIN + 20_000, "");
        assert_eq!(t.withheld_to_ms(), Some(NOON + 15 * MIN + 20_000));
        // Permitted, nothing is withheld, and the feed's row is written as it gives fixes.
        let mut t = Tracker::new();
        t.restore_feed_last(&crate::store::testing::feed_last(&db, &[]), NOON + 2 * HOUR_MS);
        assert_eq!(t.withheld_to_ms(), None);
        opensky_tick(&mut t, &db, NOON + 2 * HOUR_MS, true);
        assert_eq!(start_without_opensky(&db, NOON + 9 * HOUR_MS, "").withheld_to_ms(), Some(NOON + 2 * HOUR_MS + MIN));
    }

    #[test]
    fn a_database_from_before_feed_last_withholds_the_whole_hour_once() {
        // As the live database was on 26 December 2026: OpenSky gave fixes until 12:15, under
        // a build that kept only its hours.
        let db = crate::store::testing::open();
        opensky_tick(&mut Tracker::new(), &db, NOON + 15 * MIN, false);
        // All a start knows is the hour, so it withholds to the hour's end and the minute
        // after it, or to itself. What it concluded is stored, and holds at the next start.
        let t = start_without_opensky(&db, NOON + 16 * MIN, "");
        assert_eq!(t.withheld_to_ms(), Some(NOON + 16 * MIN));
        assert_eq!(start_without_opensky(&db, NOON + 5 * HOUR_MS, "").withheld_to_ms(), Some(NOON + 16 * MIN));

        let db = crate::store::testing::open();
        opensky_tick(&mut Tracker::new(), &db, NOON + 15 * MIN, false);
        let late = NOON + 2 * HOUR_MS;
        assert_eq!(start_without_opensky(&db, late, "").withheld_to_ms(), Some(NOON + HOUR_MS + MIN));
    }

    #[test]
    fn the_operator_can_say_when_a_feed_last_ran_within_its_last_hour() {
        let old = || {
            let db = crate::store::testing::open();
            opensky_tick(&mut Tracker::new(), &db, NOON + 15 * MIN, false);
            db
        };
        let late = NOON + 2 * HOUR_MS;
        let said = format!("opensky={}", NOON + 16 * MIN);
        let db = old();
        assert_eq!(start_without_opensky(&db, late, &said).withheld_to_ms(), Some(NOON + 17 * MIN));
        // Stored, so the variable can go. And once a row is stored the variable says nothing.
        assert_eq!(start_without_opensky(&db, late + HOUR_MS, "").withheld_to_ms(), Some(NOON + 17 * MIN));
        let earlier = format!("opensky={}", NOON + 2 * MIN);
        assert_eq!(start_without_opensky(&db, late + HOUR_MS, &earlier).withheld_to_ms(), Some(NOON + 17 * MIN));
        // A time outside the feed's last hour, another feed's, or no time: the whole hour.
        for said in [
            format!("opensky={}", NOON - 1),
            format!("opensky={}", NOON + HOUR_MS + 1),
            format!("adsb.fi={}", NOON + 16 * MIN),
            "opensky".to_string(),
            format!("opensky,adsb.fi={}", NOON + 16 * MIN),
        ] {
            assert_eq!(
                start_without_opensky(&old(), late, &said).withheld_to_ms(),
                Some(NOON + HOUR_MS + MIN),
                "{said}"
            );
        }
        assert_eq!(
            told_feed_last("OpenSky=5, adsb.fi=7;flyitaly=x adsb.fy=9 adsb.lol=-1 opensky+adsb.fi=3"),
            [(SourceId::OpenSky, 5), (SourceId::AdsbFi, 7)]
        );
    }

    #[test]
    fn a_feed_last_row_that_an_older_build_left_behind_is_not_believed() {
        let db = crate::store::testing::open();
        let mut t = Tracker::new();
        opensky_tick(&mut t, &db, NOON + 15 * MIN, true);
        // A rollback: the build from before the table counts fixes in the same hour.
        let mut old = Tracker::new();
        old.restore_source_hours(crate::store::testing::source_hours(&db, NOON), NOON + 20 * MIN);
        opensky_tick(&mut old, &db, NOON + 40 * MIN, false);
        let late = NOON + 5 * HOUR_MS;
        assert_eq!(start_without_opensky(&db, late, "").withheld_to_ms(), Some(NOON + HOUR_MS + MIN));
        // What that start made of it is stored beside the hour as it is now, and holds.
        assert_eq!(start_without_opensky(&db, late + MIN, "").withheld_to_ms(), Some(NOON + HOUR_MS + MIN));

        // And in a later hour.
        let db = crate::store::testing::open();
        opensky_tick(&mut Tracker::new(), &db, NOON + 15 * MIN, true);
        opensky_tick(&mut Tracker::new(), &db, NOON + 3 * HOUR_MS + 5 * MIN, false);
        assert_eq!(start_without_opensky(&db, late, "").withheld_to_ms(), Some(NOON + 4 * HOUR_MS + MIN));
    }

    #[test]
    fn a_tick_cut_off_after_its_fixes_leaves_a_row_that_is_not_behind_them() {
        let db = crate::store::testing::open();
        let mut t = Tracker::new();
        opensky_tick(&mut t, &db, NOON + 14 * MIN, true);
        // The next tick stores the row, takes in fixes over 50 s and writes a leg, and ends
        // there: no sweep, so the hour and the time of the last fix are never written.
        let began = NOON + 15 * MIN;
        let ahead: Vec<Write> = t.feed_ahead(SourceId::OpenSky, began, 73_000).into_iter().collect();
        assert_eq!(ahead.len(), 1);
        crate::store::testing::apply(&db, &ahead);
        assert_eq!(t.feed_ahead(SourceId::OpenSky, began + 50_000, 73_000), None, "one row a tick");
        assert!(t.ingest(opensky_fixes(began + 50_000), began + 50_000) > 0);
        let to = start_without_opensky(&db, NOON + 5 * HOUR_MS, "").withheld_to_ms().unwrap();
        assert!(to >= began + 50_000 + fuse::MAX_AGE_MS && to <= began + 73_000 + fuse::MAX_AGE_MS, "{to}");
        // A reply later than the row allows stores it again.
        assert!(t.feed_ahead(SourceId::OpenSky, began + 80_000, 73_000).is_some());
    }

    #[test]
    fn histogram_quantiles() {
        let mut h = Histogram::new(DEV_EDGES_M);
        assert_eq!(h.quantile(0.5), None);
        for v in [4.0, 4.0, 4.0, 60.0] {
            h.add(v);
        }
        let p50 = h.quantile(0.5).unwrap();
        assert!((3.0..5.0).contains(&p50), "{p50}");
        let p90 = h.quantile(0.9).unwrap();
        assert!((50.0..70.0).contains(&p90), "{p90}");
        h.add(1e9);
        assert_eq!(h.quantile(1.0), Some(50_000.0));
    }
}
