//! What usually leaves an airport and usually arrives there in the next hours, from the
//! departures `routes` holds: when each flight number left, on which days. Nothing here is a
//! schedule. A row says what a flight number has done, and nothing knows whether it will.
//!
//! A flight number's departures from one airport are split by time of day, so one flown at
//! 06:00 and at 14:00 has two habits. Each habit has a usual time, the days it was kept on,
//! and a window that is as wide as its departures were spread. It is listed when the days
//! before say it is likely to be kept today: see `Habit::sure`. The rule reads whatever days
//! there are, so it gets surer by itself as they add up. After a week the same day of the
//! week counts most.
//!
//! `Watch` counts how the flights that were listed turned out. `README.md`, "What usually
//! leaves and arrives", says what the numbers below were measured on.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::airports::{self, AirportId};
use crate::flight::Flight;
use crate::routes::{Callsign, Days, Route, Routes};
use crate::score::RETAIN_MS;

const MIN_MS: i64 = 60_000;
const DAY: i64 = 1440;
const DAY_MS: i64 = DAY * MIN_MS;

/// Flights whose usual time is at most this far ahead are listed.
pub const AHEAD_MS: i64 = 4 * 60 * MIN_MS;
/// A flight not heard leaving is listed as late for this long after its window, and then no
/// more: of those not gone by then, 1 in 10 still left that day.
pub const LATE_MS: i64 = 2 * 60 * MIN_MS;
/// Departures this far apart in the day, with none between, are of two habits.
const SPLIT_MIN: i64 = 90;
/// A departure within this of the usual time kept the habit that day.
const KEPT_MIN: i64 = 60;
/// The days looked at, newest first.
const LOOK_DAYS: i64 = 28;
/// What happened a day ago counts half as much again five days later.
const HALF_DAYS: f32 = 5.0;
/// The same day of the week counts as much as this many other days, for whether it flies.
const SAME_WEEKDAY: f32 = 16.0;
/// The same for the time it leaves at, which changes less from one weekday to another.
const SAME_WEEKDAY_TIME: f32 = 3.0;
/// A habit is likely by this much before any day is counted, with the weight of one day.
const PRIOR: f32 = 0.6;
/// A flight is listed when it is this likely to be kept, and was kept on two days or more.
const MIN_LIKELY: f32 = 0.6;
const MIN_DAYS: u32 = 2;
/// Or when it left on each of this many last days: see `Habit::daily`.
const DAILY: i64 = 5;
/// The window is three times the mean distance from the usual time, as if three departures
/// more had been 12 minutes off, and never under 25 minutes or over an hour.
const WINDOW_MIN: (i64, i64) = (25, KEPT_MIN);
const WINDOW_DEVIATIONS: f32 = 3.0;
const WINDOW_PRIOR: (f32, f32) = (3.0, 12.0);
/// How far a flight left from its habit is said only for a habit this tight, kept on this
/// many days, and only up to this far: beyond it, it is another flight.
const TIGHT_WINDOW_MIN: i64 = 30;
const TIGHT_DAYS: u32 = 3;
const TIGHT_FAR_MIN: i64 = 180;
/// The usual times are given to this many minutes: they are not known any better.
const ROUND_MIN: i64 = 5;
/// A leg heard this long ago or less is today's flight, and is no part of the habit yet.
const TODAY_MIN: i64 = 12 * 60;
/// An airport with fewer take-offs or landings in the legs held says nothing by their number.
const HEARD_MIN: u32 = 10;
/// With this many habits whose window closed, fewer than half of them heard leaving means the
/// airport is not heard.
const CLOSED_MIN: usize = 4;
/// A flight taken down is counted within this long after its two late hours, or not at all.
const JUDGED_WITHIN_MIN: i64 = 6 * 60;
/// Under this many flights on its fullest day an airport can have a day without any.
const FEW_A_DAY: u32 = 6;

/// How often something happened, of how many times it could have.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Seen {
    pub seen: u32,
    pub of: u32,
}

/// One flight number leaving one airport around one time of day, and its next time.
#[derive(Clone, PartialEq, Debug)]
pub struct Habit {
    pub callsign: Callsign,
    pub origin: AirportId,
    /// Where it goes, when at least half of its flights went there, the latest weighing more.
    pub dest: Option<AirportId>,
    /// When it would leave this time, in minutes since 1970.
    usual_min: i64,
    /// It usually leaves within this many minutes of `usual_min`, before or after.
    pub window_min: i64,
    /// On how many of the last seven days it was kept, of those on which it could be heard.
    pub days: Seen,
    /// The same for the last four weeks' days of the same name, when it keeps to some days of
    /// the week: `days` alone would read as a flight that seldom goes.
    pub weekday: Option<Seen>,
    /// The UTC days of the week it was kept on: bit 0 is Monday.
    pub days_utc: u8,
    /// On how many days it was kept, of the last `LOOK_DAYS`.
    pub kept: u32,
    /// How likely it is to be kept this time, from the days before.
    pub likely: f32,
    /// It left on each of the last `DAILY` days, so that it did not a week ago says little. It
    /// says more when it did not two weeks ago either: some fly on every day but one.
    pub daily: bool,
    /// It left on neither of the last two days, and did on both the same days a week before.
    pub stopped: bool,
    /// The typical seconds from take-off to landing.
    pub typical_s: Option<u32>,
    last_left_min: i64,
}

impl Habit {
    pub fn usual_ms(&self) -> i64 {
        self.usual_min * MIN_MS
    }

    /// When its latest flight left.
    pub fn last_left_ms(&self) -> i64 {
        self.last_left_min * MIN_MS
    }

    /// When it would land, when the flight time is known.
    pub fn arrival_ms(&self) -> Option<i64> {
        self.typical_s.map(|s| (self.usual_min + round_to(i64::from(s) / 60, ROUND_MIN)) * MIN_MS)
    }

    pub fn days_utc(&self) -> Vec<u8> {
        (0..7).filter(|d| self.days_utc >> d & 1 == 1).map(|d| d + 1).collect()
    }

    /// Whether it is likely enough to be listed, on days that a row can name.
    pub fn sure(&self) -> bool {
        let nameable = self.days.seen > 0 || self.weekday.is_some();
        self.kept >= MIN_DAYS && (self.likely >= MIN_LIKELY || self.daily) && !self.stopped && nameable
    }

    fn closes_min(&self) -> i64 {
        self.usual_min + self.window_min
    }
}

fn round_to(v: i64, step: i64) -> i64 {
    (v + step / 2).div_euclid(step) * step
}

/// The way from one time of day to another, the short way round midnight.
fn apart(from_min: i64, to_min: i64) -> i64 {
    (to_min - from_min + DAY / 2).rem_euclid(DAY) - DAY / 2
}

/// The value at which half of the weight is reached.
fn middle(values: &mut [(i64, f32)]) -> i64 {
    values.sort_unstable_by_key(|v| v.0);
    let half = values.iter().map(|v| v.1).sum::<f32>() / 2.0;
    let mut sum = 0.0;
    values
        .iter()
        .find(|v| {
            sum += v.1;
            sum >= half
        })
        .or(values.last())
        .map_or(0, |v| v.0)
}

/// A departure: when, in minutes since 1970, and where to.
type Left = (i64, AirportId);

/// Splits departures by time of day: in each part every one is at most `SPLIT_MIN` from the
/// next, and a part can go round midnight.
fn by_time_of_day(mut left: Vec<Left>) -> Vec<Vec<Left>> {
    let of_day = |l: &Left| l.0.rem_euclid(DAY);
    left.sort_unstable_by_key(|l| (of_day(l), l.0));
    let gap = |a: &Left, b: &Left| (of_day(b) - of_day(a)).rem_euclid(DAY);
    // Begin after the widest gap round the clock.
    let widest = (0..left.len()).max_by_key(|i| {
        let next = &left[(i + 1) % left.len()];
        if left.len() == 1 { DAY } else { gap(&left[*i], next) }
    });
    let begin = widest.map_or(0, |i| (i + 1) % left.len());
    left.rotate_left(begin);
    let mut parts: Vec<Vec<Left>> = Vec::new();
    for l in left {
        match parts.last_mut() {
            Some(part) if gap(part.last().unwrap_or(&l), &l) <= SPLIT_MIN => part.push(l),
            _ => parts.push(vec![l]),
        }
    }
    parts
}

/// The habits in `routes`, which are one flight number's from one airport, as they were at
/// `at_min`: no departure of the 12 hours before is read. Each has its first usual time from
/// `from_min` on. `heard` says of a UTC day since 1970 whether flights from there were heard
/// at all, since a day on which nothing was says nothing of this one.
fn habits(routes: &[Route], at_min: i64, from_min: i64, heard: &dyn Fn(i64) -> bool) -> Vec<Habit> {
    let Some(first) = routes.first() else { return Vec::new() };
    let left: Vec<Left> = routes
        .iter()
        .flat_map(|r| r.departures().map(|m| (i64::from(m), r.dest)))
        .filter(|(m, _)| *m <= at_min - TODAY_MIN)
        .collect();
    // Before this nothing is known of the days it did not fly on.
    let known_from = routes
        .iter()
        .filter(|r| r.flown_before_those())
        .filter_map(|r| r.departures().last())
        .max()
        .map_or(i64::MIN, i64::from);
    let of_part = |part: Vec<Left>| {
        let anchor = part[0].0;
        let rough = middle(&mut part.iter().map(|l| (apart(anchor, l.0), 1.0)).collect::<Vec<_>>());
        let next = from_min + (anchor + rough - from_min).rem_euclid(DAY);
        let ago = |m: i64| (next - m + DAY / 2).div_euclid(DAY);
        // Off `next` by the clock alone, whatever day it was.
        let off = |m: i64| apart(next, m);
        let fade = |days: i64, same: f32| 0.5f32.powf(days as f32 / HALF_DAYS) * if days % 7 == 0 { same } else { 1.0 };
        let weight = |m: i64| fade(ago(m), SAME_WEEKDAY_TIME);
        let shift = middle(&mut part.iter().map(|l| (off(l.0), weight(l.0))).collect::<Vec<_>>());
        let total: f32 = part.iter().map(|l| weight(l.0)).sum();
        let from_usual = |m: i64| (off(m) - shift).abs().min(KEPT_MIN);
        let mean = part.iter().map(|l| weight(l.0) * from_usual(l.0) as f32).sum::<f32>() / total;
        let n = part.len() as f32;
        let (prior_n, prior_min) = WINDOW_PRIOR;
        let window = WINDOW_DEVIATIONS * (mean * n + prior_n * prior_min) / (n + prior_n);
        let window = (window / ROUND_MIN as f32).ceil() as i64 * ROUND_MIN;

        let kept: u32 = part
            .iter()
            .filter(|l| (off(l.0) - shift).abs() <= KEPT_MIN)
            .map(|l| ago(l.0))
            .filter(|d| (1..=LOOK_DAYS).contains(d))
            .fold(0, |days, d| days | 1 << d);
        let kept_on = |d: i64| kept >> d & 1 == 1;
        // Kept, or the airport was heard and it was not.
        let counts = |d: i64| {
            let then = next + shift - d * DAY;
            kept_on(d) || (then >= known_from && heard(then.div_euclid(DAY)))
        };
        let tally = |days: &mut dyn Iterator<Item = i64>| {
            days.filter(|d| counts(*d))
                .fold(Seen { seen: 0, of: 0 }, |s, d| Seen { seen: s.seen + u32::from(kept_on(d)), of: s.of + 1 })
        };
        let (mut yes, mut all) = (PRIOR, 1.0);
        for d in (1..=LOOK_DAYS).filter(|d| counts(*d)) {
            let w = fade(d, SAME_WEEKDAY);
            all += w;
            yes += if kept_on(d) { w } else { 0.0 };
        }
        let days = tally(&mut (1..=7));
        let weekday = tally(&mut (1..=4).map(|w| w * 7));
        let some_days = weekday.seen > 0 && (days.seen as f32) < MIN_LIKELY * days.of as f32;
        // 1 January 1970 was a Thursday.
        let day_of_week = |d: i64| ((next + shift - d * DAY).div_euclid(DAY) + 3).rem_euclid(7);
        let to = |dest: AirportId| part.iter().filter(|l| l.1 == dest).map(|l| weight(l.0)).sum::<f32>();
        let dest = part.iter().map(|l| l.1).max_by(|a, b| to(*a).total_cmp(&to(*b)).then(a.cmp(b)));
        let dest = dest.filter(|d| to(*d) * 2.0 >= total);
        Habit {
            callsign: first.callsign(),
            origin: first.origin(),
            dest,
            usual_min: round_to(next + shift, ROUND_MIN),
            window_min: window.clamp(WINDOW_MIN.0, WINDOW_MIN.1),
            days,
            weekday: some_days.then_some(weekday),
            days_utc: (1..=LOOK_DAYS).filter(|d| kept_on(*d)).fold(0, |set, d| set | 1 << day_of_week(d)),
            kept: kept.count_ones(),
            likely: yes / all,
            daily: (1..=DAILY).all(kept_on) && (kept_on(14) || !counts(14)),
            stopped: (1..=2).all(|d| counts(d) && !kept_on(d) && kept_on(d + 7)),
            typical_s: dest.and_then(|d| routes.iter().find(|r| r.dest == d)?.typical_duration_s()),
            last_left_min: part.iter().map(|l| l.0).max().unwrap_or(anchor),
        }
    };
    by_time_of_day(left).into_iter().map(of_part).collect()
}

/// Whether a flight number ever left at a time of day between these two: its usual times are
/// among the times it left at, but for the rounding. This skips most of them at no cost.
fn leaves_between(routes: &[Route], from_min: i64, to_min: i64) -> bool {
    let near = |m: u32| (i64::from(m) - (from_min - ROUND_MIN)).rem_euclid(DAY) <= to_min - from_min + 2 * ROUND_MIN;
    routes.iter().any(|r| r.departures().any(near))
}

/// Whether an airport's flights were heard on a UTC day, by the days its legs left on. An
/// airport with few flights has days without any, so there all airports together tell.
fn heard(here: &Days, routes: &Routes, day: i64) -> bool {
    (here.most() < FEW_A_DAY || here.heard(day)) && routes.days().heard(day)
}

/// When a leg left, in minutes: its take-off, or when it was first heard.
fn left_min(f: &Flight) -> i64 {
    f.takeoff_ms.unwrap_or(f.started_ms).div_euclid(MIN_MS)
}

/// The legs held, by flight number: from where, when that is known, and when.
#[derive(Default)]
struct Heard(HashMap<Callsign, Vec<(Option<AirportId>, i64)>>);

impl Heard {
    fn take(&mut self, f: &Flight) {
        if let Some(callsign) = f.callsign.as_deref().and_then(Callsign::parse) {
            self.0.entry(callsign).or_default().push((f.origin, left_min(f)));
        }
    }

    /// When the flight of `habit` left, if it was heard: a leg of its flight number nearer to
    /// it than to any other habit in `all`, those of the same flight number from the same
    /// airport. A leg first heard in the air, whose airport is not known, is taken for it too,
    /// and has no time: it left before it was heard.
    fn left(&self, habit: &Habit, all: &[Habit]) -> Option<Option<i64>> {
        let off = |m: i64, h: &Habit| apart(h.usual_min, m).abs();
        let its =
            |m: i64| (m - habit.usual_min).abs() <= DAY / 2 && all.iter().all(|other| off(m, habit) <= off(m, other));
        let legs = || self.0.get(&habit.callsign).into_iter().flatten();
        let from_here = legs().filter(|(from, m)| *from == Some(habit.origin) && its(*m)).map(|(_, m)| *m);
        let in_the_air = || legs().any(|(from, m)| from.is_none() && its(*m) && *m >= habit.usual_min - 2 * KEPT_MIN);
        from_here.min_by_key(|m| (m - habit.usual_min).abs()).map(Some).or_else(|| in_the_air().then_some(None))
    }
}

/// How many of the legs held left each airport and landed there.
struct Traffic(Vec<(u32, u32)>);

impl Traffic {
    fn new() -> Traffic {
        Traffic(vec![(0, 0); airports::all().len()])
    }

    fn take(&mut self, f: &Flight) {
        if let Some(a) = f.origin {
            self.0[usize::from(a.index())].0 += 1;
        }
        if let Some(a) = f.dest {
            self.0[usize::from(a.index())].1 += 1;
        }
    }

    /// What leaves an airport comes from somewhere: with less than half as many heard leaving
    /// as landing, those that left were not heard.
    fn departures_heard(&self, airport: AirportId) -> bool {
        let (left, landed) = self.0[usize::from(airport.index())];
        landed < HEARD_MIN || left * 2 >= landed
    }

    fn arrivals_heard(&self, airport: AirportId) -> bool {
        let (left, landed) = self.0[usize::from(airport.index())];
        left < HEARD_MIN || landed * 2 >= left
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    /// Its window is not over.
    Due,
    /// Its window is over and nobody heard it leave.
    Late,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Due => "due",
            State::Late => "late",
        }
    }
}

/// What usually leaves an airport and arrives there from `LATE_MS` ago to `AHEAD_MS` ahead,
/// and was not heard leaving. Soonest first.
#[derive(Debug, Default)]
pub struct Usual {
    pub departures: Vec<(Habit, State)>,
    pub arrivals: Vec<(Habit, State)>,
    /// False when the airport's take-offs are not heard well enough to call a flight late.
    pub departures_heard: bool,
    pub arrivals_heard: bool,
}

/// Which of an airport's flights are looked at.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    Out,
    In,
}

/// `Usual` of an airport. `legs` are those held: in the air, or over for at most 12 hours.
pub fn usual<'a>(routes: &Routes, legs: impl Iterator<Item = &'a Flight>, airport: AirportId, now_ms: i64) -> Usual {
    let now = now_ms.div_euclid(MIN_MS);
    let (mut out_days, mut in_days) = (Days::default(), Days::default());
    let mut groups: Vec<(Way, &[Route])> = Vec::new();
    for group in routes.by_flight() {
        if group[0].origin() == airport {
            groups.push((Way::Out, group));
            group.iter().flat_map(Route::departures).for_each(|m| out_days.count(m));
        }
        for r in group.iter().filter(|r| r.dest == airport) {
            r.departures().for_each(|m| in_days.count(m));
        }
        if group.iter().any(|r| r.dest == airport) {
            groups.push((Way::In, group));
        }
    }
    let from = now - LATE_MS / MIN_MS - WINDOW_MIN.1;
    let ahead = now + AHEAD_MS / MIN_MS;
    // What arrives by then has left by then.
    groups.retain(|(_, group)| leaves_between(group, from, ahead));
    // Each flight number's habits, with whether it is looked at for leaving or for arriving.
    let of = |(way, group): (Way, &[Route])| {
        let days = if way == Way::Out { &out_days } else { &in_days };
        (way, habits(group, now, from, &|day| heard(days, routes, day)))
    };
    let looked: Vec<(Way, Vec<Habit>)> =
        groups.into_iter().map(of).filter(|(_, all)| all.iter().any(Habit::sure)).collect();

    let mut from_there = vec![false; airports::all().len()];
    looked.iter().for_each(|(_, all)| from_there[usize::from(all[0].origin.index())] = true);
    let (mut heard, mut traffic) = (Heard::default(), Traffic::new());
    for f in legs {
        traffic.take(f);
        if f.origin.is_none_or(|o| from_there[usize::from(o.index())]) {
            heard.take(f);
        }
    }

    let list = |way: Way| {
        let mut closed = (0, 0);
        let mut rows = Vec::new();
        for (_, all) in looked.iter().filter(|(w, _)| *w == way) {
            for h in all.iter().filter(|h| h.sure() && (way == Way::Out || h.dest == Some(airport))) {
                let left = heard.left(h, all).is_some();
                let over = h.closes_min() < now;
                if over && h.closes_min() >= now - LATE_MS / MIN_MS {
                    closed = (closed.0 + 1, closed.1 + usize::from(left));
                }
                if left || h.closes_min() < now - LATE_MS / MIN_MS {
                    continue;
                }
                let Some(at_ms) = (if way == Way::Out { Some(h.usual_ms()) } else { h.arrival_ms() }) else { continue };
                if at_ms <= ahead * MIN_MS {
                    rows.push((at_ms, h, if over { State::Late } else { State::Due }));
                }
            }
        }
        // Few of those whose time is over were heard: the airport is not, or was not lately.
        let hearing = closed.0 < CLOSED_MIN || closed.1 * 2 >= closed.0;
        rows.retain(|(_, h, s)| *s == State::Due || (hearing && traffic.departures_heard(h.origin)));
        rows.sort_by_key(|(at, h, _)| (*at, h.callsign));
        (rows.into_iter().map(|(_, h, s)| (h.clone(), s)).collect(), hearing)
    };
    let (departures, out_heard) = list(Way::Out);
    let (arrivals, in_heard) = list(Way::In);
    Usual {
        departures,
        arrivals,
        departures_heard: out_heard && traffic.departures_heard(airport),
        arrivals_heard: in_heard && traffic.arrivals_heard(airport),
    }
}

/// How far a flight left from its habit.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Off {
    pub usual_ms: i64,
    /// Above 0 when it left later than usual.
    pub off_min: i64,
    pub window_min: i64,
}

/// How far a leg left from the habit its flight number had before it. `None` when its
/// take-off was not heard, and when the habit is too loose to measure against.
pub fn off(routes: &Routes, f: &Flight) -> Option<Off> {
    f.takeoff_ms?;
    let at = left_min(f);
    let callsign = Callsign::parse(f.callsign.as_deref()?)?;
    // Whether it was likely to go does not matter: it went.
    let all = habits(routes.from(callsign, f.origin?), at, at - DAY / 2, &|_| false);
    let nearest = all.into_iter().min_by_key(|h| (h.usual_min - at).abs())?;
    let off_min = at - nearest.usual_min;
    let tight = nearest.kept >= TIGHT_DAYS && nearest.window_min <= TIGHT_WINDOW_MIN && off_min.abs() <= TIGHT_FAR_MIN;
    tight.then_some(Off { usual_ms: nearest.usual_ms(), off_min, window_min: nearest.window_min })
}

/// A `habit_scores` row: how the flights turned out that were listed as due, by the UTC day
/// of their usual time.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Deserialize, Serialize)]
pub struct HabitRow {
    pub day_ms: i64,
    pub listed: i64,
    /// Left within the window they were listed with.
    pub in_window: i64,
    /// Left earlier or later than that, up to `LATE_MS` after the window.
    pub outside: i64,
    /// Not heard leaving by then. `listed` is the three together.
    pub unheard: i64,
}

impl HabitRow {
    fn add(&mut self, o: &HabitRow) {
        self.listed += o.listed;
        self.in_window += o.in_window;
        self.outside += o.outside;
        self.unheard += o.unheard;
    }
}

/// Counts how the flights that are listed as due turn out, over every airport whose take-offs
/// are heard, whether anyone opened it or not. Each hour takes down those whose usual time is
/// one to two hours ahead, and looks at each again `LATE_MS` after its window. Those taken
/// down are lost at a restart, and are then not counted.
#[derive(Clone, Debug, Default)]
pub struct Watch {
    /// The hour since 1970 that was last taken down.
    hour: i64,
    waiting: Vec<Habit>,
    /// Oldest first.
    days: Vec<HabitRow>,
}

impl Watch {
    /// Whether `step` has anything to do, so that a tick that does not costs nothing.
    pub fn due(&self, now_ms: i64) -> bool {
        now_ms.div_euclid(60 * MIN_MS) > self.hour
    }

    /// Takes down the flights of the hour after next and counts those whose time is over.
    /// Returns the days that changed.
    pub fn step<'a>(&mut self, routes: &Routes, legs: impl Iterator<Item = &'a Flight>, now_ms: i64) -> Vec<HabitRow> {
        if !self.due(now_ms) {
            return Vec::new();
        }
        self.hour = now_ms.div_euclid(60 * MIN_MS);
        let now = now_ms.div_euclid(MIN_MS);
        let (mut heard, mut traffic) = (Heard::default(), Traffic::new());
        for f in legs {
            heard.take(f);
            traffic.take(f);
        }
        let (over, waiting): (Vec<Habit>, Vec<Habit>) =
            std::mem::take(&mut self.waiting).into_iter().partition(|h| h.closes_min() + LATE_MS / MIN_MS <= now);
        self.waiting = waiting;
        let mut changed: Vec<HabitRow> = Vec::new();
        // The legs of one that was due long ago, over a silence of the backend, are not held any more.
        let judged = |h: &Habit| h.closes_min() + LATE_MS / MIN_MS + JUDGED_WITHIN_MIN > now;
        for h in over.into_iter().filter(judged) {
            let off = heard.left(&h, &[]).flatten().map(|m| m - h.usual_min);
            let in_window = off.is_some_and(|m| m.abs() <= h.window_min);
            let near = off.is_some_and(|m| (-TIGHT_FAR_MIN..=h.window_min + LATE_MS / MIN_MS).contains(&m));
            let day_ms = h.usual_ms().div_euclid(DAY_MS) * DAY_MS;
            let one = HabitRow {
                day_ms,
                listed: 1,
                in_window: i64::from(in_window),
                outside: i64::from(near && !in_window),
                unheard: i64::from(!near),
            };
            match changed.iter_mut().find(|r| r.day_ms == day_ms) {
                Some(row) => row.add(&one),
                None => changed.push(one),
            }
        }
        for row in &mut changed {
            match self.days.iter_mut().find(|r| r.day_ms == row.day_ms) {
                Some(day) => {
                    day.add(row);
                    *row = *day;
                }
                None => self.days.push(*row),
            }
        }
        self.days.sort_unstable_by_key(|r| r.day_ms);
        self.take_down(routes, &heard, &traffic);
        changed
    }

    fn take_down(&mut self, routes: &Routes, heard: &Heard, traffic: &Traffic) {
        let from = (self.hour + 1) * 60;
        let its_hour = |m: i64| (from..from + 60).contains(&m);
        let mut days: HashMap<AirportId, Days> = HashMap::new();
        for group in routes.by_flight() {
            let here = days.entry(group[0].origin()).or_default();
            group.iter().flat_map(Route::departures).for_each(|m| here.count(m));
        }
        for group in routes.by_flight() {
            if !leaves_between(group, from, from + 60) || !traffic.departures_heard(group[0].origin()) {
                continue;
            }
            let here = &days[&group[0].origin()];
            let now = self.hour * 60;
            let all = habits(group, now, from - ROUND_MIN, &|day| self::heard(here, routes, day));
            let listed = |h: &&Habit| h.sure() && its_hour(h.usual_min) && heard.left(h, &all).is_none();
            self.waiting.extend(all.iter().filter(listed).cloned());
        }
    }

    /// Puts the stored counts back after a restart.
    pub fn restore(&mut self, rows: Vec<HabitRow>) {
        self.days = rows;
    }

    /// The counts of the days from `from_ms` on, together. `day_ms` is the first of them.
    pub fn since(&self, from_ms: i64) -> HabitRow {
        self.days.iter().filter(|r| r.day_ms >= from_ms).fold(
            HabitRow { day_ms: from_ms, ..HabitRow::default() },
            |mut sum, r| {
                sum.add(r);
                sum
            },
        )
    }

    /// Forgets the days older than counts are kept. Returns the first day kept.
    pub fn expire(&mut self, now_ms: i64) -> i64 {
        let from = now_ms - RETAIN_MS;
        self.days.retain(|r| r.day_ms >= from);
        from
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flight::FlightRow;
    use crate::routes::{Observation, RouteRow};

    const HOUR: i64 = 60;
    /// Monday 18 January 2027, 00:00 UTC, in minutes since 1970.
    const MONDAY: i64 = 20_836 * DAY;

    fn airport(code: &str) -> AirportId {
        airports::find(code).unwrap()
    }

    fn at(day: i64, hour: i64, minute: i64) -> i64 {
        MONDAY + day * DAY + hour * HOUR + minute
    }

    fn fly(routes: &mut Routes, callsign: &str, from: &str, to: &str, left_min: i64) {
        routes.learn(&Observation {
            callsign: Callsign::parse(callsign).unwrap(),
            origin: airport(from),
            dest: airport(to),
            left_ms: left_min * MIN_MS,
            duration_s: Some(7_500),
        });
    }

    /// Another flight number that leaves Gatwick every one of these days: the airport is heard.
    fn heard_daily(routes: &mut Routes, days: std::ops::Range<i64>) {
        for day in days {
            fly(routes, "EZY81", "EGKK", "EGSS", at(day, 23, 30));
        }
    }

    fn leg(callsign: &str, from: Option<&str>, to: Option<&str>, left_min: i64) -> Flight {
        let row = FlightRow {
            icao: 0x40_0000 + left_min % 0x1_0000,
            started_ms: left_min * MIN_MS,
            callsign: Some(callsign.into()),
            reg: None,
            type_code: None,
            takeoff_ms: from.map(|_| left_min * MIN_MS),
            landed_ms: None,
            status: 0,
            origin: from.map(Into::into),
            dest: to.map(Into::into),
            max_alt_ft: None,
            dist_km: 0.0,
            last_ms: left_min * MIN_MS,
            last_lat: 51.0,
            last_lon: 0.0,
            last_alt_ft: None,
            touch_and_goes: 0,
        };
        Flight::from_row(row, left_min * MIN_MS).unwrap()
    }

    fn board(routes: &Routes, legs: &[Flight], code: &str, now: i64) -> Usual {
        usual(routes, legs.iter(), airport(code), now * MIN_MS)
    }

    /// The rows as text: the flight number, how far from `now` its usual time is, the state.
    fn said(rows: &[(Habit, State)], now: i64) -> Vec<String> {
        rows.iter()
            .map(|(h, s)| format!("{} {:+} {}", h.callsign.text(), h.usual_ms() / MIN_MS - now, s.name()))
            .collect()
    }

    #[test]
    fn a_flight_kept_on_the_days_before_is_listed_with_its_usual_time() {
        let mut routes = Routes::default();
        for (day, minute) in [(0, 3), (1, 8), (2, 4), (4, 22)] {
            fly(&mut routes, "RYR922", "EGKK", "LEBL", at(day, 8, minute));
        }
        heard_daily(&mut routes, 0..5);
        let now = at(5, 6, 0);
        let u = board(&routes, &[], "EGKK", now);
        assert_eq!(said(&u.departures, now), ["RYR922 +130 due"]);
        let h = &u.departures[0].0;
        assert_eq!((h.days, h.weekday, h.kept), (Seen { seen: 4, of: 5 }, None, 4));
        assert_eq!((h.dest, h.window_min, h.days_utc()), (Some(airport("LEBL")), 30, vec![1, 2, 3, 5]));
        assert_eq!(h.last_left_ms(), at(4, 8, 22) * MIN_MS);
        // Where it goes it arrives, a flight time later, and nothing arrives where it leaves.
        let u = board(&routes, &[], "LEBL", at(5, 6, 30));
        assert!(u.departures.is_empty());
        assert_eq!(u.arrivals[0].0.arrival_ms(), Some((at(5, 8, 10) + 125) * MIN_MS));
        // Its time is more than four hours ahead.
        assert!(board(&routes, &[], "EGKK", at(5, 3, 0)).departures.is_empty());
    }

    #[test]
    fn once_is_no_habit_and_neither_is_a_flight_that_stopped() {
        let mut routes = Routes::default();
        fly(&mut routes, "RYR922", "EGKK", "LEBL", at(4, 8, 0));
        for day in 0..2 {
            fly(&mut routes, "RYR923", "EGKK", "LEBL", at(day, 8, 0));
        }
        heard_daily(&mut routes, 0..5);
        assert!(board(&routes, &[], "EGKK", at(5, 6, 0)).departures.is_empty());
    }

    #[test]
    fn a_day_on_which_nothing_was_heard_is_not_a_day_it_did_not_fly() {
        let mut routes = Routes::default();
        for day in [0, 1, 5] {
            fly(&mut routes, "RYR922", "EGKK", "LEBL", at(day, 8, 0));
        }
        let now = at(6, 6, 0);
        let u = board(&routes, &[], "EGKK", now);
        assert_eq!(said(&u.departures, now), ["RYR922 +120 due"]);
        assert_eq!(u.departures[0].0.days, Seen { seen: 3, of: 3 });
        // With others heard on the days between, it kept to three days of six.
        heard_daily(&mut routes, 0..6);
        let all = habits(routes.from(Callsign::parse("RYR922").unwrap(), airport("EGKK")), now, now, &|d| {
            routes.days().heard(d)
        });
        assert_eq!(all[0].days, Seen { seen: 3, of: 6 });
    }

    #[test]
    fn a_flight_number_flown_at_two_times_of_day_has_two_habits() {
        let mut routes = Routes::default();
        for day in 0..5 {
            fly(&mut routes, "BAW117", "EGKK", "LEBL", at(day, 6, 0));
            fly(&mut routes, "BAW117", "EGKK", "LEBL", at(day, 14, 0));
        }
        // Their mean is 10:00, when it never leaves.
        assert!(board(&routes, &[], "EGKK", at(5, 8, 30)).departures.iter().all(|(_, s)| *s == State::Late));
        let now = at(5, 12, 0);
        assert_eq!(said(&board(&routes, &[], "EGKK", now).departures, now), ["BAW117 +120 due"]);
        // This morning's flight is not this afternoon's, and an early one this afternoon is.
        let morning = leg("BAW117", Some("EGKK"), None, at(5, 6, 10));
        assert_eq!(said(&board(&routes, std::slice::from_ref(&morning), "EGKK", now).departures, now).len(), 1);
        let early = leg("BAW117", Some("EGKK"), None, at(5, 11, 50));
        assert!(board(&routes, &[morning, early], "EGKK", now).departures.is_empty());
    }

    #[test]
    fn midnight_utc_splits_neither_the_time_nor_the_days() {
        let mut routes = Routes::default();
        for (day, minute) in [(0, -10), (1, 5), (2, -5), (3, 10), (4, 0)] {
            fly(&mut routes, "JAL6", "RJTT", "KJFK", at(day, 0, minute));
        }
        let now = at(4, 22, 0);
        let u = board(&routes, &[], "RJTT", now);
        assert_eq!(said(&u.departures, now), ["JAL6 +120 due"]);
        assert_eq!((u.departures[0].0.days.seen, u.departures[0].0.window_min), (5, 25));
    }

    #[test]
    fn after_a_week_the_day_of_the_week_tells() {
        let mut routes = Routes::default();
        heard_daily(&mut routes, 0..19);
        for day in (0..19).filter(|d| d % 7 < 5) {
            fly(&mut routes, "RYR922", "EGKK", "LEBL", at(day, 8, 0));
        }
        for day in [4, 11, 18] {
            fly(&mut routes, "TOM9CB", "EGKK", "GCTS", at(day, 9, 0));
        }
        let on = |day: i64| {
            let u = board(&routes, &[], "EGKK", at(day, 6, 0));
            u.departures.iter().map(|(h, _)| h.callsign.text()).collect::<Vec<_>>()
        };
        // Day 19 is a Saturday, 21 a Monday. A weekly flight is listed on its day alone.
        assert_eq!(on(19), [""; 0]);
        heard_daily(&mut routes, 19..25);
        for day in 21..25 {
            fly(&mut routes, "RYR922", "EGKK", "LEBL", at(day, 8, 0));
        }
        let now = at(25, 6, 0);
        let u = board(&routes, &[], "EGKK", now);
        assert_eq!(said(&u.departures, now), ["RYR922 +120 due", "TOM9CB +180 due"]);
        assert_eq!(u.departures[0].0.weekday, None);
        assert_eq!(u.departures[1].0.weekday, Some(Seen { seen: 3, of: 3 }));
        assert_eq!(u.departures[1].0.days_utc(), [5]);
    }

    #[test]
    fn a_flight_of_the_last_five_days_is_listed_though_it_did_not_fly_a_week_ago() {
        let mut routes = Routes::default();
        heard_daily(&mut routes, 2..15);
        for day in 10..15 {
            fly(&mut routes, "RYR922", "EGKK", "LEBL", at(day, 8, 0));
        }
        let listed = |routes: &Routes, day: i64| board(routes, &[], "EGKK", at(day, 6, 0)).departures.len();
        assert_eq!([listed(&routes, 14), listed(&routes, 15)], [0, 1]);
        // Two weeks ago flights were heard and it was not among them.
        heard_daily(&mut routes, 1..2);
        assert_eq!(listed(&routes, 15), 0);
    }

    #[test]
    fn a_daily_flight_is_dropped_after_two_days_without_it() {
        let mut routes = Routes::default();
        for day in 0..14 {
            fly(&mut routes, "RYR922", "EGKK", "LEBL", at(day, 8, 0));
        }
        heard_daily(&mut routes, 0..15);
        assert_eq!(board(&routes, &[], "EGKK", at(15, 6, 0)).departures.len(), 1);
        heard_daily(&mut routes, 15..16);
        assert!(board(&routes, &[], "EGKK", at(16, 6, 0)).departures.is_empty());
    }

    #[test]
    fn the_usual_time_follows_a_change_of_the_clocks_within_a_week() {
        let mut routes = Routes::default();
        for day in 0..14 {
            fly(&mut routes, "RYR922", "EGKK", "LEBL", at(day, 8, 0));
        }
        let usual_on = |routes: &Routes, day: i64| {
            board(routes, &[], "EGKK", at(day, 6, 0))
                .departures
                .first()
                .map(|(h, _)| h.usual_ms() / MIN_MS - at(day, 0, 0))
        };
        let mut said = Vec::new();
        for day in 14..21 {
            said.push(usual_on(&routes, day));
            fly(&mut routes, "RYR922", "EGKK", "LEBL", at(day, 7, 0));
        }
        let (before, after) = (Some(8 * HOUR), Some(7 * HOUR));
        assert_eq!(said, [before, before, before, before, before, before, after]);
    }

    #[test]
    fn a_flight_that_goes_two_ways_names_no_destination() {
        let mut routes = Routes::default();
        for (day, to) in [(0, "LFPO"), (1, "LFPG"), (2, "EHAM"), (3, "LFPO"), (4, "LFPG"), (5, "EHAM")] {
            fly(&mut routes, "IBE5", "LEMD", to, at(day, 8, 0));
        }
        let u = board(&routes, &[], "LEMD", at(6, 6, 0));
        assert_eq!((u.departures.len(), u.departures[0].0.dest), (1, None));
        assert!(["LFPO", "LFPG", "EHAM"].iter().all(|a| board(&routes, &[], a, at(6, 6, 0)).arrivals.is_empty()));
    }

    #[test]
    fn a_flight_is_late_only_where_flights_are_heard_leaving() {
        let mut routes = Routes::default();
        for day in 0..5 {
            for (i, cs) in ["RYR1", "RYR2", "RYR3", "RYR4"].into_iter().enumerate() {
                fly(&mut routes, cs, "EGKK", "LEBL", at(day, 8, 5 * i as i64));
            }
            fly(&mut routes, "RYR5", "EGKK", "LEBL", at(day, 11, 0));
        }
        let left = |cs: &str| leg(cs, Some("EGKK"), None, at(5, 8, 12));
        let now = at(5, 9, 0);
        // Two of the four whose time is over were heard: the other two are late.
        let u = board(&routes, &[left("RYR2"), left("RYR3")], "EGKK", now);
        assert_eq!(said(&u.departures, now), ["RYR1 -60 late", "RYR4 -45 late", "RYR5 +120 due"]);
        assert!(u.departures_heard);
        // One of four: the airport is not heard, so nothing is said of the other three.
        let u = board(&routes, &[left("RYR2")], "EGKK", now);
        assert_eq!((said(&u.departures, now), u.departures_heard), (vec!["RYR5 +120 due".to_string()], false));
        // One first heard in the air, from nobody knows where, has left all the same.
        let in_the_air = leg("RYR1", None, None, at(5, 8, 20));
        let u = board(&routes, &[left("RYR2"), left("RYR3"), in_the_air], "EGKK", now);
        assert_eq!(said(&u.departures, now), ["RYR4 -45 late", "RYR5 +120 due"]);
        // Two hours after its window it is no longer listed, and not a minute before.
        let gone = |now| said(&board(&routes, &[left("RYR2"), left("RYR3")], "EGKK", now).departures, now).len();
        assert_eq!((gone(at(5, 10, 25)), gone(at(5, 10, 26)), gone(at(5, 10, 41))), (3, 2, 1));
        // Many were heard landing there and none leaving.
        let landed: Vec<Flight> =
            (0..10).map(|i| leg(&format!("EZY{}", i + 1), None, Some("EGKK"), at(5, 7, i))).collect();
        let u = board(&routes, &landed, "EGKK", at(5, 6, 0));
        assert_eq!((u.departures_heard, u.arrivals_heard, u.departures.len()), (false, true, 4));
    }

    #[test]
    fn a_flight_in_the_air_is_no_longer_expected_where_it_lands() {
        let mut routes = Routes::default();
        for day in 0..3 {
            fly(&mut routes, "RYR922", "EGKK", "LEBL", at(day, 8, 0));
        }
        let now = at(3, 8, 40);
        assert_eq!(said(&board(&routes, &[], "LEBL", now).arrivals, now), ["RYR922 -40 late"]);
        let u = board(&routes, &[leg("RYR922", Some("EGKK"), None, at(3, 8, 3))], "LEBL", now);
        assert!(u.arrivals.is_empty());
    }

    #[test]
    fn how_far_a_flight_left_from_its_habit_is_said_only_of_a_tight_one() {
        let mut routes = Routes::default();
        for day in 0..4 {
            fly(&mut routes, "RYR922", "EGKK", "LEBL", at(day, 8, day));
            fly(&mut routes, "RYR923", "EGKK", "LEBL", at(day, 8, 30 * day));
        }
        let of = |cs: &str, left: i64| off(&routes, &leg(cs, Some("EGKK"), None, left)).map(|o| o.off_min);
        assert_eq!(of("RYR922", at(4, 8, 20)), Some(20));
        assert_eq!(of("RYR922", at(4, 7, 50)), Some(-10));
        // Not of one whose times are spread, of a flight half a day off, or of an unknown one.
        assert_eq!(of("RYR923", at(4, 8, 20)), None);
        assert_eq!(of("RYR922", at(4, 18, 0)), None);
        assert_eq!(of("RYR924", at(4, 8, 20)), None);
        // The flight is not measured against itself once it has landed and is learned.
        fly(&mut routes, "RYR922", "EGKK", "LEBL", at(4, 8, 20));
        let o = off(&routes, &leg("RYR922", Some("EGKK"), None, at(4, 8, 20))).unwrap();
        assert_eq!((o.off_min, o.usual_ms, o.window_min), (20, at(4, 8, 0) * MIN_MS, 25));
        // Only when its take-off was heard.
        let mut unheard = leg("RYR922", Some("EGKK"), None, at(4, 8, 20));
        unheard.takeoff_ms = None;
        assert_eq!(off(&routes, &unheard), None);
    }

    #[test]
    fn the_watch_counts_how_the_listed_flights_turned_out() {
        let mut routes = Routes::default();
        for day in 0..4 {
            for (i, cs) in ["RYR1", "RYR2", "RYR3", "RYR4"].into_iter().enumerate() {
                fly(&mut routes, cs, "EGKK", "LEBL", at(day, 8, 10 * i as i64));
            }
        }
        let mut watch = Watch::default();
        let legs = [
            leg("RYR1", Some("EGKK"), None, at(4, 8, 20)),
            leg("RYR2", Some("EGKK"), None, at(4, 9, 5)),
            // Left before it was listed: never counted.
            leg("RYR4", Some("EGKK"), None, at(4, 5, 55)),
        ];
        let mut rows = Vec::new();
        for minute in 0..7 * HOUR {
            let now = at(4, 5, 30) + minute;
            let held = legs.iter().filter(|f| f.started_ms <= now * MIN_MS);
            rows.extend(watch.step(&routes, held, now * MIN_MS));
        }
        let day = HabitRow { day_ms: at(4, 0, 0) * MIN_MS, listed: 3, in_window: 1, outside: 1, unheard: 1 };
        assert_eq!(rows.last(), Some(&day));
        assert_eq!(watch.since(day.day_ms), day);
        assert_eq!(watch.since(day.day_ms + 1).listed, 0);
        // Taken down at 07:00 and next asked 10 hours later: whether they left is not known.
        let mut paused = Watch::default();
        assert!(paused.step(&routes, [].into_iter(), at(4, 7, 0) * MIN_MS).is_empty());
        assert!(paused.step(&routes, [].into_iter(), at(4, 17, 0) * MIN_MS).is_empty());
        // Put back after a restart it goes on counting from there.
        let mut back = Watch::default();
        back.restore(vec![day]);
        assert_eq!(back.since(0).listed, 3);
        assert_eq!(back.expire(day.day_ms + RETAIN_MS + 1), day.day_ms + 1);
        assert_eq!(back.since(0).listed, 0);
    }

    /// The cost of an airport's lists and of the hourly count, on a table and legs of the
    /// size of the live backend's: `cargo test --release habits_cost -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement"]
    fn habits_cost() {
        let all: Vec<&'static str> = airports::all().iter().take(2_000).map(|a| a.ident).collect();
        for (routes_n, legs_n) in [(82_000usize, 50_000usize), (400_000, 100_000)] {
            let ends = |i: usize| {
                let hub = i % 20;
                let spoke = 20 + i % 1_900;
                match i % 3 {
                    0 => (all[hub], all[spoke]),
                    1 => (all[spoke], all[hub]),
                    _ => (all[spoke], all[i * 7 % 1_900 + 20]),
                }
            };
            let name = |i: usize| {
                let letter = |n: usize| (b'A' + (n % 26) as u8) as char;
                format!("{}{}{}{}", letter(i / 234_000), letter(i / 9_000), letter(i), 1 + i % 9_000)
            };
            let now = at(16, 12, 0);
            let row = |i: usize| {
                let minute = (i * 37 % 1440) as i64;
                let days = (1..=14).map(|d| (d * 1440 + (i as i64 * d) % 40).to_string()).collect::<Vec<_>>().join(",");
                let last = at(15, 0, 0) + minute;
                RouteRow {
                    callsign: name(i),
                    origin: ends(i).0.into(),
                    dest: ends(i).1.into(),
                    seen: 15,
                    weight: 7.0,
                    last_ms: last * MIN_MS,
                    prev_ms: None,
                    dur_s: Some(7_500.0),
                    dur_n: 10,
                    dep_min: minute as f64,
                    days: 0x7f,
                    departures: Some(format!("{last},{days}")),
                }
            };
            let mut routes = Routes::default();
            routes.restore(&(0..routes_n).map(row).collect::<Vec<_>>(), now * MIN_MS);
            let legs: Vec<Flight> = (0..legs_n)
                .map(|i| leg(&name(i), Some(ends(i).0), Some(ends(i).1), at(16, 0, 0) + (i * 37 % 720) as i64))
                .collect();
            let hub = airports::find(all[0]).unwrap();
            let time = |f: &mut dyn FnMut()| {
                let t = std::time::Instant::now();
                (0..10).for_each(|_| f());
                t.elapsed().as_secs_f64() * 100.0
            };
            let u = usual(&routes, legs.iter(), hub, now * MIN_MS);
            let board = time(&mut || drop(usual(&routes, legs.iter(), hub, now * MIN_MS)));
            let count = time(&mut || drop(Watch::default().step(&routes, legs.iter(), now * MIN_MS)));
            println!(
                "{} routes, {legs_n} legs: {} departures and {} arrivals listed in {board:.2} ms, the hourly count {count:.1} ms",
                routes.len(),
                u.departures.len(),
                u.arrivals.len(),
            );
        }
    }
}
