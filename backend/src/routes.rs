//! Routes learned from the legs this backend saw: which airport a callsign left, where it
//! landed, how often and when. They are what a prediction rests on while a leg with the
//! same callsign is in the air. Nothing here is a schedule: a row says what was flown.
//!
//! The table lives in memory, sorted, 56 bytes a route, and `routes` in SQLite keeps it over
//! a restart: one row per callsign, origin and destination, written once for each leg that
//! ends with both airports known.

use serde::{Deserialize, Serialize};

use crate::airports::{self, AirportId};
use crate::standing;

const MIN_MS: i64 = 60_000;
const DAY_MS: i64 = 24 * 3_600_000;
/// A route is predicted only once it was flown this often. It was 2 until 27 December 2026.
/// Of 250 flight numbers sampled from the deployed backend that day, 102 legs had one
/// earlier leg from the same airport, and all 102 landed where that one had: with 1, 64.5%
/// of the 324 legs were predicted instead of 50.0%, and 97.6% of those rightly, not 96.9%.
/// The sample was two days long, so it says nothing of a number that flies elsewhere on
/// another day of the week: `score` counts the once-seen routes in a bucket of their own.
pub const MIN_OBSERVATIONS: u16 = 1;
/// A learned prediction that rests on fewer legs than this is marked `few_observations` in a
/// reply, and the apps then say how often the route was flown instead of a percentage.
pub const FEW_OBSERVATIONS: u16 = 5;
/// A route is predicted only when it has at least this share of the weight of the callsign's
/// routes from the same airport.
pub const MIN_SHARE: f32 = 0.5;
/// An observation counts half for every week of its age, so a flight number that moved to
/// another route is believed there after about as many flights as it took to believe the
/// first: 7 daily flights after a month of the old one.
pub const HALF_LIFE_MS: i64 = 7 * DAY_MS;
/// A route not flown for this long is forgotten: as long as the legs themselves are kept.
pub const EXPIRE_MS: i64 = 30 * DAY_MS;
/// The most routes held: 22.4 MB. VRS lists 647,282 steps for the whole world, and this
/// backend learns only what it sees land. At the limit a route that is not yet held is not
/// learned, until the daily purge has made room.
pub const MAX_ROUTES: usize = 400_000;
/// The typical duration and time of departure follow the last this many flights.
const TYPICAL_OVER: f32 = 10.0;
/// A time of day is held in a `u16` as this many steps a minute.
const DEP_STEPS: f32 = 40.0;
/// A route holds when it was last flown, up to this many times: two weeks of a daily flight,
/// and as long as a route is kept of one flown twice a week. `habits` reads them.
pub const DEPARTURES: usize = 15;
/// The days whose departures are counted, today included. See `Days`.
const COUNTED_DAYS: usize = 30;

/// A callsign that reads as an airline's flight: three letters, then 1 to 4 digits and
/// letters that start with a digit, with the leading zeros of its number dropped, so
/// `IBE0317` and `IBE317` are one. A registration flown as a callsign is not one, and its
/// legs are not learned: an aircraft's own trips do not repeat as a flight number's do, and
/// each would add a route.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Callsign(u64);

impl Callsign {
    pub fn parse(callsign: &str) -> Option<Callsign> {
        let (airline, rest) = standing::key(callsign)?;
        let letters = airline.iter().fold(0u64, |n, c| n * 26 + u64::from(c - b'A'));
        Some(Callsign(letters << 21 | u64::from(rest)))
    }

    pub fn text(self) -> String {
        let mut rest = self.0 & 0x1f_ffff;
        let mut out = Vec::with_capacity(7);
        for _ in 0..4 {
            let d = (rest % 37) as u8;
            rest /= 37;
            if d > 0 {
                out.push(if d <= 10 { b'0' + d - 1 } else { b'A' + d - 11 });
            }
        }
        let mut letters = self.0 >> 21;
        for _ in 0..3 {
            out.push(b'A' + (letters % 26) as u8);
            letters /= 26;
        }
        out.reverse();
        String::from_utf8(out).unwrap_or_default()
    }
}

/// A `routes` row, as written and as read back from storage.
#[derive(Clone, PartialEq, Debug, Deserialize, Serialize)]
pub struct RouteRow {
    pub callsign: String,
    /// Airport idents, as in `airports`.
    pub origin: String,
    pub dest: String,
    /// How many legs flew it since it was first learned. It is forgotten, and counts from 1
    /// again, once it was not flown for `EXPIRE_MS`.
    pub seen: i64,
    /// `seen` with each leg halved for every `HALF_LIFE_MS` of its age, as of `last_ms`.
    pub weight: f64,
    /// When the last leg that flew it left, to the minute.
    pub last_ms: i64,
    /// When the one before left.
    pub prev_ms: Option<i64>,
    /// The typical time from take-off to landing in seconds, over the legs with both observed.
    pub dur_s: Option<f64>,
    pub dur_n: i64,
    /// The typical minute of the UTC day it leaves at.
    pub dep_min: f64,
    /// The UTC days of the week it left on: bit 0 is Monday.
    pub days: i64,
    /// The latest departures, newest first and at most `DEPARTURES`: the newest in minutes
    /// since 1970, then how many minutes before it each earlier one was, with commas between.
    /// Null in a row that a build from before the column wrote. That build leaves the column as
    /// it was when it writes the row again, and its first number is then not `last_ms`.
    pub departures: Option<String>,
}

/// One leg that ended with both airports known.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Observation {
    pub callsign: Callsign,
    pub origin: AirportId,
    pub dest: AirportId,
    /// When it left: its take-off, or when it was first heard.
    pub left_ms: i64,
    /// From take-off to landing, when both were observed.
    pub duration_s: Option<u32>,
}

/// A learned route, 56 bytes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Route {
    /// The callsign, then the origin in the low 16 bits.
    key: u64,
    /// Minutes since 1970.
    last_min: u32,
    weight: f32,
    dur_mean_s: f32,
    pub seen: u16,
    /// The minute of the day in steps of `1 / DEP_STEPS`.
    dep: u16,
    pub dest: AirportId,
    dur_n: u8,
    days: u8,
    /// The departures before the last, newest first, each in minutes before `last_min`. 0 for
    /// an empty place, and those are at the end.
    before: [u16; DEPARTURES - 1],
}

fn key(callsign: Callsign, origin: AirportId) -> u64 {
    callsign.0 << 16 | u64::from(origin.index())
}

impl Route {
    pub fn callsign(&self) -> Callsign {
        Callsign(self.key >> 16)
    }

    pub fn origin(&self) -> AirportId {
        AirportId::from_index((self.key & 0xffff) as u16)
    }

    pub fn last_ms(&self) -> i64 {
        i64::from(self.last_min) * MIN_MS
    }

    /// The departures held, newest first, in minutes since 1970.
    pub fn departures(&self) -> impl Iterator<Item = u32> + '_ {
        let before = self.before.iter().take_while(|m| **m > 0).map(|m| self.last_min.saturating_sub(u32::from(*m)));
        std::iter::once(self.last_min).chain(before)
    }

    /// True when it was flown more often than the departures held say, so that nothing is
    /// known of the days before the oldest of them.
    pub fn flown_before_those(&self) -> bool {
        usize::from(self.seen) > self.departures().count()
    }

    /// The departure before the last.
    fn prev_min(&self) -> Option<u32> {
        self.departures().nth(1)
    }

    /// Takes a departure into those held, in its place. One in the same minute as another is
    /// the same, and one too old for its place to be written down is left out.
    fn hold(&mut self, left_min: u32) {
        let mut all: Vec<u32> = self.departures().chain([left_min]).collect();
        all.sort_unstable_by(|a, b| b.cmp(a));
        all.dedup();
        self.set_departures(&all);
    }

    /// Holds these departures, newest first.
    fn set_departures(&mut self, all: &[u32]) {
        let Some((last, earlier)) = all.split_first() else { return };
        self.last_min = *last;
        self.before = [0; DEPARTURES - 1];
        let ages = earlier.iter().map_while(|m| u16::try_from(last - m).ok());
        self.before.iter_mut().zip(ages).for_each(|(place, age)| *place = age);
    }

    /// The typical seconds from take-off to landing, when any leg had both observed.
    pub fn typical_duration_s(&self) -> Option<u32> {
        (self.dur_n > 0).then_some(self.dur_mean_s.round() as u32)
    }

    /// The typical minute of the UTC day it leaves at.
    pub fn typical_departure_min(&self) -> u16 {
        (f32::from(self.dep) / DEP_STEPS).round() as u16 % 1440
    }

    /// The UTC days of the week it left on, 1 for Monday to 7 for Sunday.
    pub fn days(&self) -> Vec<u8> {
        (0..7).filter(|d| self.days >> d & 1 == 1).map(|d| d + 1).collect()
    }

    fn expired(&self, now_ms: i64) -> bool {
        now_ms - self.last_ms() > EXPIRE_MS
    }

    /// What the route's observations weigh at `now_ms`: each leg counts half for every
    /// `HALF_LIFE_MS` of its age.
    pub fn weight_at(&self, now_ms: i64) -> f32 {
        let age = (now_ms - self.last_ms()).max(0) as f32 / HALF_LIFE_MS as f32;
        self.weight * 0.5f32.powf(age)
    }

    fn row(&self) -> RouteRow {
        RouteRow {
            callsign: self.callsign().text(),
            origin: self.origin().get().ident.to_string(),
            dest: self.dest.get().ident.to_string(),
            seen: i64::from(self.seen),
            weight: f64::from(self.weight),
            last_ms: self.last_ms(),
            prev_ms: self.prev_min().map(|m| i64::from(m) * MIN_MS),
            dur_s: (self.dur_n > 0).then(|| f64::from(self.dur_mean_s)),
            dur_n: i64::from(self.dur_n),
            dep_min: f64::from(self.dep) / f64::from(DEP_STEPS),
            days: i64::from(self.days),
            departures: Some(self.departures_text()),
        }
    }

    fn departures_text(&self) -> String {
        let mut text = self.last_min.to_string();
        for m in self.before.iter().take_while(|m| **m > 0) {
            text.push(',');
            text.push_str(&m.to_string());
        }
        text
    }

    /// The departures of a row, newest first. When its `departures` are missing, or are not of
    /// its last flight because a build that does not know them has written the row since, the
    /// last two that every build writes.
    fn departures_of(r: &RouteRow, last_min: u32, prev_min: Option<u32>) -> Vec<u32> {
        let mut said = r.departures.as_deref().unwrap_or("").split(',').map(|m| m.parse::<u32>().ok());
        if said.next().flatten() != Some(last_min) {
            return std::iter::once(last_min).chain(prev_min.filter(|p| *p < last_min)).collect();
        }
        let earlier = said.map_while(|m| m.filter(|m| *m > 0)).map(|m| last_min.saturating_sub(m));
        std::iter::once(last_min).chain(earlier).collect()
    }

    /// `None` for a row whose callsign or airports this code does not know.
    fn from_row(r: &RouteRow) -> Option<Route> {
        let minute = |ms: i64| u32::try_from(ms.div_euclid(MIN_MS)).ok();
        let last_min = minute(r.last_ms)?;
        let mut route = Route {
            key: key(Callsign::parse(&r.callsign)?, airports::find_ident(&r.origin)?),
            last_min,
            weight: r.weight as f32,
            dur_mean_s: r.dur_s.unwrap_or(0.0) as f32,
            seen: u16::try_from(r.seen).unwrap_or(u16::MAX),
            dep: (r.dep_min.rem_euclid(1440.0) * f64::from(DEP_STEPS)) as u16,
            dest: airports::find_ident(&r.dest)?,
            dur_n: if r.dur_s.is_some() { u8::try_from(r.dur_n).unwrap_or(u8::MAX) } else { 0 },
            days: (r.days & 0x7f) as u8,
            before: [0; DEPARTURES - 1],
        };
        route.set_departures(&Route::departures_of(r, last_min, r.prev_ms.and_then(minute)));
        Some(route)
    }
}

/// What an undone observation leaves to write.
#[derive(Clone, PartialEq, Debug)]
pub enum Undone {
    Row(RouteRow),
    /// It was the route's only leg.
    Gone {
        callsign: String,
        origin: String,
        dest: String,
    },
}

/// Why a callsign's legs from an airport say where the next one goes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Evidence {
    pub dest: AirportId,
    /// The route's share of the weight of the callsign's routes from this airport, from
    /// `MIN_SHARE` to 1.
    pub share: f32,
    /// How sure the prediction is, from `MIN_SHARE` to under 1: see `confidence`.
    pub confidence: f32,
    /// How many legs flew it.
    pub seen: u16,
    /// The typical seconds from take-off to landing, when any leg had both observed.
    pub typical_s: Option<u32>,
}

/// How sure a learned prediction is: the route's `share` of the callsign's `legs` from the
/// airport, with one more leg counted that went there and one that did not. So one flight
/// is 0.67 and not 1.0, five to the same place 0.86, twelve 0.93, and a share of a half
/// stays a half however many legs there were. The share alone said 1.0 of a single flight.
pub fn confidence(share: f32, legs: u32) -> f32 {
    let n = legs as f32;
    (share * n + 1.0) / (n + 2.0)
}

/// How many legs left on each UTC day of the last `COUNTED_DAYS`, each day in the place of its
/// number modulo that. It tells a day on which nothing was heard from one on which a flight
/// did not go.
#[derive(Clone, Copy, Debug, Default)]
pub struct Days([(u32, u32); COUNTED_DAYS]);

impl Days {
    /// Counts a departure, in minutes since 1970.
    pub fn count(&mut self, left_min: u32) {
        let day = left_min / 1440;
        let place = &mut self.0[day as usize % COUNTED_DAYS];
        if day > place.0 {
            *place = (day, 0);
        }
        place.1 += u32::from(day == place.0);
    }

    /// How many left on `day`, in days since 1970.
    pub fn on(&self, day: i64) -> u32 {
        let place = self.0[day.rem_euclid(COUNTED_DAYS as i64) as usize];
        if i64::from(place.0) == day { place.1 } else { 0 }
    }

    /// How many left on the fullest day.
    pub fn most(&self) -> u32 {
        self.0.iter().map(|(_, n)| *n).max().unwrap_or(0)
    }

    /// Whether legs were heard on `day`: at least a quarter as many as on the fullest.
    pub fn heard(&self, day: i64) -> bool {
        let n = self.on(day);
        n > 0 && n * 4 >= self.most()
    }
}

/// Every learned route, sorted by callsign, origin and destination.
#[derive(Clone, Debug, Default)]
pub struct Routes {
    rows: Vec<Route>,
    /// The days the legs learned left on, and for those before the last start the legs held.
    left: Days,
}

impl Routes {
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Every route held, expired ones included until the daily `expire`.
    pub fn all(&self) -> &[Route] {
        &self.rows
    }

    /// The routes of a callsign from every airport.
    pub fn of(&self, callsign: Callsign) -> &[Route] {
        let from = self.rows.partition_point(|r| r.key >> 16 < callsign.0);
        let to = self.rows.partition_point(|r| r.key >> 16 <= callsign.0);
        &self.rows[from..to]
    }

    /// The routes of a callsign from one airport.
    pub fn from(&self, callsign: Callsign, origin: AirportId) -> &[Route] {
        let key = key(callsign, origin);
        let from = self.rows.partition_point(|r| r.key < key);
        let to = self.rows.partition_point(|r| r.key <= key);
        &self.rows[from..to]
    }

    /// The days on which the legs learned left, over all airports.
    pub fn days(&self) -> &Days {
        &self.left
    }

    /// The routes, those of one flight number from one airport together.
    pub fn by_flight(&self) -> impl Iterator<Item = &[Route]> {
        self.rows.chunk_by(|a, b| a.key == b.key)
    }

    fn find(&self, key: u64, dest: AirportId) -> Result<usize, usize> {
        self.rows.binary_search_by(|r| (r.key, r.dest).cmp(&(key, dest)))
    }

    /// Takes a leg into its route. Returns the row to write.
    pub fn learn(&mut self, o: &Observation) -> RouteRow {
        let key = key(o.callsign, o.origin);
        let left_min = u32::try_from(o.left_ms.div_euclid(MIN_MS)).unwrap_or(0);
        let minute_of_day = (o.left_ms.rem_euclid(DAY_MS) / 1000) as f32 / 60.0;
        // 1 January 1970 was a Thursday.
        let day = 1u8 << (o.left_ms.div_euclid(DAY_MS) + 3).rem_euclid(7);
        let at = match self.find(key, o.dest) {
            Ok(at) => at,
            Err(at) => {
                let new = Route {
                    key,
                    last_min: left_min,
                    weight: 0.0,
                    dur_mean_s: 0.0,
                    seen: 0,
                    dep: (minute_of_day * DEP_STEPS) as u16,
                    dest: o.dest,
                    dur_n: 0,
                    days: 0,
                    before: [0; DEPARTURES - 1],
                };
                self.rows.insert(at, new);
                at
            }
        };
        self.left.count(left_min);
        let r = &mut self.rows[at];
        // Not flown for so long that it was forgotten, though the daily purge has not taken
        // it yet: this leg is its first again.
        if r.seen > 0 && r.expired(o.left_ms) {
            (r.seen, r.before, r.dur_n, r.dur_mean_s, r.days) = (0, [0; DEPARTURES - 1], 0, 0.0, 0);
            (r.last_min, r.dep) = (left_min, (minute_of_day * DEP_STEPS) as u16);
        }
        if r.seen == 0 {
            r.weight = 1.0;
        } else if left_min > r.last_min {
            r.weight = r.weight_at(i64::from(left_min) * MIN_MS) + 1.0;
            r.hold(left_min);
        } else {
            // Learned out of order, as when the earlier leg was the longer one.
            r.weight += 1.0;
            r.hold(left_min);
        }
        r.seen = r.seen.saturating_add(1);
        r.days |= day;
        let over = f32::from(r.seen).min(TYPICAL_OVER);
        let held = f32::from(r.dep) / DEP_STEPS;
        // The mean of times of day goes the short way round midnight.
        let step = (minute_of_day - held + 720.0).rem_euclid(1440.0) - 720.0;
        r.dep = ((held + step / over).rem_euclid(1440.0) * DEP_STEPS) as u16;
        if let Some(s) = o.duration_s {
            r.dur_n = r.dur_n.saturating_add(1);
            r.dur_mean_s += (s as f32 - r.dur_mean_s) / f32::from(r.dur_n).min(TYPICAL_OVER);
        }
        r.row()
    }

    /// Takes back a leg that `learn` took and that then flew on. Only the route's latest
    /// leg can be taken back, which is the one that just ended. Its count, weight and last
    /// time are put back. The typical times and the days keep what the leg gave them.
    pub fn unlearn(&mut self, o: &Observation) -> Option<Undone> {
        let at = self.find(key(o.callsign, o.origin), o.dest).ok()?;
        let r = &mut self.rows[at];
        if i64::from(r.last_min) != o.left_ms.div_euclid(MIN_MS) {
            return None;
        }
        if r.seen <= 1 {
            let gone = self.rows.remove(at).row();
            return Some(Undone::Gone { callsign: gone.callsign, origin: gone.origin, dest: gone.dest });
        }
        r.seen -= 1;
        let before = (r.weight - 1.0).max(0.0);
        let earlier: Vec<u32> = r.departures().skip(1).collect();
        // The weight as of the leg before: undo the decay that `learn` applied up to this one.
        r.weight = match earlier.first() {
            Some(prev) => before * 2f32.powf((i64::from(r.last_min - prev) * MIN_MS) as f32 / HALF_LIFE_MS as f32),
            None => before,
        };
        r.set_departures(&earlier);
        Some(Undone::Row(r.row()))
    }

    /// Where the callsign's legs from `origin` say the next one goes, when they say it
    /// clearly enough:
    ///
    /// 1. the route was flown at least `MIN_OBSERVATIONS` times, which is once,
    /// 2. it is where the callsign's latest leg from this airport went, and
    /// 3. it holds at least `MIN_SHARE` of the weight of the callsign's routes from here.
    ///
    /// So one diverted flight stops the prediction for the next flight only, and a flight
    /// number moved to another route is predicted there once the new route outweighs the old.
    pub fn predict(&self, callsign: Callsign, origin: AirportId, now_ms: i64) -> Option<Evidence> {
        let known = || self.from(callsign, origin).iter().filter(|r| !r.expired(now_ms));
        let latest = known().max_by_key(|r| (r.last_min, r.seen))?;
        let total: f32 = known().map(|r| r.weight_at(now_ms)).sum();
        let share = if total > 0.0 { latest.weight_at(now_ms) / total } else { 0.0 };
        let legs: u32 = known().map(|r| u32::from(r.seen)).sum();
        (latest.seen >= MIN_OBSERVATIONS && share >= MIN_SHARE).then_some(Evidence {
            dest: latest.dest,
            share,
            confidence: confidence(share, legs),
            seen: latest.seen,
            typical_s: latest.typical_duration_s(),
        })
    }

    /// The route's share as `predict` weighs it, and whether `predict` names it now.
    pub fn share_of(&self, route: &Route, now_ms: i64) -> (f32, bool) {
        let callsign = route.callsign();
        let known = || self.from(callsign, route.origin()).iter().filter(|r| !r.expired(now_ms));
        let total: f32 = known().map(|r| r.weight_at(now_ms)).sum();
        let share = if total > 0.0 && !route.expired(now_ms) { route.weight_at(now_ms) / total } else { 0.0 };
        let predicted = self.predict(callsign, route.origin(), now_ms).is_some_and(|e| e.dest == route.dest);
        (share, predicted)
    }

    /// Where the callsign's latest leg from `origin` went, whatever its evidence.
    pub fn latest_from(&self, callsign: Callsign, origin: AirportId, now_ms: i64) -> Option<&Route> {
        self.from(callsign, origin).iter().filter(|r| !r.expired(now_ms)).max_by_key(|r| (r.last_min, r.seen))
    }

    /// Forgets the routes not flown for `EXPIRE_MS`. `store::PURGE_ROUTES` deletes the same
    /// rows. Returns how many went.
    pub fn expire(&mut self, now_ms: i64) -> usize {
        let before = self.rows.len();
        self.rows.retain(|r| !r.expired(now_ms));
        self.rows.shrink_to(self.rows.len() + self.rows.len() / 8);
        before - self.rows.len()
    }

    /// True when no route that is not yet held can be learned.
    pub fn full(&self) -> bool {
        self.rows.len() >= MAX_ROUTES
    }

    /// True when the leg's route is held, so learning it adds none.
    pub fn knows(&self, o: &Observation) -> bool {
        self.find(key(o.callsign, o.origin), o.dest).is_ok()
    }

    /// Puts the stored routes back after a restart.
    pub fn restore(&mut self, rows: &[RouteRow], now_ms: i64) {
        self.rows.clear();
        self.restore_page(rows, now_ms);
        self.restored();
    }

    /// Takes one page of stored routes, so a start never holds the whole table as rows.
    /// Returns false once `MAX_ROUTES` are held: the pages after it are not wanted. Call
    /// `restored` after the last page.
    pub fn restore_page(&mut self, rows: &[RouteRow], now_ms: i64) -> bool {
        let room = MAX_ROUTES.saturating_sub(self.rows.len());
        self.rows.extend(rows.iter().filter_map(Route::from_row).filter(|r| !r.expired(now_ms)).take(room));
        !self.full()
    }

    /// Orders what the pages gave. They come in the order of the callsigns' text, and the
    /// table is searched in the order of their packed form.
    pub fn restored(&mut self) {
        self.rows.sort_unstable_by_key(|r| (r.key, r.dest));
        self.rows.dedup_by_key(|r| (r.key, r.dest));
        self.rows.shrink_to(self.rows.len() + self.rows.len() / 8);
        self.left = Days::default();
        self.rows.iter().flat_map(Route::departures).for_each(|m| self.left.count(m));
    }

    /// `(routes, bytes held, bytes of room for routes not held)`.
    #[cfg(any(test, feature = "replay"))]
    pub(crate) fn memory(&self) -> (usize, usize, usize) {
        let held = self.rows.len() * size_of::<Route>();
        (self.rows.len(), held, self.rows.capacity() * size_of::<Route>() - held)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_800_000_000_000;
    const HOUR: i64 = 3_600_000;

    fn airport(code: &str) -> AirportId {
        airports::find(code).unwrap()
    }

    fn leg(callsign: &str, from: &str, to: &str, left_ms: i64) -> Observation {
        Observation {
            callsign: Callsign::parse(callsign).unwrap(),
            origin: airport(from),
            dest: airport(to),
            left_ms,
            duration_s: Some(7_500),
        }
    }

    fn predicted(routes: &Routes, callsign: &str, from: &str, now_ms: i64) -> Option<(&'static str, u16)> {
        let e = routes.predict(Callsign::parse(callsign).unwrap(), airport(from), now_ms)?;
        Some((e.dest.get().ident, (e.share * 100.0).round() as u16))
    }

    #[test]
    fn a_route_flown_a_few_times_is_not_certain() {
        let round = |share, legs| (confidence(share, legs) * 100.0).round() as u16;
        assert_eq!(
            [round(1.0, 1), round(1.0, 2), round(1.0, 5), round(1.0, 12), round(1.0, 300)],
            [67, 75, 86, 93, 100]
        );
        assert!(confidence(1.0, 60_000) < 1.0);
        // A share of a half stays a half, so what `predict` names is never under `MIN_SHARE`.
        assert_eq!([round(0.5, 2), round(0.5, 40), round(0.6, 10)], [50, 50, 58]);
        let mut routes = Routes::default();
        routes.learn(&leg("BAW117", "EGLL", "KJFK", T0));
        let e = routes.predict(Callsign::parse("BAW117").unwrap(), airport("EGLL"), T0 + DAY_MS).unwrap();
        assert_eq!((e.share, e.seen, (e.confidence * 100.0).round()), (1.0, 1, 67.0));
    }

    #[test]
    fn a_callsign_packs_into_37_bits_and_reads_back() {
        assert_eq!(size_of::<Route>(), 56);
        for cs in ["RYR922", "BAW1", "EZY12KP", "ZZZ9ZZZ", "AAA0", "IBE317"] {
            let packed = Callsign::parse(cs).unwrap();
            assert_eq!(packed.text(), cs);
            assert!(packed.0 < 1 << 36, "{cs}");
        }
        assert_eq!(Callsign::parse("IBE0317").unwrap().text(), "IBE317");
        assert_eq!(Callsign::parse("GABCD"), None);
        assert_eq!(Callsign::parse("N123AB"), None);
        // The order of the packed form keeps a callsign's routes together.
        assert!(Callsign::parse("RYR922") < Callsign::parse("RYR923"));
        assert!(airports::all().len() <= usize::from(u16::MAX));
    }

    #[test]
    fn a_route_is_predicted_from_its_first_flight_on() {
        let mut routes = Routes::default();
        assert_eq!(predicted(&routes, "RYR922", "EGLL", T0), None);
        let first = routes.learn(&leg("RYR922", "EGLL", "LEBL", T0));
        assert_eq!((first.seen, first.weight, first.prev_ms, first.days), (1, 1.0, None, 1 << 4));
        assert_eq!((first.callsign.as_str(), first.origin.as_str(), first.dest.as_str()), ("RYR922", "EGLL", "LEBL"));
        // Once is enough: see `MIN_OBSERVATIONS`.
        assert_eq!(predicted(&routes, "RYR922", "EGLL", T0 + DAY_MS), Some(("LEBL", 100)));
        let second = routes.learn(&leg("RYR922", "EGLL", "LEBL", T0 + DAY_MS));
        assert_eq!((second.seen, second.prev_ms, second.days), (2, Some(T0 - T0.rem_euclid(MIN_MS)), 1 << 4 | 1 << 5));
        assert!((second.weight - (1.0 + 0.5f64.powf(1.0 / 7.0))).abs() < 1e-4, "{}", second.weight);
        assert_eq!(predicted(&routes, "RYR922", "EGLL", T0 + 2 * DAY_MS), Some(("LEBL", 100)));
        // Only from where it was flown, and only under its own callsign.
        assert_eq!(predicted(&routes, "RYR922", "LEBL", T0 + 2 * DAY_MS), None);
        assert_eq!(predicted(&routes, "RYR923", "EGLL", T0 + 2 * DAY_MS), None);
        assert_eq!(routes.len(), 1);
    }

    #[test]
    fn one_diversion_stops_the_prediction_for_the_next_flight_only() {
        let mut routes = Routes::default();
        for day in 0..10 {
            routes.learn(&leg("RYR922", "EGLL", "LEBL", T0 + day * DAY_MS));
        }
        routes.learn(&leg("RYR922", "EGLL", "LEGE", T0 + 10 * DAY_MS));
        // Its latest flight went elsewhere: nothing is said for the next.
        assert_eq!(predicted(&routes, "RYR922", "EGLL", T0 + 11 * DAY_MS), None);
        routes.learn(&leg("RYR922", "EGLL", "LEBL", T0 + 11 * DAY_MS));
        assert_eq!(predicted(&routes, "RYR922", "EGLL", T0 + 12 * DAY_MS), Some(("LEBL", 88)));
    }

    #[test]
    fn a_callsign_moved_to_another_route_is_predicted_there_once_it_outweighs_the_old() {
        let mut routes = Routes::default();
        for day in 0..30 {
            routes.learn(&leg("BAW117", "EGLL", "KJFK", T0 + day * DAY_MS));
        }
        let mut said = Vec::new();
        for day in 30..40 {
            said.push(predicted(&routes, "BAW117", "EGLL", T0 + day * DAY_MS).map(|p| p.0));
            routes.learn(&leg("BAW117", "EGLL", "KBOS", T0 + day * DAY_MS));
        }
        // The first flight to Boston is predicted to New York. Then nothing is said until
        // Boston holds half the weight, after its 7th flight.
        let none = None::<&str>;
        assert_eq!(said[0], Some("KJFK"));
        assert_eq!(said[1..7], [none; 6]);
        assert_eq!(said[7..], [Some("KBOS"); 3]);
    }

    #[test]
    fn a_route_not_flown_for_30_days_is_forgotten() {
        let mut routes = Routes::default();
        routes.learn(&leg("RYR922", "EGLL", "LEBL", T0));
        routes.learn(&leg("RYR922", "EGLL", "LEBL", T0 + DAY_MS));
        routes.learn(&leg("EZY81", "EGKK", "EGSS", T0 + 20 * DAY_MS));
        let last = T0 + DAY_MS - T0.rem_euclid(MIN_MS);
        assert_eq!(predicted(&routes, "RYR922", "EGLL", last + EXPIRE_MS), Some(("LEBL", 100)));
        // Past that it is not predicted, whether the daily purge has run or not.
        assert_eq!(predicted(&routes, "RYR922", "EGLL", last + EXPIRE_MS + 1), None);
        assert_eq!(routes.expire(last + EXPIRE_MS), 0);
        assert_eq!(routes.expire(last + EXPIRE_MS + 1), 1);
        assert_eq!(routes.all().iter().map(|r| r.callsign().text()).collect::<Vec<_>>(), ["EZY81"]);
    }

    #[test]
    fn a_route_flown_again_after_it_expired_counts_from_one() {
        let mut routes = Routes::default();
        for day in 0..5 {
            routes.learn(&leg("RYR922", "EGLL", "LEBL", T0 + day * DAY_MS));
        }
        // Flown again 31 days later, before the daily purge forgot it.
        let again = T0 + 4 * DAY_MS + EXPIRE_MS + DAY_MS;
        let row = routes.learn(&leg("RYR922", "EGLL", "LEBL", again));
        assert_eq!((row.seen, row.weight, row.prev_ms, row.dur_n), (1, 1.0, None, 1));
        assert_eq!(predicted(&routes, "RYR922", "EGLL", again + DAY_MS), Some(("LEBL", 100)));
        assert_eq!(
            routes.predict(Callsign::parse("RYR922").unwrap(), airport("EGLL"), again + DAY_MS).map(|e| e.seen),
            Some(1)
        );
        assert_eq!(routes.len(), 1);
    }

    #[test]
    fn a_leg_that_flew_on_is_taken_back() {
        let mut routes = Routes::default();
        let once = leg("RYR922", "EGLL", "LEBL", T0);
        routes.learn(&once);
        let gone = Undone::Gone { callsign: "RYR922".into(), origin: "EGLL".into(), dest: "LEBL".into() };
        assert_eq!(routes.unlearn(&once), Some(gone));
        assert!(routes.is_empty());
        assert_eq!(routes.unlearn(&once), None);

        let before = routes.learn(&once);
        let again = leg("RYR922", "EGLL", "LEBL", T0 + DAY_MS);
        routes.learn(&again);
        // Not the latest leg of its route: nothing to take back.
        assert_eq!(routes.unlearn(&once), None);
        let Some(Undone::Row(after)) = routes.unlearn(&again) else { panic!("a row") };
        assert_eq!((after.seen, after.last_ms, after.prev_ms), (before.seen, before.last_ms, before.prev_ms));
        assert!((after.weight - before.weight).abs() < 1e-4, "{} against {}", after.weight, before.weight);
    }

    #[test]
    fn the_typical_times_follow_the_flights_and_cross_midnight_the_short_way() {
        let mut routes = Routes::default();
        // Leaves at 23:50, 00:10 and 23:55 UTC, on a Monday, a Wednesday and a Thursday.
        let monday = 20_836 * DAY_MS;
        let mut row = None;
        for (day, minute, duration_s) in [(0, 1430, 7_200), (2, 10, 7_800), (3, 1435, 7_500)] {
            let left_ms = monday + day * DAY_MS + minute * MIN_MS;
            let o = Observation { duration_s: Some(duration_s), ..leg("BAW117", "EGLL", "KJFK", left_ms) };
            row = Some(routes.learn(&o));
        }
        let row = row.unwrap();
        assert!((row.dep_min - 1438.3).abs() < 0.2, "{}", row.dep_min);
        assert_eq!((row.days, row.dur_n, row.dur_s.map(f64::round)), (0b1101, 3, Some(7_500.0)));
        let r = routes.all()[0];
        assert_eq!((r.typical_departure_min(), r.typical_duration_s(), r.days()), (1438, Some(7_500), vec![1, 3, 4]));
        // A leg whose take-off or landing was not observed gives no duration.
        let unobserved = Observation { duration_s: None, ..leg("EZY81", "EGKK", "EGSS", monday) };
        assert_eq!(routes.learn(&unobserved).dur_s, None);
    }

    #[test]
    fn a_route_holds_its_latest_departures_in_order() {
        let mut routes = Routes::default();
        let days = |routes: &Routes| -> Vec<i64> {
            routes.all()[0].departures().map(|m| (i64::from(m) * MIN_MS - T0) / DAY_MS).collect()
        };
        for day in [0, 1, 3] {
            routes.learn(&leg("RYR922", "EGLL", "LEBL", T0 + day * DAY_MS));
        }
        // The leg of the day between ended last. Learning a minute again adds none.
        let row = routes.learn(&leg("RYR922", "EGLL", "LEBL", T0 + 2 * DAY_MS));
        assert_eq!((days(&routes), row.departures), (vec![3, 2, 1, 0], Some("30004320,1440,2880,4320".into())));
        assert!(!routes.all()[0].flown_before_those());
        for day in 4..20 {
            routes.learn(&leg("RYR922", "EGLL", "LEBL", T0 + day * DAY_MS));
        }
        assert_eq!(days(&routes), (5..20).rev().collect::<Vec<_>>());
        assert!(routes.all()[0].flown_before_those());
        // One taken back uncovers the one before it.
        routes.unlearn(&leg("RYR922", "EGLL", "LEBL", T0 + 19 * DAY_MS));
        assert_eq!(days(&routes)[..2], [18, 17]);
        // The days are counted over all routes, and one without a flight is not a heard one.
        let day = T0.div_euclid(DAY_MS);
        assert_eq!([routes.days().on(day), routes.days().on(day + 18), routes.days().on(day + 20)], [1, 1, 0]);
        assert!(routes.days().heard(day + 18) && !routes.days().heard(day + 20));
    }

    #[test]
    fn pages_put_the_table_back_as_one_read_does_and_stop_at_the_most_it_holds() {
        let row = |n: usize| RouteRow {
            callsign: format!(
                "Z{}{}{}",
                (b'A' + (n / 234_000) as u8) as char,
                (b'A' + (n / 9_000 % 26) as u8) as char,
                1 + n % 9_000
            ),
            origin: "EGLL".into(),
            dest: "LEBL".into(),
            seen: 2,
            weight: 2.0,
            last_ms: T0,
            prev_ms: None,
            dur_s: None,
            dur_n: 0,
            dep_min: 0.0,
            days: 1,
            departures: None,
        };
        let rows: Vec<RouteRow> = (0..12).map(row).collect();
        let mut whole = Routes::default();
        whole.restore(&rows, T0);
        let mut paged = Routes::default();
        // The pages come in the order of the text, which is not the order the table is searched in.
        for page in rows.rchunks(5) {
            assert!(paged.restore_page(page, T0));
        }
        paged.restored();
        assert_eq!((paged.len(), paged.all()), (12, whole.all()));

        let mut routes = Routes::default();
        let many: Vec<RouteRow> = (0..MAX_ROUTES - 1).map(row).collect();
        assert!(routes.restore_page(&many, T0));
        let more: Vec<RouteRow> = (MAX_ROUTES - 1..MAX_ROUTES + 10).map(row).collect();
        assert!(!routes.restore_page(&more, T0), "no room for another page");
        routes.restored();
        assert_eq!((routes.len(), routes.full()), (MAX_ROUTES, true));
        // At the limit a route it holds is still learned from, and no other is.
        assert!(routes.knows(&leg("ZAA1", "EGLL", "LEBL", T0)));
        assert!(!routes.knows(&leg("RYR922", "EGLL", "LEBL", T0)));
        assert_eq!(routes.memory().1, MAX_ROUTES * 56);
    }

    #[test]
    fn the_rows_put_the_table_back_as_it_was() {
        let mut routes = Routes::default();
        let mut rows = Vec::new();
        for (i, (cs, from, to)) in [
            ("RYR922", "EGLL", "LEBL"),
            ("BAW117", "EGLL", "KJFK"),
            ("RYR922", "EGLL", "LEGE"),
            ("RYR922", "LEBL", "EGLL"),
        ]
        .into_iter()
        .enumerate()
        {
            for day in 0..=i as i64 {
                rows.push(routes.learn(&leg(cs, from, to, T0 + day * DAY_MS + i as i64 * HOUR)));
            }
        }
        // The last row written for each route is what storage holds.
        let mut stored: std::collections::BTreeMap<(String, String, String), RouteRow> = Default::default();
        for r in rows {
            stored.insert((r.callsign.clone(), r.origin.clone(), r.dest.clone()), r);
        }
        let stored: Vec<RouteRow> = stored.into_values().rev().collect();
        let mut back = Routes::default();
        back.restore(&stored, T0 + 5 * DAY_MS);
        assert_eq!(back.all(), routes.all());
        assert_eq!(back.all().iter().map(Route::row).collect::<Vec<_>>().len(), 4);
        let ryr = Callsign::parse("RYR922").unwrap();
        assert_eq!(back.of(ryr).len(), 3);
        assert_eq!(back.from(ryr, airport("EGLL")).len(), 2);
        assert_eq!(back.from(ryr, airport("EGKK")).len(), 0);
        // A start long after leaves the expired ones out, and a row of an airport that left
        // the table is skipped.
        let mut late = Routes::default();
        late.restore(&stored, T0 + 40 * DAY_MS);
        assert!(late.is_empty());
        let unknown = RouteRow { origin: "ZZZZ".into(), ..stored[0].clone() };
        back.restore(&[unknown], T0);
        assert!(back.is_empty());
    }
}
