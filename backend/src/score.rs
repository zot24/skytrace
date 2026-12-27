//! How often the predictions turn out right, measured on every leg that is heard to land.
//!
//! A leg in the air keeps what it was told at two moments, as `Marks`:
//!
//! - `first`: the first destination it was predicted to, with the first arrival time that
//!   prediction was given. This is what a person who opens the flight early sees.
//! - `half_hour`: what stood 30 minutes before the landing. Nobody knows that moment in
//!   advance, so the leg keeps what stood at the first fix of every `EVERY_MS`, the last four
//!   of them, and the landing picks the newest that is `BEFORE_MS` to `BEFORE_MAX_MS` old.
//!   A leg that predicted nothing then is not counted there: it said nothing.
//!
//! When the landing is heard, each is compared with what happened: the airport, and the
//! arrival time when the airport was right. `Scores` adds the result to one `Tally` per UTC
//! day, source, confidence bucket and checkpoint, and keeps the last `MISSES_MAX` misses to
//! look at. Nothing is kept per flight beyond those.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::airports::AirportId;
use crate::flight::Basis;
use crate::model::great_circle_m;

const MIN_MS: i64 = 60_000;
const DAY_MS: i64 = 24 * 3_600_000;

/// A leg keeps what it predicted at the first fix of every such stretch.
pub const EVERY_MS: i64 = 10 * MIN_MS;
/// The `half_hour` checkpoint: what stood this long before the landing, or at the last
/// kept moment before that.
pub const BEFORE_MS: i64 = 30 * MIN_MS;
/// A kept moment older than this before the landing says nothing about the half hour: the
/// leg was not heard in between.
pub const BEFORE_MAX_MS: i64 = 60 * MIN_MS;
/// A landing with no airport of the table within `flight::GROUND_AIRPORT_KM` still counts as
/// a landing at the predicted airport when it is this near it: the far end of a long runway.
pub const NEAR_M: f64 = 15_000.0;
/// A day's tallies are kept this long.
pub const RETAIN_MS: i64 = 90 * DAY_MS;
/// How many misses are kept to look at.
pub const MISSES_MAX: usize = 200;
/// An arrival time this far off at the half hour is kept as a miss.
pub const ETA_MISS_S: i64 = 20 * 60;

/// The moment a prediction is scored at.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Checkpoint {
    First,
    HalfHour,
}

impl Checkpoint {
    pub const ALL: [Checkpoint; 2] = [Checkpoint::First, Checkpoint::HalfHour];

    pub fn name(self) -> &'static str {
        match self {
            Checkpoint::First => "first",
            Checkpoint::HalfHour => "half_hour",
        }
    }

    fn from_name(name: &str) -> Option<Checkpoint> {
        Checkpoint::ALL.into_iter().find(|c| c.name() == name)
    }
}

/// What predicted: a `Basis`, or nothing. The key of a tally.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    /// A leg under an airline's callsign that was never predicted anywhere.
    None,
    Learned,
    Standing,
}

impl Source {
    pub const ALL: [Source; 3] = [Source::None, Source::Learned, Source::Standing];

    pub fn name(self) -> &'static str {
        match self {
            Source::None => "none",
            Source::Learned => Basis::Learned.name(),
            Source::Standing => Basis::Standing.name(),
        }
    }

    fn from_name(name: &str) -> Option<Source> {
        Source::ALL.into_iter().find(|s| s.name() == name)
    }
}

/// A learned route flown once before. Its confidence is its share like any other's, often
/// 1.0, so it is counted apart from the routes flown more often.
pub const BUCKET_ONCE: u8 = 0;
/// A published route for a leg with no origin: the far end of a direct route.
pub const BUCKET_NO_ORIGIN: u8 = 0;
/// A published route from the leg's origin that this backend never saw the callsign fly.
pub const BUCKET_UNSEEN: u8 = 1;
/// A published route from the leg's origin that the callsign's latest leg from there flew.
pub const BUCKET_SEEN: u8 = 2;

/// The confidence bucket of a prediction. For a learned route flown once, `BUCKET_ONCE`.
/// For one flown more often, its confidence in tenths, rounded down: 5 for 0.50 to 0.59, up
/// to 10 for 1.0. A published route has no confidence,
/// so its bucket says what stands behind it: `BUCKET_NO_ORIGIN`, `BUCKET_UNSEEN` or
/// `BUCKET_SEEN`.
pub fn bucket(basis: Basis, confidence: Option<f32>, observations: u16, has_origin: bool) -> u8 {
    match basis {
        Basis::Learned if observations <= 1 => BUCKET_ONCE,
        Basis::Learned => (confidence.unwrap_or(0.0) * 10.0 + 0.001).floor().clamp(0.0, 10.0) as u8,
        Basis::Standing if !has_origin => BUCKET_NO_ORIGIN,
        Basis::Standing if observations == 0 => BUCKET_UNSEEN,
        Basis::Standing => BUCKET_SEEN,
    }
}

/// A bucket as a reply names it.
pub fn bucket_name(source: Source, bucket: u8) -> String {
    match (source, bucket) {
        (Source::Learned, BUCKET_ONCE) => "once".to_string(),
        (Source::Learned, b) => format!("{:.1}", f32::from(b) / 10.0),
        (Source::Standing, BUCKET_NO_ORIGIN) => "no_origin".to_string(),
        (Source::Standing, BUCKET_UNSEEN) => "unseen".to_string(),
        (Source::Standing, _) => "seen".to_string(),
        (Source::None, _) => "none".to_string(),
    }
}

/// What a leg predicted at one moment, 12 bytes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Snap {
    /// Minutes since 1970. 0 for an empty place.
    at_min: u32,
    /// The arrival time in minutes since 1970. 0 when there was none.
    eta_min: u32,
    dest: u16,
    /// 0 when nothing was predicted, 1 learned, 2 standing.
    said: u8,
    bucket: u8,
}

impl Snap {
    /// A prediction as it stood at `at_ms`.
    pub fn of(at_ms: i64, dest: AirportId, basis: Basis, bucket: u8, eta_ms: Option<i64>) -> Snap {
        Snap {
            at_min: minute(at_ms),
            eta_min: eta_ms.map_or(0, minute),
            dest: dest.index(),
            said: 1 + basis as u8,
            bucket,
        }
    }

    /// Nothing was predicted at `at_ms`.
    pub fn nothing(at_ms: i64) -> Snap {
        Snap { at_min: minute(at_ms), ..Snap::default() }
    }

    fn source(&self) -> Option<Source> {
        match self.said {
            1 => Some(Source::Learned),
            2 => Some(Source::Standing),
            _ => None,
        }
    }

    fn dest(&self) -> AirportId {
        AirportId::from_index(self.dest)
    }
}

fn minute(ms: i64) -> u32 {
    u32::try_from(ms.div_euclid(MIN_MS)).unwrap_or(0).max(1)
}

/// What a leg predicted at the moments it is scored at. See the module.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Marks {
    /// Empty for a leg put back after a restart: what it was first told is not known.
    first: Snap,
    /// Oldest first.
    recent: [Snap; 4],
}

impl Marks {
    /// The marks of a leg that is predicted for the first time, as `first` says. `None` for
    /// a leg put back after a restart, whose first prediction since is not its first.
    pub fn new(first: Option<Snap>) -> Marks {
        Marks { first: first.unwrap_or_default(), recent: [Snap::default(); 4] }
    }

    /// True when a fix at `at_ms` is the first of a new stretch of `EVERY_MS`.
    pub fn due(&self, at_ms: i64) -> bool {
        let newest = self.recent[3].at_min;
        newest == 0 || i64::from(minute(at_ms)) - i64::from(newest) >= EVERY_MS / MIN_MS
    }

    /// True while the first prediction has no arrival time yet.
    pub fn wants_eta(&self) -> bool {
        self.first.said != 0 && self.first.eta_min == 0
    }

    /// Takes what the leg predicts at a fix. The first prediction gets the first arrival
    /// time given for its airport, which a published route has only once the climb is over.
    pub fn take(&mut self, snap: Snap) {
        if self.wants_eta() && snap.said != 0 && snap.dest == self.first.dest {
            self.first.eta_min = snap.eta_min;
        }
        if self.due(i64::from(snap.at_min) * MIN_MS) {
            self.recent.rotate_left(1);
            self.recent[3] = snap;
        }
    }

    /// What stood `BEFORE_MS` before a landing at `landed_ms`.
    fn before(&self, landed_ms: i64) -> Option<Snap> {
        let age = |s: &Snap| landed_ms - i64::from(s.at_min) * MIN_MS;
        self.recent
            .iter()
            .rev()
            .find(|s| s.at_min != 0 && age(s) >= BEFORE_MS)
            .filter(|s| age(s) <= BEFORE_MAX_MS)
            .copied()
    }

    fn at(&self, checkpoint: Checkpoint, landed_ms: i64) -> Option<Snap> {
        match checkpoint {
            Checkpoint::First => Some(self.first).filter(|s| s.at_min != 0),
            Checkpoint::HalfHour => self.before(landed_ms),
        }
    }
}

/// How the predictions of one day, source, bucket and checkpoint turned out.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Tally {
    /// Legs scored. For `Source::None`, the legs that were never predicted.
    pub n: u32,
    /// Of `n`, those that landed at the predicted airport.
    pub right: u32,
    /// Of `right`, those that had an arrival time.
    pub eta_n: u32,
    /// Of `eta_n`, those whose arrival time was within 5, 10 and 20 minutes of the landing.
    pub eta_5: u32,
    pub eta_10: u32,
    pub eta_20: u32,
    /// The sum of the errors in seconds, each without its sign.
    pub eta_abs_s: u64,
    /// The sum of the errors in seconds: above 0 when the arrival times were too late.
    pub eta_bias_s: i64,
}

impl Tally {
    pub fn add(&mut self, o: &Tally) {
        self.n += o.n;
        self.right += o.right;
        self.eta_n += o.eta_n;
        self.eta_5 += o.eta_5;
        self.eta_10 += o.eta_10;
        self.eta_20 += o.eta_20;
        self.eta_abs_s += o.eta_abs_s;
        self.eta_bias_s += o.eta_bias_s;
    }

    fn count(&mut self, right: bool, eta_error_s: Option<i64>) {
        self.n += 1;
        self.right += u32::from(right);
        if let Some(e) = eta_error_s {
            self.eta_n += 1;
            self.eta_5 += u32::from(e.abs() <= 5 * 60);
            self.eta_10 += u32::from(e.abs() <= 10 * 60);
            self.eta_20 += u32::from(e.abs() <= 20 * 60);
            self.eta_abs_s += e.unsigned_abs();
            self.eta_bias_s += e;
        }
    }
}

/// A `prediction_scores` row, as written and as read back from storage.
#[derive(Clone, PartialEq, Debug, Deserialize, Serialize)]
pub struct ScoreRow {
    /// 00:00 UTC of the day the legs landed on.
    pub day_ms: i64,
    pub source: String,
    pub bucket: i64,
    pub checkpoint: String,
    pub n: i64,
    /// Of `n`, those that landed at the predicted airport. Not `right`, which SQL reserves.
    pub ok: i64,
    pub eta_n: i64,
    pub eta_5: i64,
    pub eta_10: i64,
    pub eta_20: i64,
    pub eta_abs_s: i64,
    pub eta_bias_s: i64,
}

/// A `prediction_misses` row: one prediction that was wrong, kept to look at.
#[derive(Clone, PartialEq, Debug, Deserialize, Serialize)]
pub struct MissRow {
    pub landed_ms: i64,
    pub icao: i64,
    pub checkpoint: String,
    /// With `icao`, the leg's id.
    pub started_ms: i64,
    pub callsign: Option<String>,
    /// Airport idents, as in `airports`.
    pub origin: Option<String>,
    pub predicted: String,
    /// Null when the landing was at no airport of the table.
    pub actual: Option<String>,
    pub source: String,
    pub bucket: i64,
    /// When the prediction that is scored was made.
    pub at_ms: i64,
    /// Null for a wrong airport. For a right airport with a wrong arrival time, the error
    /// in seconds: above 0 when the time given was too late.
    pub eta_error_s: Option<i64>,
}

/// A landing that was heard, for `Scores::landed`.
#[derive(Clone, Copy, Debug)]
pub struct Landing<'a> {
    pub icao: u32,
    pub started_ms: i64,
    pub landed_ms: i64,
    pub callsign: Option<&'a str>,
    pub origin: Option<AirportId>,
    /// The airport of the table it landed at.
    pub dest: Option<AirportId>,
    /// Where it touched down.
    pub at: (f64, f64),
    /// It flew under an airline's callsign, which is what a prediction needs.
    pub airline: bool,
    /// It was put back after a restart, so what it predicted before is not known.
    pub late: bool,
}

impl Landing<'_> {
    fn arrived_at(&self, airport: AirportId) -> bool {
        match self.dest {
            Some(dest) => dest == airport,
            None => great_circle_m(self.at.0, self.at.1, airport.get().lat, airport.get().lon) <= NEAR_M,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Cell {
    day_ms: i64,
    source: Source,
    bucket: u8,
    checkpoint: Checkpoint,
    tally: Tally,
    /// Changed since it was written.
    dirty: bool,
}

/// One tally with its key, for a reply.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Entry {
    pub day_ms: i64,
    pub source: Source,
    pub bucket: u8,
    pub checkpoint: Checkpoint,
    pub tally: Tally,
}

/// Every tally of the last `RETAIN_MS` and the latest misses.
#[derive(Clone, Debug, Default)]
pub struct Scores {
    /// In the order they were first counted, so a day's cells are together at the end.
    cells: Vec<Cell>,
    /// Oldest first.
    misses: VecDeque<MissRow>,
    /// Misses not written yet.
    unwritten: Vec<MissRow>,
}

impl Scores {
    fn cell(&mut self, day_ms: i64, source: Source, bucket: u8, checkpoint: Checkpoint) -> &mut Tally {
        let same = |c: &Cell| (c.day_ms, c.source, c.bucket, c.checkpoint) == (day_ms, source, bucket, checkpoint);
        let at = match self.cells.iter().rposition(same) {
            Some(at) => at,
            None => {
                self.cells.push(Cell { day_ms, source, bucket, checkpoint, tally: Tally::default(), dirty: true });
                self.cells.len() - 1
            }
        };
        self.cells[at].dirty = true;
        &mut self.cells[at].tally
    }

    /// Scores a leg whose landing was heard against what it predicted. `marks` is `None` for
    /// a leg that was never predicted anywhere.
    pub fn landed(&mut self, l: &Landing, marks: Option<&Marks>) {
        let day_ms = l.landed_ms - l.landed_ms.rem_euclid(DAY_MS);
        let Some(marks) = marks else {
            if l.airline && !l.late {
                self.cell(day_ms, Source::None, 0, Checkpoint::First).n += 1;
            }
            return;
        };
        for checkpoint in Checkpoint::ALL {
            let Some(snap) = marks.at(checkpoint, l.landed_ms) else { continue };
            let Some(source) = snap.source() else { continue };
            let right = l.arrived_at(snap.dest());
            let error_s = (right && snap.eta_min != 0).then_some(i64::from(snap.eta_min) * 60 - l.landed_ms / 1000);
            self.cell(day_ms, source, snap.bucket, checkpoint).count(right, error_s);
            let late = error_s.filter(|e| checkpoint == Checkpoint::HalfHour && e.abs() > ETA_MISS_S);
            if !right || late.is_some() {
                self.miss(MissRow {
                    landed_ms: l.landed_ms,
                    icao: i64::from(l.icao),
                    checkpoint: checkpoint.name().to_string(),
                    started_ms: l.started_ms,
                    callsign: l.callsign.map(str::to_string),
                    origin: l.origin.map(|a| a.get().ident.to_string()),
                    predicted: snap.dest().get().ident.to_string(),
                    actual: l.dest.map(|a| a.get().ident.to_string()),
                    source: source.name().to_string(),
                    bucket: i64::from(snap.bucket),
                    at_ms: i64::from(snap.at_min) * MIN_MS,
                    eta_error_s: late,
                });
            }
        }
    }

    fn miss(&mut self, row: MissRow) {
        self.unwritten.push(row.clone());
        self.misses.push_back(row);
        while self.misses.len() > MISSES_MAX {
            self.misses.pop_front();
        }
    }

    /// The rows that changed since the last call: `(tallies, misses)`.
    pub fn changed(&mut self) -> (Vec<ScoreRow>, Vec<MissRow>) {
        let mut rows = Vec::new();
        for c in self.cells.iter_mut().filter(|c| c.dirty) {
            c.dirty = false;
            let t = &c.tally;
            rows.push(ScoreRow {
                day_ms: c.day_ms,
                source: c.source.name().to_string(),
                bucket: i64::from(c.bucket),
                checkpoint: c.checkpoint.name().to_string(),
                n: i64::from(t.n),
                ok: i64::from(t.right),
                eta_n: i64::from(t.eta_n),
                eta_5: i64::from(t.eta_5),
                eta_10: i64::from(t.eta_10),
                eta_20: i64::from(t.eta_20),
                eta_abs_s: i64::try_from(t.eta_abs_s).unwrap_or(i64::MAX),
                eta_bias_s: t.eta_bias_s,
            });
        }
        (rows, std::mem::take(&mut self.unwritten))
    }

    /// Puts the stored tallies and misses back after a restart. A row whose source or
    /// checkpoint this code does not know is left in storage and not counted.
    pub fn restore(&mut self, rows: &[ScoreRow], misses: Vec<MissRow>, now_ms: i64) {
        let count = |v: i64| u32::try_from(v).unwrap_or(0);
        self.cells = rows
            .iter()
            .filter(|r| now_ms - r.day_ms <= RETAIN_MS)
            .filter_map(|r| {
                Some(Cell {
                    day_ms: r.day_ms,
                    source: Source::from_name(&r.source)?,
                    bucket: u8::try_from(r.bucket).ok()?,
                    checkpoint: Checkpoint::from_name(&r.checkpoint)?,
                    tally: Tally {
                        n: count(r.n),
                        right: count(r.ok),
                        eta_n: count(r.eta_n),
                        eta_5: count(r.eta_5),
                        eta_10: count(r.eta_10),
                        eta_20: count(r.eta_20),
                        eta_abs_s: u64::try_from(r.eta_abs_s).unwrap_or(0),
                        eta_bias_s: r.eta_bias_s,
                    },
                    dirty: false,
                })
            })
            .collect();
        self.cells.sort_by_key(|c| c.day_ms);
        let mut misses = misses;
        misses.sort_by_key(|m| (m.landed_ms, m.icao));
        let skip = misses.len().saturating_sub(MISSES_MAX);
        self.misses = misses.into_iter().skip(skip).collect();
        self.unwritten.clear();
    }

    /// Forgets the days older than `RETAIN_MS`. Returns the two bounds of the daily purge:
    /// the day before which a tally is old, and the landing before which a miss is no longer
    /// among the `MISSES_MAX` kept.
    pub fn expire(&mut self, now_ms: i64) -> (i64, i64) {
        let from = now_ms - RETAIN_MS;
        self.cells.retain(|c| c.day_ms >= from);
        (from, self.misses.front().map_or(0, |m| m.landed_ms))
    }

    /// Every tally held, oldest day first.
    pub fn entries(&self) -> impl Iterator<Item = Entry> + '_ {
        self.cells.iter().map(|c| Entry {
            day_ms: c.day_ms,
            source: c.source,
            bucket: c.bucket,
            checkpoint: c.checkpoint,
            tally: c.tally,
        })
    }

    /// The sum of the tallies of the days from `from_ms` on that `keep` takes.
    pub fn total(&self, from_ms: i64, keep: impl Fn(&Entry) -> bool) -> Tally {
        let mut sum = Tally::default();
        self.entries().filter(|e| e.day_ms >= from_ms && keep(e)).for_each(|e| sum.add(&e.tally));
        sum
    }

    /// The misses kept, newest first.
    pub fn misses(&self) -> impl Iterator<Item = &MissRow> {
        self.misses.iter().rev()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::airports;

    const T0: i64 = 1_800_000_000_000;

    fn airport(code: &str) -> AirportId {
        airports::find(code).unwrap()
    }

    fn landing(dest: Option<&str>, landed_ms: i64) -> Landing<'static> {
        let to = dest.map(airport);
        Landing {
            icao: 0x4ca6fb,
            started_ms: T0,
            landed_ms,
            callsign: Some("RYR922"),
            origin: Some(airport("EGLL")),
            dest: to,
            at: to.map_or((0.0, 0.0), |a| (a.get().lat, a.get().lon)),
            airline: true,
            late: false,
        }
    }

    /// A leg predicted to Barcelona from `T0`, with a mark every 10 minutes for `minutes`,
    /// each saying it lands `eta_min` minutes after `T0`.
    fn marks(minutes: i64, eta_min: i64) -> Marks {
        let snap = |at: i64| Snap::of(at, airport("LEBL"), Basis::Standing, BUCKET_UNSEEN, Some(T0 + eta_min * MIN_MS));
        let mut m = Marks::new(Some(Snap::of(T0, airport("LEBL"), Basis::Standing, BUCKET_UNSEEN, None)));
        for i in 0..=minutes / 3 {
            m.take(snap(T0 + i * 3 * MIN_MS));
        }
        m
    }

    #[test]
    fn a_landing_is_scored_at_both_checkpoints() {
        let mut s = Scores::default();
        let landed = T0 + 125 * MIN_MS;
        s.landed(&landing(Some("LEBL"), landed), Some(&marks(123, 131)));
        let day = landed - landed.rem_euclid(DAY_MS);
        let got: Vec<Entry> = s.entries().collect();
        let tally = Tally { n: 1, right: 1, eta_n: 1, eta_5: 0, eta_10: 1, eta_20: 1, eta_abs_s: 360, eta_bias_s: 360 };
        assert_eq!(
            got,
            [Checkpoint::First, Checkpoint::HalfHour].map(|checkpoint| Entry {
                day_ms: day,
                source: Source::Standing,
                bucket: BUCKET_UNSEEN,
                checkpoint,
                tally
            })
        );
        assert_eq!(s.misses().count(), 0);
        let (rows, misses) = s.changed();
        assert_eq!((rows.len(), misses.len()), (2, 0));
        assert_eq!(s.changed(), (vec![], vec![]), "written once");
    }

    #[test]
    fn the_half_hour_is_the_newest_mark_at_least_30_minutes_before_the_landing() {
        let m = marks(120, 131);
        let at =
            |landed_min: i64| m.before(T0 + landed_min * MIN_MS).map(|s| (i64::from(s.at_min) * MIN_MS - T0) / MIN_MS);
        // Marks at 0, 12, 24, ... 120 minutes: the fix of every third minute, 10 apart or more.
        assert_eq!(at(125), Some(84), "96 is 29 minutes before");
        assert_eq!(at(126), Some(96));
        assert_eq!(at(120 + 61), None, "the last mark is 61 minutes before: not heard since");
        assert_eq!(at(20), None, "a leg of 20 minutes has no half hour");
        assert_eq!(at(120 + 31), Some(120));
        let short = marks(10, 131);
        assert_eq!(short.before(T0 + 75 * MIN_MS), None);
    }

    #[test]
    fn a_wrong_airport_is_a_miss_and_has_no_arrival_time() {
        let mut s = Scores::default();
        let landed = T0 + 125 * MIN_MS;
        s.landed(&landing(Some("LEGE"), landed), Some(&marks(123, 125)));
        let sum = s.total(0, |_| true);
        assert_eq!((sum.n, sum.right, sum.eta_n), (2, 0, 0));
        let misses: Vec<&MissRow> = s.misses().collect();
        assert_eq!(misses.len(), 2);
        assert_eq!(
            (
                misses[0].checkpoint.as_str(),
                misses[0].predicted.as_str(),
                misses[0].actual.as_deref(),
                misses[0].eta_error_s
            ),
            ("half_hour", "LEBL", Some("LEGE"), None)
        );
        assert_eq!(misses[1].checkpoint, "first");
    }

    #[test]
    fn an_arrival_time_far_off_at_the_half_hour_is_a_miss() {
        let mut s = Scores::default();
        s.landed(&landing(Some("LEBL"), T0 + 125 * MIN_MS), Some(&marks(123, 150)));
        let misses: Vec<&MissRow> = s.misses().collect();
        assert_eq!(misses.len(), 1);
        assert_eq!((misses[0].checkpoint.as_str(), misses[0].eta_error_s), ("half_hour", Some(25 * 60)));
        assert_eq!(s.total(0, |e| e.checkpoint == Checkpoint::HalfHour).eta_20, 0);
    }

    #[test]
    fn a_landing_at_no_listed_airport_is_right_only_by_the_predicted_one() {
        let mut s = Scores::default();
        let mut l = landing(None, T0 + 125 * MIN_MS);
        let to = airport("LEBL").get();
        l.at = (to.lat + 0.09, to.lon);
        s.landed(&l, Some(&marks(123, 125)));
        assert_eq!(s.total(0, |e| e.checkpoint == Checkpoint::First).right, 1, "10 km from it");
        l.at = (to.lat + 0.5, to.lon);
        s.landed(&l, Some(&marks(123, 125)));
        let sum = s.total(0, |e| e.checkpoint == Checkpoint::First);
        assert_eq!((sum.n, sum.right), (2, 1));
    }

    #[test]
    fn a_leg_never_predicted_counts_under_an_airline_callsign_only() {
        let mut s = Scores::default();
        let l = landing(Some("LEBL"), T0);
        s.landed(&l, None);
        s.landed(&Landing { airline: false, ..l }, None);
        s.landed(&Landing { late: true, ..l }, None);
        let got: Vec<Entry> = s.entries().collect();
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].source, got[0].tally.n), (Source::None, 1));
    }

    #[test]
    fn a_leg_put_back_after_a_restart_is_not_scored_on_its_first_prediction() {
        let mut s = Scores::default();
        let mut m = Marks::new(None);
        for i in 0..=40 {
            m.take(Snap::of(T0 + i * 3 * MIN_MS, airport("LEBL"), Basis::Learned, 10, None));
        }
        s.landed(&landing(Some("LEBL"), T0 + 125 * MIN_MS), Some(&m));
        let got: Vec<Entry> = s.entries().collect();
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].checkpoint, got[0].source, got[0].bucket), (Checkpoint::HalfHour, Source::Learned, 10));
    }

    #[test]
    fn a_prediction_taken_away_before_the_half_hour_is_not_scored_there() {
        let mut s = Scores::default();
        let mut m = marks(60, 125);
        for i in 21..=41 {
            m.take(Snap::nothing(T0 + i * 3 * MIN_MS));
        }
        s.landed(&landing(Some("LEGE"), T0 + 125 * MIN_MS), Some(&m));
        let got: Vec<Entry> = s.entries().collect();
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].checkpoint, got[0].tally.n, got[0].tally.right), (Checkpoint::First, 1, 0));
    }

    #[test]
    fn the_first_prediction_takes_the_first_arrival_time_of_its_airport() {
        let mut m = Marks::new(Some(Snap::of(T0, airport("LEBL"), Basis::Standing, BUCKET_UNSEEN, None)));
        assert!(m.wants_eta());
        m.take(Snap::of(T0 + MIN_MS, airport("LEGE"), Basis::Standing, BUCKET_UNSEEN, Some(T0 + 90 * MIN_MS)));
        assert!(m.wants_eta(), "another airport's time is not its own");
        m.take(Snap::of(T0 + 2 * MIN_MS, airport("LEBL"), Basis::Standing, BUCKET_UNSEEN, Some(T0 + 120 * MIN_MS)));
        m.take(Snap::of(T0 + 3 * MIN_MS, airport("LEBL"), Basis::Standing, BUCKET_UNSEEN, Some(T0 + 130 * MIN_MS)));
        assert_eq!(m.first.eta_min, minute(T0 + 120 * MIN_MS));
    }

    #[test]
    fn buckets_say_how_sure_a_prediction_was() {
        assert_eq!(bucket(Basis::Learned, Some(1.0), 5, true), 10);
        assert_eq!(bucket(Basis::Learned, Some(0.5), 2, true), 5);
        assert_eq!(bucket(Basis::Learned, Some(1.0), 1, true), BUCKET_ONCE);
        assert_eq!(bucket_name(Source::Learned, BUCKET_ONCE), "once");
        assert_eq!(bucket(Basis::Learned, Some(0.79), 2, true), 7);
        assert_eq!(bucket(Basis::Standing, None, 0, false), BUCKET_NO_ORIGIN);
        assert_eq!(bucket(Basis::Standing, None, 0, true), BUCKET_UNSEEN);
        assert_eq!(bucket(Basis::Standing, None, 3, true), BUCKET_SEEN);
        assert_eq!(bucket_name(Source::Learned, 9), "0.9");
        assert_eq!(bucket_name(Source::Standing, BUCKET_SEEN), "seen");
    }

    #[test]
    fn tallies_and_misses_come_back_after_a_restart_and_old_ones_go() {
        let mut s = Scores::default();
        for i in 0..(MISSES_MAX as i64 + 5) {
            s.landed(&landing(Some("LEGE"), T0 + (125 + i) * MIN_MS), Some(&marks(20, 125)));
        }
        assert_eq!(s.misses().count(), MISSES_MAX);
        let (rows, misses) = s.changed();
        assert_eq!(misses.len(), MISSES_MAX + 5);
        let mut back = Scores::default();
        back.restore(&rows, misses, T0 + DAY_MS);
        assert_eq!(back.entries().collect::<Vec<_>>(), s.entries().collect::<Vec<_>>());
        assert_eq!(back.misses().collect::<Vec<_>>(), s.misses().collect::<Vec<_>>());
        assert_eq!(back.changed(), (vec![], vec![]));
        let (day, landed) = back.expire(T0 + RETAIN_MS + 2 * DAY_MS);
        assert_eq!(back.entries().count(), 0);
        assert_eq!((day, landed), (T0 + 2 * DAY_MS, T0 + 130 * MIN_MS));
        // A row from code that knows more sources is left alone.
        let odd = ScoreRow { source: "schedule".into(), ..rows[0].clone() };
        back.restore(&[odd], vec![], T0);
        assert_eq!(back.entries().count(), 0);
    }
}
