//! The map as it was at a past moment, for `/v1/playback`.
//!
//! The tracks are stored by aircraft, so "every aircraft in this box between two times" would
//! read a page here and there of a file of many gigabytes for each of thousands of legs. So
//! the same tracks are kept once more, by time: a tile holds what was flown in one 10° cell of
//! the map in one step of 15 minutes, and a request reads the few tiles of its box. Tiles are
//! made in the background, `Playback::work` a small piece at a time, and a step is served once
//! all of its tiles are written.
//!
//! The tracks come from two places that stay apart, as the rows they are made from do: the
//! legs of adsb.lol's archive, in `archive_tiles`, and the legs this backend heard, in
//! `playback_tiles`. A reply names the source of each track. What the feed switches withhold
//! of the backend's own rows is withheld here too, when a tile is made and when it is served.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt::Write as _;
use std::rc::Rc;

use serde_json::{Value as Json, json};

use crate::archive;
use crate::flight::{Flight, GAP_MS, Status};
use crate::model::{Bbox, Icao, Text};
use crate::store;
use crate::track::{self, Point};
use crate::tracker::Tracker;

const DAY_MS: i64 = 86_400_000;
/// How much one reply plays. A step begins at a multiple of it.
pub const STEP_MS: i64 = 15 * 60_000;
const STEP_S: i64 = STEP_MS / 1000;
const STEPS_A_DAY: i64 = DAY_MS / STEP_MS;
/// The side of a cell in degrees, and the cells round the globe and from pole to pole.
const CELL_DEG: i64 = 10;
const CELLS_ROUND: i64 = 360 / CELL_DEG;
const CELLS_UP: i64 = 180 / CELL_DEG;
/// Ids a step takes: two for each cell, and some to spare.
const IDS_A_STEP: i64 = 2_048;
/// A cell's tracks are two tiles: one aircraft in this many, and the others. A wide view is
/// answered from the first alone.
const SPARSE: u32 = 8;
/// About how many tracks a reply holds at most. A box with more gets one aircraft in 2, 4, 8
/// or 16, and the reply says so.
const MAX_TRACKS: usize = 3_000;
/// The thinnest sample.
pub const MAX_ONE_IN: u32 = 16;
/// What `source` says of a track this backend heard itself.
pub const OWN: &str = "skytrace";

/// A step of the backend's own tracks is made this long after it ended: a fix is served until
/// it is 3 minutes old, so a later one is not expected.
const OWN_DELAY_MS: i64 = 3 * 60_000;
/// How long after an aircraft's latest leg ended memory still holds it, less an hour to be
/// sure. See `flight::RECENT_MS`.
const HELD_MS: i64 = 11 * 3_600_000;
/// A segment spans at most `track::SEGMENT_MAX_MS` and the silence that ended it, so one that
/// reaches into a step began at most this long before it.
const SEGMENT_REACH_MS: i64 = 2 * 3_600_000;
/// No leg lasts longer, so a step holds legs of its own day and of the days beside it.
const LEG_MAX_MS: i64 = DAY_MS;

// How much one call of `work` does. Each is a few milliseconds, also when none of the pages
// it reads is in memory: see "Playback" in README.md.
const SCAN_ROWS: i64 = 4_000;
const LOOK_UP: usize = 100;
const LOAD_ARCHIVE: usize = 40;
const LOAD_OWN: usize = 12;
const CUT_LEGS: usize = 1_000;
const WRITE_BYTES: usize = 96 << 10;

/// The first byte of a tile.
const CODEC: u8 = 1;

/// The bytes of replies kept in memory.
const CACHE_BYTES: usize = 8 << 20;
/// A reply that is not in the cache is made at its turn. The turns are this far apart, so two are
/// never made back to back: a live request or a feed's answer that waits gets in between.
const TURN_MS: i64 = 150;
/// The longest a request waits for its turn. One that would wait longer is told to ask again.
const LONGEST_WAIT_MS: i64 = 1_200;

/// A value of a row or of a statement.
#[derive(Clone, PartialEq, Debug)]
pub enum Value {
    Null,
    Int(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

impl Value {
    fn int(&self) -> Option<i64> {
        match self {
            Value::Int(v) => Some(*v),
            Value::Real(v) => Some(*v as i64),
            _ => None,
        }
    }

    fn text(self) -> Option<String> {
        match self {
            Value::Text(s) => Some(s),
            _ => None,
        }
    }

    fn blob(self) -> Option<Vec<u8>> {
        match self {
            Value::Blob(b) => Some(b),
            _ => None,
        }
    }
}

/// The database: the Durable Object's in the Worker, a file or memory in the tests.
pub trait Sql {
    fn run(&self, query: &str, binds: Vec<Value>) -> Result<Vec<Vec<Value>>, String>;
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Source {
    Archive,
    Own,
}

impl Source {
    const ALL: [Source; 2] = [Source::Archive, Source::Own];

    fn code(self) -> i64 {
        match self {
            Source::Archive => 0,
            Source::Own => 1,
        }
    }

    fn of(code: i64) -> Option<Source> {
        Source::ALL.into_iter().find(|s| s.code() == code)
    }

    pub fn name(self) -> &'static str {
        match self {
            Source::Archive => archive::SOURCE,
            Source::Own => OWN,
        }
    }

    fn tiles(self) -> store::Tiles {
        match self {
            Source::Archive => store::ARCHIVE_TILES,
            Source::Own => store::PLAYBACK_TILES,
        }
    }
}

/// A point of a track as a tile keeps it: whole seconds since 1970, 1e-4 degrees (11 m), 25 ft,
/// knots and degrees. 0 ft is the ground, as in a stored track.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Pt {
    t: u32,
    lat: i32,
    lon: i32,
    alt: i16,
    gs: u16,
    track: u16,
}

const E4: f64 = 1e4;
const HALF_ROUND: i32 = 1_800_000;

impl Pt {
    fn of(p: &Point) -> Pt {
        Pt {
            t: p.t_ms.div_euclid(1000) as u32,
            lat: (p.lat * E4).round() as i32,
            lon: (p.lon * E4).round() as i32,
            alt: (f64::from(p.alt_ft) / 25.0).round() as i16,
            gs: p.gs_kt.round() as u16,
            track: p.track.round().rem_euclid(360.0) as u16,
        }
    }

    /// The place at `t`, between two points, on the straight line the apps draw.
    fn between(a: &Pt, b: &Pt, t: u32) -> Pt {
        let k = f64::from(t - a.t) / f64::from(b.t - a.t);
        let along = |a: i32, d: i32| a + (f64::from(d) * k).round() as i32;
        let mut turn = i32::from(b.track) - i32::from(a.track);
        turn -= 360 * ((turn + 180).div_euclid(360));
        Pt {
            t,
            lat: along(a.lat, b.lat - a.lat),
            lon: round_globe(along(a.lon, short_way(b.lon - a.lon))),
            alt: along(i32::from(a.alt), i32::from(b.alt) - i32::from(a.alt)) as i16,
            gs: along(i32::from(a.gs), i32::from(b.gs) - i32::from(a.gs)) as u16,
            track: along(i32::from(a.track), turn).rem_euclid(360) as u16,
        }
    }

    fn cell(&self) -> u16 {
        let side = CELL_DEG as i32 * 10_000;
        let up = ((self.lat + HALF_ROUND / 2) / side).clamp(0, CELLS_UP as i32 - 1);
        let round = ((self.lon + HALF_ROUND) / side).clamp(0, CELLS_ROUND as i32 - 1);
        (up * CELLS_ROUND as i32 + round) as u16
    }
}

fn short_way(d: i32) -> i32 {
    if d > HALF_ROUND {
        d - 2 * HALF_ROUND
    } else if d < -HALF_ROUND {
        d + 2 * HALF_ROUND
    } else {
        d
    }
}

fn round_globe(lon: i32) -> i32 {
    short_way(lon)
}

/// The aircraft was not heard between two points further apart than this.
const GAP_S: u32 = (GAP_MS / 1000) as u32;

fn silence(a: &Pt, b: &Pt) -> bool {
    b.t - a.t > GAP_S
}

/// The part of a track between two times. Where the aircraft was heard across an end, the
/// part begins or ends at that very time, so a step can be played with no other beside it.
fn clip(points: &[Pt], from: u32, to: u32) -> Vec<Pt> {
    let first = points.partition_point(|p| p.t < from);
    let past = points.partition_point(|p| p.t <= to);
    let mut out = Vec::with_capacity(past - first + 2);
    if first > 0 && first < points.len() && points[first].t > from && !silence(&points[first - 1], &points[first]) {
        out.push(Pt::between(&points[first - 1], &points[first], from));
    }
    out.extend_from_slice(&points[first..past]);
    if past > 0 && past < points.len() && points[past - 1].t < to && !silence(&points[past - 1], &points[past]) {
        out.push(Pt::between(&points[past - 1], &points[past], to));
    }
    // One moment is no movement: it is the end of the step before or the start of the next.
    if out.len() < 2 { Vec::new() } else { out }
}

/// Which aircraft a thinned view keeps: those whose number divides by `one_in`, a power of
/// two. It depends on the address alone, so the same aircraft stay from step to step.
fn number(icao: u32) -> u32 {
    icao.wrapping_mul(0x9e37_79b1) >> 16
}

/// What a leg's tracks are served under.
#[derive(Clone, PartialEq, Debug)]
struct Name {
    icao: u32,
    /// The leg, by the second half of its id.
    started_ms: i64,
    /// When the oldest row it was made from began: what the feed switches go by. See
    /// `Tracker::withholds`.
    since_ms: i64,
    callsign: Option<Text>,
    /// Kept only for a leg with no callsign: `/v1/flights/{id}` has the rest.
    reg: Option<Text>,
    type_code: Option<Text>,
}

/// One leg in one step.
#[derive(Clone, PartialEq, Debug)]
struct Track {
    name: Name,
    points: Vec<Pt>,
}

fn put_text(out: &mut Vec<u8>, text: Option<&Text>) {
    let text = text.map_or("", |t| t.as_str());
    let len = text.len().min(255);
    out.push(len as u8);
    out.extend_from_slice(&text.as_bytes()[..len]);
}

/// Adds a track to a tile of the step that begins at `from_s`. The points come after their
/// length in bytes, so a reader passes over a track it does not want.
fn put_track(tile: &mut Vec<u8>, track: &Track, from_s: u32) {
    let n = &track.name;
    if tile.is_empty() {
        tile.push(CODEC);
    }
    tile.extend_from_slice(&n.icao.to_le_bytes()[..3]);
    archive::put_signed(tile, n.started_ms - i64::from(from_s) * 1000);
    archive::put_varint(tile, (n.started_ms - n.since_ms).max(0) as u64);
    put_text(tile, n.callsign.as_ref());
    put_text(tile, n.reg.as_ref());
    put_text(tile, n.type_code.as_ref());
    let mut points = Vec::with_capacity(track.points.len() * 10);
    let mut last = Pt { t: from_s, lat: 0, lon: 0, alt: 0, gs: 0, track: 0 };
    for p in &track.points {
        archive::put_varint(&mut points, u64::from(p.t - last.t));
        for (now, was) in [
            (p.lat, last.lat),
            (p.lon, last.lon),
            (p.alt.into(), last.alt.into()),
            (p.gs.into(), last.gs.into()),
            (p.track.into(), last.track.into()),
        ] {
            archive::put_signed(&mut points, i64::from(now - was));
        }
        last = *p;
    }
    archive::put_varint(tile, points.len() as u64);
    tile.extend_from_slice(&points);
}

/// Reads a tile back, the tracks whose aircraft `wanted` takes. `None` for bytes that
/// `put_track` did not write.
fn read_tile(tile: &[u8], from_s: u32, wanted: impl Fn(u32) -> bool, mut each: impl FnMut(Track)) -> Option<()> {
    let text = |at: &mut usize| -> Option<Option<Text>> {
        let len = usize::from(*tile.get(*at)?);
        let bytes = tile.get(*at + 1..*at + 1 + len)?;
        *at += 1 + len;
        Some((len > 0).then(|| std::str::from_utf8(bytes).ok().map(Text::new)).flatten())
    };
    if *tile.first()? != CODEC {
        return None;
    }
    let mut at = 1;
    while at < tile.len() {
        let id = tile.get(at..at + 3)?;
        let icao = u32::from_le_bytes([id[0], id[1], id[2], 0]);
        at += 3;
        let started_ms = i64::from(from_s) * 1000 + archive::get_signed(tile, &mut at)?;
        let since_ms = started_ms - archive::get_varint(tile, &mut at)? as i64;
        let (callsign, reg, type_code) = (text(&mut at)?, text(&mut at)?, text(&mut at)?);
        let len = usize::try_from(archive::get_varint(tile, &mut at)?).ok()?;
        let end = at.checked_add(len).filter(|end| *end <= tile.len())?;
        if !wanted(icao) {
            at = end;
            continue;
        }
        let mut points = Vec::with_capacity(len / 7);
        let mut last = [i64::from(from_s), 0, 0, 0, 0, 0];
        while at < end {
            last[0] += archive::get_varint(tile, &mut at)? as i64;
            for v in &mut last[1..] {
                *v += archive::get_signed(tile, &mut at)?;
            }
            points.push(Pt {
                t: last[0] as u32,
                lat: last[1] as i32,
                lon: last[2] as i32,
                alt: last[3] as i16,
                gs: last[4] as u16,
                track: last[5] as u16,
            });
        }
        each(Track { name: Name { icao, started_ms, since_ms, callsign, reg, type_code }, points });
    }
    Some(())
}

/// A leg to be cut, by its key.
type Key = (i64, i64);

/// A leg being cut into steps: its name and what is left of its track.
struct Active {
    name: Name,
    points: Vec<Pt>,
}

enum Phase {
    /// Looking for the legs of the job, from this key on.
    Scan(Key),
    /// Looking for the legs that ended before one of these began, of the same aircraft.
    Earlier(Vec<Key>),
    /// Reading the tracks of the legs that began before the end of the step.
    Load,
    /// Cutting the step out of the tracks, from this one on.
    Cut(usize),
    /// Writing the step's tiles.
    Write { begun: bool },
}

/// Steps of one source and one UTC day being made, one after the other, so that each leg's
/// track is read once for all the steps it flew through.
struct Job {
    source: Source,
    /// The step being made, and the one after the last.
    step: i64,
    end: i64,
    stamp: i64,
    phase: Phase,
    /// The legs found, the next to begin last.
    keys: Vec<Key>,
    active: Vec<Active>,
    tiles: BTreeMap<i64, Vec<u8>>,
    tracks: i64,
    bytes: i64,
}

/// What a finished step was made from, and how many legs it holds.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Built {
    /// Of the archive, which imports; of the backend's own, `Tracker::withheld_to_ms` then.
    stamp: i64,
    tracks: i64,
}

/// What a request asks for: the tracks flown in `boxes` in the step that begins at `from_ms`, of one
/// aircraft in `one_in`.
#[derive(Clone, Copy)]
pub struct Look<'a> {
    pub from_ms: i64,
    pub boxes: &'a [Bbox],
    pub one_in: u32,
}

/// What a request is answered with.
#[derive(Clone, PartialEq, Debug)]
pub enum Answer {
    /// The reply, whether every source of that time is in it, and whether tracks that this
    /// backend heard may be.
    Tracks { body: Rc<str>, settled: bool, own: bool },
    /// Nothing is held of that time.
    NotHeld,
    /// The reply is not made yet. It is this request's turn in so many milliseconds.
    Wait(i64),
    /// Too many are waiting for their turn.
    Busy,
}

/// What a reply was made for: the step, the boxes, the sample, and up to when the backend's
/// own rows were withheld.
type Asked = (i64, Vec<[i16; 4]>, u32, i64);

/// The tiles: which steps are made, the making of the others, and the replies.
#[derive(Default)]
pub struct Playback {
    /// Read from the database when first asked for.
    built: Option<BTreeMap<(i64, Source), Built>>,
    job: Option<Job>,
    /// True once `work` found nothing left to do, false when it finds something.
    caught_up: bool,
    cache: VecDeque<(Asked, Rc<str>)>,
    cached_bytes: usize,
    /// When the next turn to make a reply is.
    next_turn_ms: i64,
}

/// Every leg heard in a step that ended before `withheld_ms` began before it.
fn may_serve(source: Source, step: i64, withheld_ms: i64) -> bool {
    source == Source::Archive || (step + 1) * STEP_MS > withheld_ms
}

fn step_of(ms: i64) -> i64 {
    ms.div_euclid(STEP_MS)
}

impl Playback {
    fn built(&mut self, db: &impl Sql) -> Result<&mut BTreeMap<(i64, Source), Built>, String> {
        if self.built.is_none() {
            let rows = db.run(store::PLAYBACK_STEPS, Vec::new())?;
            let read = |r: &Vec<Value>| {
                let source = Source::of(r.first()?.int()?)?;
                Some(((r.get(1)?.int()?, source), Built { stamp: r.get(2)?.int()?, tracks: r.get(3)?.int()? }))
            };
            self.built = Some(rows.iter().filter_map(read).collect());
        }
        Ok(self.built.as_mut().expect("read above"))
    }

    /// Does the next small piece of work: a few milliseconds, then the caller lets others run.
    /// `false` when nothing is left to do for now.
    pub fn work(&mut self, db: &impl Sql, t: &Tracker, now_ms: i64) -> Result<bool, String> {
        let Some(mut job) = self.job.take() else {
            let more = self.plan(db, t, now_ms)?;
            self.caught_up = !more;
            return Ok(more);
        };
        // The job is put back only when the piece was done: after an error it begins again.
        if self.go_on(&mut job, db, t)? {
            self.job = Some(job);
        }
        Ok(true)
    }

    /// Finds the newest steps that are missing or out of date, the backend's own first, or a
    /// step that is no longer kept, which it removes.
    fn plan(&mut self, db: &impl Sql, t: &Tracker, now_ms: i64) -> Result<bool, String> {
        let days = db.run(store::ARCHIVE_IMPORTS, Vec::new())?;
        let days: BTreeMap<i64, i64> =
            days.iter().filter_map(|r| Some((r.first()?.int()?, r.get(1)?.int()?))).collect();
        // A leg belongs to the import of the day it ended in, so a day's steps hold legs of
        // the day after as well.
        let archive_stamp =
            |day: i64| days.get(&day).map(|at| at.wrapping_mul(31) + days.get(&(day + 1)).unwrap_or(&0));
        let withheld = t.withheld_to_ms().unwrap_or(0);
        let oldest = step_of((now_ms - store::SEGMENT_RETAIN_MS).max(withheld)) + i64::from(withheld == 0);
        let newest = step_of(now_ms - OWN_DELAY_MS) - 1;
        let built = self.built(db)?;

        let kept = |&(step, source): &(i64, Source)| match source {
            Source::Archive => days.contains_key(&(step.div_euclid(STEPS_A_DAY))),
            Source::Own => (step + 1) * STEP_MS > now_ms - store::SEGMENT_RETAIN_MS,
        };
        if let Some(old) = built.keys().find(|k| !kept(k)).copied() {
            let (step, source) = old;
            db.run(source.tiles().clear, id_range(step))?;
            db.run(store::FORGET_PLAYBACK_STEP, vec![Value::Int(source.code()), Value::Int(step)])?;
            built.remove(&old);
            self.forget_replies(step);
            return Ok(true);
        }

        let own_due = |step: i64| match built.get(&(step, Source::Own)) {
            None => true,
            // Less is withheld now than when it was made: a feed was permitted again.
            Some(b) => b.stamp > withheld && step * STEP_MS < b.stamp + LEG_MAX_MS,
        };
        let own = (oldest..=newest).rev().find(|s| own_due(*s));
        let archive_due = |step: i64| {
            let stamp = archive_stamp(step.div_euclid(STEPS_A_DAY));
            stamp.is_some() && built.get(&(step, Source::Archive)).map(|b| b.stamp) != stamp
        };
        let archived = days
            .keys()
            .rev()
            .find_map(|day| (day * STEPS_A_DAY..(day + 1) * STEPS_A_DAY).rev().find(|s| archive_due(*s)));
        let due: (Source, i64, &dyn Fn(i64) -> bool) = match (own, archived) {
            (Some(step), _) => (Source::Own, step, &own_due),
            (None, Some(step)) => (Source::Archive, step, &archive_due),
            (None, None) => return Ok(false),
        };
        let (source, last, is_due) = due;
        let day = last.div_euclid(STEPS_A_DAY);
        let floor = if source == Source::Own { oldest.max(day * STEPS_A_DAY) } else { day * STEPS_A_DAY };
        let first = (floor..last).rev().take_while(|s| is_due(*s)).last().unwrap_or(last);
        let stamp = match source {
            Source::Own => withheld,
            Source::Archive => archive_stamp(day).unwrap_or(0),
        };
        let (from_ms, to_ms) = (first * STEP_MS, (last + 1) * STEP_MS);
        let mut job = Job {
            source,
            step: first,
            end: last + 1,
            stamp,
            phase: Phase::Scan((-1, 0)),
            keys: Vec::new(),
            active: Vec::new(),
            tiles: BTreeMap::new(),
            tracks: 0,
            bytes: 0,
        };
        // The latest leg of each aircraft heard in the last hours is in memory, so a step that
        // just ended needs no scan: an earlier leg reaches into it only when the latest began
        // after it did.
        if source == Source::Own && from_ms >= now_ms - HELD_MS {
            let key = |f: &Flight| (i64::from(f.icao.0), f.started_ms);
            let latest = || t.flights.latest_legs().filter(|f| !t.withholds(f.started_ms));
            let flown = |f: &&Flight| f.started_ms < to_ms && (f.status == Status::Airborne || f.last_ms > from_ms);
            job.keys.extend(latest().filter(flown).map(key));
            job.phase = Phase::Earlier(latest().filter(|f| f.started_ms > from_ms).map(key).collect());
        }
        self.job = Some(job);
        Ok(true)
    }

    /// Does a piece of the job. `false` when the job is done.
    fn go_on(&mut self, job: &mut Job, db: &impl Sql, t: &Tracker) -> Result<bool, String> {
        match &mut job.phase {
            Phase::Scan(after) => {
                let after = *after;
                job.scan(after, db, t)?;
            }
            Phase::Earlier(of) => {
                let of = std::mem::take(of);
                job.earlier(of, db, t)?;
            }
            Phase::Load => job.load(db, t)?,
            Phase::Cut(from) => {
                let from = *from;
                job.cut(from);
            }
            Phase::Write { begun } => {
                let begun = *begun;
                if job.write(begun, db)? {
                    let made = Built { stamp: job.stamp, tracks: job.tracks };
                    self.built(db)?.insert((job.step, job.source), made);
                    self.forget_replies(job.step);
                    return Ok(job.next_step());
                }
            }
        }
        Ok(true)
    }

    fn forget_replies(&mut self, step: i64) {
        self.cache.retain(|((of, ..), _)| *of != step);
        self.cached_bytes = self.cache.iter().map(|(_, body)| body.len()).sum();
    }

    /// The steps that hold something that may be served, and which source of them. What this
    /// backend heard up to `withheld_ms` may not, though its tiles are there.
    fn held(&mut self, db: &impl Sql, withheld_ms: i64) -> Result<BTreeMap<i64, Vec<Source>>, String> {
        let mut held: BTreeMap<i64, Vec<Source>> = BTreeMap::new();
        for ((step, source), b) in self.built(db)?.iter() {
            if b.tracks > 0 && may_serve(*source, *step, withheld_ms) {
                held.entry(*step).or_default().push(*source);
            }
        }
        Ok(held)
    }

    /// `/v1/playback`: the time that can be played, and the holes in it.
    pub fn period(&mut self, db: &impl Sql, t: &Tracker, now_ms: i64) -> Result<Json, String> {
        let held = self.held(db, t.withheld_to_ms().unwrap_or(0))?;
        let (first, last) = (held.keys().next().copied(), held.keys().next_back().copied());
        let mut holes: Vec<Json> = Vec::new();
        for (a, b) in held.keys().zip(held.keys().skip(1)) {
            if b - a > 1 {
                holes.push(json!({ "from_ms": (a + 1) * STEP_MS, "to_ms": b * STEP_MS }));
            }
        }
        let sources: Vec<Json> = Source::ALL
            .into_iter()
            .filter_map(|source| {
                let mut of = held.iter().filter(|(_, s)| s.contains(&source)).map(|(step, _)| *step);
                let first = of.next()?;
                let last = of.next_back().unwrap_or(first);
                Some(json!({ "source": source.name(), "from_ms": first * STEP_MS, "to_ms": (last + 1) * STEP_MS }))
            })
            .collect();
        let mut body = json!({
            "now_ms": now_ms,
            "step_ms": STEP_MS,
            "from_ms": first.map(|s| s * STEP_MS),
            "to_ms": last.map(|s| (s + 1) * STEP_MS),
            "holes": holes,
            "complete": self.caught_up,
            "sources": sources,
        });
        if held.values().any(|s| s.contains(&Source::Archive)) {
            body["archive"] = Json::Object(crate::api::archive_notice());
        }
        Ok(body)
    }

    /// `/v1/playback/{from_ms}`. `waited` is for a request that was told to wait and did.
    pub fn tracks(
        &mut self,
        db: &impl Sql,
        t: &Tracker,
        Look { from_ms, boxes, one_in }: Look,
        now_ms: i64,
        waited: bool,
    ) -> Result<Answer, String> {
        let step = step_of(from_ms);
        let boxes: Vec<[i16; 4]> = boxes.iter().map(whole_degrees).collect();
        let withheld = t.withheld_to_ms().unwrap_or(0);
        let asked: Asked = (step, boxes, one_in, withheld);
        let settled = self.settled(db, withheld, step)?;
        let sources: Vec<Source> = {
            let built = self.built(db)?;
            let has =
                |s: &Source| built.get(&(step, *s)).is_some_and(|b| b.tracks > 0) && may_serve(*s, step, withheld);
            Source::ALL.into_iter().filter(has).collect()
        };
        if sources.is_empty() {
            return Ok(Answer::NotHeld);
        }
        let own = sources.contains(&Source::Own);
        if let Some(i) = self.cache.iter().position(|(k, _)| *k == asked) {
            let hit = self.cache.remove(i).expect("found above");
            self.cache.push_back(hit.clone());
            return Ok(Answer::Tracks { body: hit.1, settled, own });
        }
        if !waited {
            let wait = (self.next_turn_ms - now_ms).max(0);
            if wait > LONGEST_WAIT_MS {
                return Ok(Answer::Busy);
            }
            self.next_turn_ms = now_ms + wait + TURN_MS;
            if wait > 0 {
                return Ok(Answer::Wait(wait));
            }
        }
        let body: Rc<str> = read_reply(db, t, step, &sources, &asked.1, one_in)?.into();
        self.cached_bytes += body.len();
        self.cache.push_back((asked, body.clone()));
        while self.cached_bytes > CACHE_BYTES {
            let Some((_, old)) = self.cache.pop_front() else { break };
            self.cached_bytes -= old.len();
        }
        Ok(Answer::Tracks { body, settled, own })
    }

    /// True when nothing more is to come for a step: each source that has it made its tiles.
    fn settled(&mut self, db: &impl Sql, withheld: i64, step: i64) -> Result<bool, String> {
        let day = step.div_euclid(STEPS_A_DAY);
        let imported = !db.run(store::ARCHIVE_IMPORTED, vec![Value::Int(day)])?.is_empty();
        let built = self.built(db)?;
        let own = !may_serve(Source::Own, step, withheld) || built.contains_key(&(step, Source::Own));
        Ok(own && (!imported || built.contains_key(&(step, Source::Archive))))
    }
}

impl Job {
    fn begins_ms(&self) -> i64 {
        self.step * STEP_MS
    }

    /// All legs are found: the first to begin goes last, to be taken from the end.
    fn ready(&mut self) {
        self.keys.sort_unstable_by_key(|(icao, started_ms)| std::cmp::Reverse((*started_ms, *icao)));
        self.phase = Phase::Load;
    }

    /// Reads one page of the table of legs, by its key, and keeps those in the job's time.
    fn scan(&mut self, after: Key, db: &impl Sql, t: &Tracker) -> Result<(), String> {
        let (fence, legs) = match self.source {
            Source::Archive => (store::ARCHIVE_LEGS_FENCE, store::ARCHIVE_LEGS_IN_PAGE),
            Source::Own => (store::LEGS_FENCE, store::LEGS_IN_PAGE),
        };
        let key = |r: &Vec<Value>| Some((r.first()?.int()?, r.get(1)?.int()?));
        let from = [Value::Int(after.0), Value::Int(after.1)];
        let fence = db.run(fence, [from.to_vec(), vec![Value::Int(SCAN_ROWS - 1)]].concat())?.first().and_then(key);
        let to = fence.unwrap_or((i64::from(u32::MAX), 0));
        let binds = [
            from.to_vec(),
            vec![Value::Int(to.0), Value::Int(to.1), Value::Int(self.end * STEP_MS), Value::Int(self.begins_ms())],
        ];
        let found = db.run(legs, binds.concat())?;
        let own = self.source == Source::Own;
        self.keys.extend(found.iter().filter_map(key).filter(|(_, started_ms)| !own || !t.withholds(*started_ms)));
        match fence {
            Some(fence) => self.phase = Phase::Scan(fence),
            None => self.ready(),
        }
        Ok(())
    }

    fn earlier(&mut self, mut of: Vec<Key>, db: &impl Sql, t: &Tracker) -> Result<(), String> {
        for (icao, started_ms) in of.split_off(of.len().saturating_sub(LOOK_UP)) {
            let binds = [icao, started_ms, self.end * STEP_MS, self.begins_ms()].map(Value::Int).to_vec();
            let began = db.run(store::LEGS_BEFORE, binds)?;
            let began = began.iter().filter_map(|r| r.first()?.int()).filter(|at| !t.withholds(*at));
            self.keys.extend(began.map(|at| (icao, at)));
        }
        if of.is_empty() {
            self.ready();
        } else {
            self.phase = Phase::Earlier(of);
        }
        Ok(())
    }

    fn load(&mut self, db: &impl Sql, t: &Tracker) -> Result<(), String> {
        let before_ms = self.begins_ms() + STEP_MS;
        let batch = if self.source == Source::Own { LOAD_OWN } else { LOAD_ARCHIVE };
        for _ in 0..batch {
            let Some(key) = self.keys.pop_if(|(_, started_ms)| *started_ms < before_ms) else {
                self.phase = Phase::Cut(0);
                return Ok(());
            };
            let read = match self.source {
                Source::Archive => archive_track(db, key)?,
                Source::Own => own_track(db, t, key, self.begins_ms(), self.end * STEP_MS)?,
            };
            self.active.extend(read);
        }
        Ok(())
    }

    fn cut(&mut self, from: usize) {
        let (from_s, to_s) = ((self.step * STEP_S) as u32, ((self.step + 1) * STEP_S) as u32);
        let to = self.active.len().min(from + CUT_LEGS);
        for leg in &self.active[from..to] {
            let points = clip(&leg.points, from_s, to_s);
            if points.is_empty() {
                continue;
            }
            let cells: BTreeSet<u16> = points.iter().map(Pt::cell).collect();
            let track = Track { name: leg.name.clone(), points };
            let mut packed = vec![CODEC];
            put_track(&mut packed, &track, from_s);
            let rest = i64::from(!number(leg.name.icao).is_multiple_of(SPARSE));
            for cell in cells {
                let id = self.step * IDS_A_STEP + i64::from(cell) * 2 + rest;
                let tile = self.tiles.entry(id).or_insert_with(|| vec![CODEC]);
                tile.extend_from_slice(&packed[1..]);
            }
            self.tracks += 1;
        }
        self.phase = if to == self.active.len() { Phase::Write { begun: false } } else { Phase::Cut(to) };
    }

    /// Writes some of the tiles. `true` once the step is written and marked as made.
    fn write(&mut self, begun: bool, db: &impl Sql) -> Result<bool, String> {
        let tiles = self.source.tiles();
        if !begun {
            // What an older making of the step left.
            db.run(tiles.clear, id_range(self.step))?;
            self.phase = Phase::Write { begun: true };
        }
        let mut written = 0;
        while written < WRITE_BYTES {
            let Some((id, tile)) = self.tiles.pop_first() else {
                let made = [self.source.code(), self.step, self.stamp, self.tracks, self.bytes];
                db.run(store::PLAYBACK_STEP_MADE, made.into_iter().map(Value::Int).collect())?;
                return Ok(true);
            };
            written += tile.len();
            self.bytes += tile.len() as i64;
            db.run(tiles.put, vec![Value::Int(id), Value::Blob(tile)])?;
        }
        Ok(false)
    }

    /// Goes to the next step and lets go of what no later one needs. `false` after the last.
    fn next_step(&mut self) -> bool {
        self.step += 1;
        self.phase = Phase::Load;
        (self.tracks, self.bytes) = (0, 0);
        let from_s = (self.step * STEP_S) as u32;
        self.active.retain_mut(|leg| {
            // The last point before the step is kept: the aircraft flew from it into the step.
            let before = leg.points.partition_point(|p| p.t <= from_s);
            leg.points.drain(..before.saturating_sub(1));
            leg.points.last().is_some_and(|p| p.t > from_s)
        });
        self.step < self.end
    }
}

fn id_range(step: i64) -> Vec<Value> {
    vec![Value::Int(step * IDS_A_STEP), Value::Int((step + 1) * IDS_A_STEP - 1)]
}

fn named(key: Key, since_ms: i64, texts: [Option<String>; 3]) -> Name {
    let [callsign, reg, type_code] = texts.map(|t| t.filter(|t| !t.is_empty()).map(Text::from));
    let reg = reg.filter(|_| callsign.is_none());
    Name { icao: key.0 as u32, started_ms: key.1, since_ms, callsign, reg, type_code }
}

/// The points of a track, each second once, in order.
fn points_of(track: impl IntoIterator<Item = Point>) -> Vec<Pt> {
    let mut out: Vec<Pt> = Vec::new();
    for p in track {
        let p = Pt::of(&p);
        if out.last().is_none_or(|last| p.t > last.t) {
            out.push(p);
        }
    }
    out
}

fn archive_track(db: &impl Sql, key: Key) -> Result<Option<Active>, String> {
    let row = db.run(store::ARCHIVE_LEG_TRACK, vec![Value::Int(key.0), Value::Int(key.1)])?.pop();
    let Some(Ok([callsign, reg, type_code, points])) = row.map(<[Value; 4]>::try_from) else { return Ok(None) };
    let points = points.blob().and_then(|b| archive::decode(&b)).unwrap_or_default();
    let name = named(key, key.1, [callsign.text(), reg.text(), type_code.text()]);
    Ok((points.len() > 1).then(|| Active { name, points: points_of(points) }))
}

/// The track of a leg this backend heard between two times: from its stored segments, and
/// from the open one in memory for what was flown in the last half hour.
fn own_track(db: &impl Sql, t: &Tracker, key: Key, from_ms: i64, to_ms: i64) -> Result<Option<Active>, String> {
    let row = db.run(store::LEG_NAMES, vec![Value::Int(key.0), Value::Int(key.1)])?.pop();
    let Some(Ok([callsign, reg, type_code, status, last_ms])) = row.map(<[Value; 5]>::try_from) else {
        return Ok(None);
    };
    let icao = Icao(key.0 as u32);
    let held = t.leg(icao).filter(|f| f.started_ms == key.1);
    // The row of a leg in the air is as old as its take-off.
    let ended_ms = match held {
        Some(f) if f.status == Status::Airborne => i64::MAX,
        Some(f) => f.last_ms,
        None if status.int() == Some(0) => key.1 + LEG_MAX_MS,
        None => last_ms.int().unwrap_or(i64::MAX),
    };
    let binds = [key.0, from_ms.max(key.1) - SEGMENT_REACH_MS, to_ms.min(ended_ms), from_ms.max(key.1)];
    let rows = db.run(store::SEGMENTS_FROM, binds.into_iter().map(Value::Int).collect())?;
    let mut since_ms = key.1;
    let mut points: Vec<Point> = Vec::new();
    for row in rows {
        let Ok([started_ms, stored, simplifier]) = <[Value; 3]>::try_from(row) else { continue };
        let Some(started_ms) = started_ms.int().filter(|at| !t.withholds(*at)) else { continue };
        since_ms = since_ms.min(started_ms);
        points.extend(stored_points(&stored.text().unwrap_or_default(), simplifier.int().unwrap_or(0)));
    }
    if let Some(seg) = t.craft(icao).and_then(|c| c.segment.as_ref()).filter(|seg| !t.withholds(seg.started_ms)) {
        since_ms = since_ms.min(seg.started_ms);
        points.extend(track::simplify(&seg.points()));
    }
    points.retain(|p| (key.1..=ended_ms).contains(&p.t_ms));
    points.sort_by_key(|p| p.t_ms);
    let points = points_of(points);
    let name = named(key, since_ms, [callsign.text(), reg.text(), type_code.text()]);
    Ok((points.len() > 1).then_some(Active { name, points }))
}

/// The points of a stored segment. A step that the first simplifier left long though the
/// aircraft was heard is filled in, so that in a tile a long step is always a silence.
fn stored_points(json: &str, simplifier: i64) -> Vec<Point> {
    let stored: Vec<(i64, f64, f64, f64, f64, f64)> = serde_json::from_str(json).unwrap_or_default();
    let points: Vec<Point> = stored
        .into_iter()
        .map(|(t_ms, lat, lon, alt, gs, track)| Point {
            t_ms,
            lat,
            lon,
            alt_ft: alt as i32,
            gs_kt: gs as f32,
            track: track as f32,
        })
        .collect();
    let bridged = track::bridged(&points, simplifier);
    if bridged.is_empty() {
        return points;
    }
    let mut out = Vec::with_capacity(points.len() + 8);
    for (i, p) in points.iter().enumerate() {
        out.push(*p);
        let Some(next) = points.get(i + 1).filter(|_| bridged.contains(&p.t_ms)) else { continue };
        let (a, b) = (Pt::of(p), Pt::of(next));
        let parts = (b.t - a.t).div_ceil(GAP_S / 2);
        for k in 1..parts {
            let m = Pt::between(&a, &b, a.t + (b.t - a.t) * k / parts);
            out.push(Point {
                t_ms: i64::from(m.t) * 1000,
                lat: f64::from(m.lat) / E4,
                lon: f64::from(m.lon) / E4,
                alt_ft: i32::from(m.alt) * 25,
                gs_kt: m.gs.into(),
                track: m.track.into(),
            });
        }
    }
    out
}

/// A box grown to whole degrees, so that views a little apart ask for the same reply.
fn whole_degrees(b: &Bbox) -> [i16; 4] {
    [b[0].floor() as i16, b[1].floor() as i16, b[2].ceil() as i16, b[3].ceil() as i16]
}

fn inside(boxes: &[[i16; 4]], points: &[Pt]) -> bool {
    let e4 = |deg: i16| i32::from(deg) * 10_000;
    let meets =
        |b: &[i16; 4], w: i32, s: i32, e: i32, n: i32| w <= e4(b[2]) && e >= e4(b[0]) && s <= e4(b[3]) && n >= e4(b[1]);
    boxes.iter().any(|b| {
        points.windows(2).any(|w| {
            let (p, q) = (&w[0], &w[1]);
            // Over the antimeridian the line between them is on neither side: the ends decide.
            if (q.lon - p.lon).abs() > HALF_ROUND {
                return meets(b, p.lon, p.lat, p.lon, p.lat) || meets(b, q.lon, q.lat, q.lon, q.lat);
            }
            !silence(p, q) && meets(b, p.lon.min(q.lon), p.lat.min(q.lat), p.lon.max(q.lon), p.lat.max(q.lat))
        })
    })
}

/// The cells of the boxes, as runs of neighbours in one row.
fn cell_runs(boxes: &[[i16; 4]]) -> Vec<(i64, i64)> {
    let mut runs = Vec::new();
    for b in boxes {
        let low = |deg: i16, half: i64, cells: i64| ((i64::from(deg) + half) / CELL_DEG).clamp(0, cells - 1);
        // A box that ends on a cell's edge does not reach into the next one.
        let high =
            |deg: i16, half: i64, cells: i64| ((i64::from(deg) + half - 1).max(0) / CELL_DEG).clamp(0, cells - 1);
        let (west, east) = (low(b[0], 180, CELLS_ROUND), high(b[2], 180, CELLS_ROUND));
        let (south, north) = (low(b[1], 90, CELLS_UP), high(b[3], 90, CELLS_UP));
        if (west, east) == (0, CELLS_ROUND - 1) {
            runs.push((south * CELLS_ROUND, north * CELLS_ROUND + east));
            continue;
        }
        runs.extend((south..=north.max(south)).map(|up| (up * CELLS_ROUND + west, up * CELLS_ROUND + east.max(west))));
    }
    runs
}

/// The tracks of a reply as they are read: each leg once, whatever cells it was in.
#[derive(Default)]
struct Gathered {
    tracks: Vec<(Source, Track)>,
    seen: HashSet<(Source, u32, i64)>,
}

fn read_reply(
    db: &impl Sql,
    t: &Tracker,
    step: i64,
    sources: &[Source],
    boxes: &[[i16; 4]],
    one_in: u32,
) -> Result<String, String> {
    let from_s = (step * STEP_S) as u32;
    let runs = cell_runs(boxes);
    let mut got = Gathered::default();
    let gather = |got: &mut Gathered, rest: bool, one_in: u32| -> Result<(), String> {
        for &source in sources {
            for (a, b) in &runs {
                let at = |cell: i64| Value::Int(step * IDS_A_STEP + cell * 2 + i64::from(rest));
                let rows = db.run(source.tiles().read, vec![at(*a), at(*b), Value::Int(i64::from(rest))])?;
                for tile in rows.into_iter().filter_map(|mut r| r.pop()?.blob()) {
                    let wanted = |icao: u32| number(icao).is_multiple_of(one_in);
                    let read = read_tile(&tile, from_s, wanted, |track| {
                        let n = &track.name;
                        let shown = source == Source::Archive || !t.withholds(n.since_ms);
                        if shown && inside(boxes, &track.points) && got.seen.insert((source, n.icao, n.started_ms)) {
                            got.tracks.push((source, track));
                        }
                    });
                    read.ok_or("a playback tile does not unpack")?;
                }
            }
        }
        Ok(())
    };
    gather(&mut got, false, one_in)?;
    one_source_each(&mut got.tracks);
    // One aircraft in 8 says how many there are, near enough to choose how many to show.
    let there = got.tracks.len() * SPARSE.max(one_in) as usize;
    let mut one_in = one_in;
    while one_in < MAX_ONE_IN && there / one_in as usize > MAX_TRACKS {
        one_in *= 2;
    }
    got.tracks.retain(|(_, track)| number(track.name.icao).is_multiple_of(one_in));
    if one_in < SPARSE {
        gather(&mut got, true, one_in)?;
        one_source_each(&mut got.tracks);
    }
    Ok(write_reply(step, boxes, one_in, &got.tracks))
}

/// An aircraft that both sources heard is shown from the one that heard it longer in the
/// step, the backend's own when neither did: it is one aircraft.
fn one_source_each(tracks: &mut Vec<(Source, Track)>) {
    let mut heard: HashMap<u32, [u32; 2]> = HashMap::new();
    for (source, track) in tracks.iter() {
        let s: u32 = track.points.windows(2).filter(|w| !silence(&w[0], &w[1])).map(|w| w[1].t - w[0].t).sum();
        heard.entry(track.name.icao).or_default()[source.code() as usize] += s;
    }
    tracks.retain(|(source, track)| {
        let [archive, own] = heard[&track.name.icao];
        (*source == Source::Archive) == (archive > own)
    });
}

fn write_reply(step: i64, boxes: &[[i16; 4]], one_in: u32, tracks: &[(Source, Track)]) -> String {
    let from_s = (step * STEP_S) as u32;
    let points: usize = tracks.iter().map(|(_, track)| track.points.len()).sum();
    let mut out = String::with_capacity(600 + tracks.len() * 130 + points * 36);
    // Two boxes are one that crosses the antimeridian: west of it first, then east.
    let bbox = match boxes {
        [a, b] => [a[0], a[1], b[2], b[3]],
        [a, ..] => *a,
        [] => [0; 4],
    };
    let _ = write!(
        out,
        "{{\"from_ms\":{},\"to_ms\":{},\"bbox\":[{},{},{},{}],\"one_in\":{one_in},\"count\":{},\"tracks\":[",
        step * STEP_MS,
        (step + 1) * STEP_MS,
        bbox[0],
        bbox[1],
        bbox[2],
        bbox[3],
        tracks.len(),
    );
    for (i, (source, track)) in tracks.iter().enumerate() {
        let n = &track.name;
        if i > 0 {
            out.push(',');
        }
        let icao = Icao(n.icao);
        let _ = write!(out, "{{\"icao\":\"{icao}\",\"flight\":\"{icao}-{}\"", n.started_ms);
        for (key, text) in [("callsign", &n.callsign), ("reg", &n.reg), ("type", &n.type_code)] {
            if let Some(text) = text {
                // A name can hold anything a transponder sent.
                let _ = write!(out, ",\"{key}\":{}", Json::from(text.as_str()));
            }
        }
        let _ = write!(out, ",\"source\":\"{}\",\"points\":[", source.name());
        for (i, p) in track.points.iter().enumerate() {
            out.push_str(if i > 0 { ",[" } else { "[" });
            put_int(&mut out, i64::from(p.t - from_s));
            out.push(',');
            put_e4(&mut out, p.lat);
            out.push(',');
            put_e4(&mut out, p.lon);
            for v in [i64::from(p.alt) * 25, p.gs.into(), p.track.into()] {
                out.push(',');
                put_int(&mut out, v);
            }
            out.push(']');
        }
        out.push_str("]}");
    }
    out.push(']');
    if tracks.iter().any(|(source, _)| *source == Source::Archive) {
        let _ = write!(out, ",\"archive\":{}", Json::Object(crate::api::archive_notice()));
    }
    out.push('}');
    out
}

/// Writes a whole number. A reply has tens of thousands, and `write!` takes several times as
/// long for each.
fn put_int(out: &mut String, v: i64) {
    if v < 0 {
        out.push('-');
    }
    let mut digits = [0u8; 20];
    let mut at = digits.len();
    let mut left = v.unsigned_abs();
    loop {
        at -= 1;
        digits[at] = b'0' + (left % 10) as u8;
        left /= 10;
        if left == 0 {
            break;
        }
    }
    out.push_str(std::str::from_utf8(&digits[at..]).unwrap_or_default());
}

/// Writes 1e-4 degrees as degrees, with no zeros at the end: `51.47`.
fn put_e4(out: &mut String, v: i32) {
    if v < 0 {
        out.push('-');
    }
    let v = v.unsigned_abs();
    put_int(out, i64::from(v / 10_000));
    let mut rest = v % 10_000;
    if rest == 0 {
        return;
    }
    out.push('.');
    let mut unit = 1_000;
    while rest > 0 {
        out.push((b'0' + (rest / unit) as u8) as char);
        rest %= unit;
        unit /= 10;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use rusqlite::types::{Value as Stored, ValueRef};
    use rusqlite::{Connection, params, params_from_iter};

    use super::*;
    use crate::archive::tests::{DAY_25, DAY_26};
    use crate::flight::FlightRow;
    use crate::flight::tests::{Sim, fix};
    use crate::model::SourceId;
    use crate::store::testing;
    use crate::tracker::{FeedLastRow, FeedMark};

    impl Sql for Connection {
        fn run(&self, query: &str, binds: Vec<Value>) -> Result<Vec<Vec<Value>>, String> {
            let mut statement = self.prepare_cached(query).map_err(|e| e.to_string())?;
            let columns = statement.column_count();
            let binds = binds.into_iter().map(|v| match v {
                Value::Null => Stored::Null,
                Value::Int(v) => Stored::Integer(v),
                Value::Real(v) => Stored::Real(v),
                Value::Text(v) => Stored::Text(v),
                Value::Blob(v) => Stored::Blob(v),
            });
            let mut rows = statement.query(params_from_iter(binds)).map_err(|e| e.to_string())?;
            let mut out = Vec::new();
            while let Some(row) = rows.next().map_err(|e| e.to_string())? {
                let value = |i| match row.get_ref_unwrap(i) {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(v) => Value::Int(v),
                    ValueRef::Real(v) => Value::Real(v),
                    ValueRef::Text(v) => Value::Text(String::from_utf8(v.to_vec()).unwrap()),
                    ValueRef::Blob(v) => Value::Blob(v.to_vec()),
                };
                out.push((0..columns).map(value).collect());
            }
            Ok(out)
        }
    }

    /// Does all the work there is.
    pub fn make_all(p: &mut Playback, db: &Connection, t: &Tracker, now_ms: i64) -> usize {
        (0..1_000_000).find(|_| !p.work(db, t, now_ms).unwrap()).expect("the work ends")
    }

    fn pt(t: u32, lat: f64, lon: f64) -> Pt {
        Pt { t, lat: (lat * E4) as i32, lon: (lon * E4) as i32, alt: 1_400, gs: 450, track: 90 }
    }

    fn point(t_ms: i64, lat: f64, lon: f64) -> Point {
        Point { t_ms, lat, lon, alt_ft: 35_000, gs_kt: 450.0, track: 90.0 }
    }

    fn leg(icao: i64, started_ms: i64, last_ms: i64, callsign: Option<&str>) -> FlightRow {
        FlightRow {
            icao,
            started_ms,
            callsign: callsign.map(str::to_string),
            reg: Some(format!("G-{icao:04}")),
            type_code: Some("A320".into()),
            takeoff_ms: None,
            landed_ms: None,
            status: 2,
            origin: None,
            dest: None,
            max_alt_ft: Some(35_000),
            dist_km: 500.0,
            last_ms,
            last_lat: 50.0,
            last_lon: 5.0,
            last_alt_ft: Some(35_000),
            touch_and_goes: 0,
        }
    }

    /// A flight eastwards along a parallel, a degree every 5 minutes, heard every minute.
    fn eastwards(from_ms: i64, minutes: i64, lat: f64, lon: f64) -> Vec<Point> {
        (0..=minutes).map(|m| point(from_ms + m * 60_000, lat, lon + m as f64 / 5.0)).collect()
    }

    /// Stores a leg this backend heard, its track cut every 30 minutes as the tracker does.
    fn store_own(db: &Connection, row: &FlightRow, points: &[Point]) {
        db.execute(
            &store::upsert_flight(true),
            params![
                row.icao,
                row.started_ms,
                row.callsign,
                row.reg,
                row.type_code,
                row.takeoff_ms,
                row.landed_ms,
                row.status,
                row.origin,
                row.dest,
                row.max_alt_ft,
                row.dist_km,
                row.last_ms,
                row.last_lat,
                row.last_lon,
                row.last_alt_ft,
                row.touch_and_goes
            ],
        )
        .unwrap();
        for part in points.windows(31).step_by(30) {
            let json = serde_json::to_string(part).unwrap();
            db.execute(store::UPSERT_SEGMENT, params![row.icao, part[0].t_ms, part[30].t_ms, json]).unwrap();
        }
    }

    fn store_archive(db: &Connection, day_ms: i64, legs: &[(FlightRow, Vec<Point>)]) {
        let stored: Vec<archive::Stored> = legs
            .iter()
            .map(|(row, points)| archive::Stored { row: row.clone(), track: archive::encode(points) })
            .collect();
        testing::archive_store(db, &stored, day_ms / DAY_MS, Some((day_ms / DAY_MS, "v", [1, 1, 1, 1])));
    }

    /// A tracker that withholds what a feed, now switched off, could have given up to `to_ms`.
    fn withholding(to_ms: i64, now_ms: i64) -> Tracker {
        let mut t = Tracker::new();
        let mark = FeedMark { last_ms: to_ms - crate::fuse::MAX_AGE_MS, hour_ms: 0, fixes: 0 };
        t.restore_feed_last(
            &[FeedLastRow { source: SourceId::OpenSky, hour: None, stored: Some(mark), told_ms: None }],
            now_ms,
        );
        let mut barred = [false; SourceId::COUNT];
        barred[SourceId::OpenSky.index()] = true;
        t.bar(barred);
        assert_eq!(t.withheld_to_ms(), Some(to_ms));
        t
    }

    /// The replies of the contract: the leg of `tests/fixtures/archive` that crosses midnight,
    /// and one that this backend heard over the Pacific, with a silence of 11 minutes.
    pub fn beside_the_archive() -> (Json, Json) {
        let db = testing::open();
        let (_, legs) = archive::tests::two_days();
        let crossing = legs.iter().find(|l| l.row.started_ms == archive::tests::CROSSING_MS).expect("the leg");
        store_archive(&db, DAY_26, &[(crossing.row.clone(), crossing.points.clone())]);
        let own = DAY_26 + 10 * 60_000;
        let mut heard = eastwards(own, 30, 35.0, -120.0);
        for p in &mut heard {
            p.t_ms += if p.t_ms > own + 10 * 60_000 { 10 * 60_000 } else { 0 };
        }
        store_own(&db, &leg(0x4c_a7b5, own, own + 40 * 60_000, None), &heard);
        let now = DAY_26 + 20 * 3_600_000;
        let t = Tracker::new();
        let mut p = Playback::default();
        make_all(&mut p, &db, &t, now);
        (p.period(&db, &t, now).unwrap(), ask(&mut p, &db, &t, DAY_26 + STEP_MS, &[[-130.0, 25.0, -110.0, 45.0]], now))
    }

    const EVERYWHERE: [Bbox; 1] = [[-180.0, -90.0, 180.0, 90.0]];

    fn look(from_ms: i64, boxes: &[Bbox], one_in: u32) -> Look<'_> {
        Look { from_ms, boxes, one_in }
    }

    fn ask(p: &mut Playback, db: &Connection, t: &Tracker, from_ms: i64, boxes: &[Bbox], now_ms: i64) -> Json {
        match p.tracks(db, t, look(from_ms, boxes, 1), now_ms, true).unwrap() {
            Answer::Tracks { body, .. } => serde_json::from_str(&body).unwrap(),
            other => panic!("{other:?}"),
        }
    }

    fn flights(reply: &Json) -> Vec<(String, String)> {
        let text = |v: &Json| v.as_str().unwrap().to_string();
        let mut all: Vec<_> =
            reply["tracks"].as_array().unwrap().iter().map(|t| (text(&t["flight"]), text(&t["source"]))).collect();
        all.sort();
        all
    }

    #[test]
    fn a_step_holds_the_part_flown_in_it_to_its_very_ends() {
        let flown = [pt(1_700, 50.0, 0.0), pt(1_900, 50.0, 2.0), pt(2_500, 50.0, 8.0), pt(2_900, 50.0, 12.0)];
        let part = clip(&flown, 1_800, 2_700);
        assert_eq!(
            part.iter().map(|p| (p.t, p.lon)).collect::<Vec<_>>(),
            [(1_800, 10_000), (1_900, 20_000), (2_500, 80_000), (2_700, 100_000)]
        );
        // All of it, and none of it.
        assert_eq!(clip(&flown, 0, 9_000), flown);
        assert!(clip(&flown, 0, 1_000).is_empty());
        assert!(clip(&flown, 3_000, 4_000).is_empty());
        // Between two points, neither of them in the step.
        assert_eq!(clip(&flown, 2_000, 2_100).iter().map(|p| p.lon).collect::<Vec<_>>(), [30_000, 40_000]);
    }

    #[test]
    fn a_silence_is_not_drawn_across_the_end_of_a_step() {
        // Heard until 2,000 and again from 2,601: one second more than 10 minutes.
        let flown = [pt(1_900, 50.0, 0.0), pt(2_000, 50.0, 1.0), pt(2_601, 50.0, 7.0), pt(2_800, 50.0, 9.0)];
        assert_eq!(clip(&flown, 1_800, 2_700).iter().map(|p| p.t).collect::<Vec<_>>(), [1_900, 2_000, 2_601, 2_700]);
        assert_eq!(clip(&flown, 900, 2_300).iter().map(|p| p.t).collect::<Vec<_>>(), [1_900, 2_000]);
        // Nothing was heard in the step, and one fix is no movement.
        assert!(clip(&flown, 2_100, 2_500).is_empty());
        assert!(clip(&flown, 2_100, 2_601).is_empty());
    }

    #[test]
    fn a_place_between_two_points_goes_the_short_way_round() {
        let (mut a, mut b) = (pt(100, 0.0, 179.0), pt(200, 10.0, -179.0));
        (a.track, b.track) = (350, 20);
        let m = Pt::between(&a, &b, 150);
        assert_eq!((m.lat, m.lon, m.track), (50_000, 1_800_000, 5));
        assert_eq!(Pt::between(&a, &b, 175).lon, -1_795_000);
        assert_eq!(Pt::between(&b, &Pt { t: 300, ..a }, 225).lon, -1_795_000);
    }

    #[test]
    fn a_tile_reads_back_as_it_was_written() {
        let from_s = 1_798_000_200;
        let tracks = [
            Track {
                name: Name {
                    icao: 0x4c_a7b5,
                    started_ms: 1_797_990_000_123,
                    since_ms: 1_797_989_000_000,
                    callsign: Some("RYR9AB".into()),
                    reg: None,
                    type_code: Some("B738".into()),
                },
                points: vec![
                    pt(from_s, 51.47, -0.45),
                    pt(from_s + 300, -51.4701, 179.9999),
                    pt(from_s + 900, 0.0, 0.0),
                ],
            },
            Track {
                name: Name {
                    icao: 0xff_ffff,
                    started_ms: 1_798_000_300_000,
                    since_ms: 1_798_000_300_000,
                    callsign: None,
                    reg: Some("N\"1\"".into()),
                    type_code: None,
                },
                points: vec![pt(from_s + 100, -90.0, -180.0), pt(from_s + 101, 90.0, 180.0)],
            },
        ];
        let mut tile = Vec::new();
        for t in &tracks {
            put_track(&mut tile, t, from_s);
        }
        let read = |wanted: &dyn Fn(u32) -> bool, bytes: &[u8]| {
            let mut out = Vec::new();
            read_tile(bytes, from_s, wanted, |t| out.push(t)).map(|()| out)
        };
        assert_eq!(read(&|_| true, &tile).unwrap(), tracks);
        assert_eq!(read(&|icao| icao == 0xff_ffff, &tile).unwrap(), tracks[1..]);
        assert!(read(&|_| true, &tile[..tile.len() - 1]).is_none(), "cut short");
        assert!(read(&|_| true, &[9]).is_none(), "another format");
    }

    #[test]
    fn a_box_reads_the_cells_it_touches_and_no_others() {
        let cell = |lat: f64, lon: f64| i64::from(pt(0, lat, lon).cell());
        // One row of cells is one run.
        assert_eq!(cell_runs(&[[0, 50, 10, 60]]), [(cell(55.0, 5.0), cell(55.0, 5.0))]);
        assert_eq!(
            cell_runs(&[[-3, 49, 11, 51]]),
            [(cell(45.0, -5.0), cell(45.0, 15.0)), (cell(55.0, -5.0), cell(55.0, 15.0))]
        );
        // All the way round, the rows follow one another.
        assert_eq!(cell_runs(&[[-180, -90, 180, 90]]), [(0, CELLS_ROUND * CELLS_UP - 1)]);
        assert_eq!(cell(90.0, 180.0), CELLS_ROUND * CELLS_UP - 1);
        // A box with no width still has a place.
        assert_eq!(cell_runs(&[[20, 30, 20, 30]]), [(cell(30.0, 20.0), cell(30.0, 20.0))]);
    }

    #[test]
    fn a_track_is_in_a_box_it_crosses_with_no_point_inside() {
        let boxes = [[4i16, 49, 6, 51]];
        assert!(inside(&boxes, &[pt(0, 50.0, 0.0), pt(600, 50.0, 10.0)]));
        assert!(!inside(&boxes, &[pt(0, 50.0, 0.0), pt(601, 50.0, 10.0)]), "nobody heard it there");
        assert!(!inside(&boxes, &[pt(0, 52.0, 0.0), pt(600, 52.0, 10.0)]));
        // Over the antimeridian the line does not go round the globe.
        assert!(!inside(&boxes, &[pt(0, 50.0, 179.0), pt(600, 50.0, -179.0)]));
        assert!(inside(&[[170, 40, 180, 60]], &[pt(0, 50.0, 179.0), pt(600, 50.0, -179.0)]));
    }

    #[test]
    fn numbers_are_written_as_json_writes_them() {
        for v in [0, 5, -7, 10_000, 514_700, -4_500, 1_800_000, -1_799_999, 1] {
            let mut out = String::new();
            put_e4(&mut out, v);
            assert_eq!(out.parse::<f64>().unwrap(), f64::from(v) / E4, "{out}");
            assert!(!out.ends_with('0') || v % 10_000 == 0, "{out}");
        }
        for v in [0, -1, i64::MAX, i64::MIN, 35_000] {
            let mut out = String::new();
            put_int(&mut out, v);
            assert_eq!(out, v.to_string());
        }
    }

    /// A tenth of a sky: 1,000 aircraft with addresses that follow one another, as an
    /// airline's do.
    #[test]
    fn a_thinner_sample_is_part_of_the_thicker() {
        let count = |one_in: u32| (0x4c_a000..0x4c_a000 + 1_600).filter(|i| number(*i).is_multiple_of(one_in)).count();
        assert_eq!(count(1), 1_600);
        for one_in in [2, 4, 8, 16] {
            let expected = 1_600 / one_in as usize;
            assert!(count(one_in).abs_diff(expected) <= expected / 4, "1 in {one_in}: {}", count(one_in));
        }
    }

    #[test]
    fn a_past_moment_is_answered_from_the_archive() {
        let db = testing::open();
        let t = Tracker::new();
        let noon = DAY_25 + 12 * 3_600_000;
        store_archive(
            &db,
            DAY_25,
            &[
                (leg(1, noon, noon + 90 * 60_000, Some("BAW1")), eastwards(noon, 90, 50.0, 0.0)),
                (leg(2, noon, noon + 90 * 60_000, None), eastwards(noon, 90, 20.0, 100.0)),
            ],
        );
        let now = DAY_26 + 9 * 3_600_000;
        let mut p = Playback::default();
        assert_eq!(p.period(&db, &t, now).unwrap()["from_ms"], Json::Null);
        assert_eq!(p.tracks(&db, &t, look(noon, &EVERYWHERE, 1), now, true).unwrap(), Answer::NotHeld);
        make_all(&mut p, &db, &t, now);

        let period = p.period(&db, &t, now).unwrap();
        assert_eq!((period["from_ms"].as_i64(), period["to_ms"].as_i64()), (Some(noon), Some(noon + 6 * STEP_MS)));
        assert_eq!((&period["holes"], &period["complete"]), (&json!([]), &json!(true)));
        assert_eq!(period["sources"][0]["source"], archive::SOURCE);
        assert_eq!(period["archive"]["licence"], archive::LICENCE);

        // The second step: from the 15th minute to the 30th, 3 degrees to 6.
        let reply = ask(&mut p, &db, &t, noon + STEP_MS, &EVERYWHERE, now);
        assert_eq!(
            flights(&reply),
            [
                (format!("000001-{noon}"), archive::SOURCE.to_string()),
                (format!("000002-{noon}"), archive::SOURCE.to_string())
            ]
        );
        assert_eq!((&reply["one_in"], &reply["count"]), (&json!(1), &json!(2)));
        assert_eq!(reply["archive"]["notice"], archive::NOTICE);
        let of = |icao: &str| reply["tracks"].as_array().unwrap().iter().find(|t| t["icao"] == icao).unwrap().clone();
        assert_eq!((&of("000001")["callsign"], of("000001").get("reg")), (&json!("BAW1"), None));
        // A leg with no callsign has its registration instead.
        assert_eq!((of("000002").get("callsign"), &of("000002")["reg"]), (None, &json!("G-0002")));
        let points = of("000001")["points"].as_array().unwrap().clone();
        assert_eq!(
            (&points[0], points.last().unwrap()),
            (&json!([0, 50, 3, 35_000, 450, 90]), &json!([900, 50, 6, 35_000, 450, 90]))
        );

        // A box over the second only, as asked for and grown to whole degrees.
        let reply = ask(&mut p, &db, &t, noon + STEP_MS, &[[102.4, 19.5, 104.5, 20.5]], now);
        assert_eq!(flights(&reply).len(), 1);
        assert_eq!(reply["bbox"], json!([102, 19, 105, 21]));
        assert_eq!(p.tracks(&db, &t, look(noon - STEP_MS, &EVERYWHERE, 1), now, true).unwrap(), Answer::NotHeld);
    }

    #[test]
    fn what_this_backend_heard_is_answered_and_what_is_withheld_is_not() {
        let db = testing::open();
        let withheld = DAY_26 + 61 * 60_000;
        let now = DAY_26 + 20 * 3_600_000;
        // One leg began before a feed was switched off, and one after.
        for (icao, from) in [(1, DAY_26 + 3_600_000), (2, DAY_26 + 2 * 3_600_000)] {
            store_own(&db, &leg(icao, from, from + 120 * 60_000, Some("OWN")), &eastwards(from, 120, 50.0, 0.0));
        }
        let own = |icao: i64, hour: i64| (format!("{icao:06x}-{}", DAY_26 + hour * 3_600_000), OWN.to_string());
        let at = DAY_26 + 2 * 3_600_000 + STEP_MS;
        let mut p = Playback::default();
        let t = withholding(withheld, now);
        make_all(&mut p, &db, &t, now);
        assert_eq!(flights(&ask(&mut p, &db, &t, at, &EVERYWHERE, now)), [own(2, 2)]);
        let period = p.period(&db, &t, now).unwrap();
        assert_eq!(period["from_ms"], DAY_26 + 2 * 3_600_000);
        assert!(period.get("archive").is_none());

        // The feed is permitted again after a restart: the steps that lacked its legs are made again.
        let mut p = Playback::default();
        let t = Tracker::new();
        make_all(&mut p, &db, &t, now);
        assert_eq!(flights(&ask(&mut p, &db, &t, at, &EVERYWHERE, now)), [own(1, 1), own(2, 2)]);
        assert_eq!(p.period(&db, &t, now).unwrap()["from_ms"], DAY_26 + 3_600_000);

        // And switched off again: at once, from the tiles that are there.
        let mut p = Playback::default();
        let t = withholding(withheld, now);
        assert_eq!(flights(&ask(&mut p, &db, &t, at, &EVERYWHERE, now)), [own(2, 2)]);
        let first = DAY_26 + 3_600_000;
        assert_eq!(p.tracks(&db, &t, look(first - STEP_MS, &EVERYWHERE, 1), now, true).unwrap(), Answer::NotHeld);
    }

    /// The archive has no leg that was still in the air when its last day ended, and the
    /// backend's own begin where the archive's days do not end.
    #[test]
    fn an_aircraft_both_sources_heard_is_shown_once() {
        let db = testing::open();
        let t = Tracker::new();
        let noon = DAY_26 + 12 * 3_600_000;
        let now = noon + 20 * 3_600_000;
        let long = eastwards(noon, 60, 50.0, 0.0);
        // Aircraft 1 is heard by both alike, 2 longer by the archive, 3 by the backend alone.
        store_archive(
            &db,
            DAY_26,
            &[
                (leg(1, noon, noon + 3_600_000, Some("A")), long.clone()),
                (leg(2, noon, noon + 3_600_000, Some("A")), long.clone()),
            ],
        );
        store_own(&db, &leg(1, noon, noon + 3_600_000, Some("A")), &long);
        store_own(&db, &leg(2, noon + 600_000, noon + 40 * 60_000, Some("A")), &long[10..41]);
        store_own(&db, &leg(3, noon, noon + 3_600_000, Some("A")), &long);
        let mut p = Playback::default();
        make_all(&mut p, &db, &t, now);
        assert_eq!(
            flights(&ask(&mut p, &db, &t, noon, &EVERYWHERE, now)),
            [
                (format!("000001-{noon}"), OWN.to_string()),
                (format!("000002-{noon}"), archive::SOURCE.to_string()),
                (format!("000003-{noon}"), OWN.to_string()),
            ]
        );
    }

    /// The tracker's own writes: the leg's row is as old as its start, half an hour of its track
    /// is stored, and the rest is in memory.
    #[test]
    fn a_leg_in_the_air_is_played_from_its_open_segment() {
        let db = testing::open();
        let start = DAY_26 + 12 * 3_600_000;
        let mut sim = Sim::new();
        for minute in 0..=40 {
            sim.feed(fix(start + minute * 60_000, (50.0, minute as f64 / 5.0), Some(35_000), 420.0));
        }
        testing::apply(&db, &sim.writes);
        let now = start + 40 * 60_000;
        let stored = db.query_row("SELECT max(ended_ms) FROM segments", [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(stored, start + 30 * 60_000);
        let mut p = Playback::default();
        make_all(&mut p, &db, &sim.t, now);
        let ends = |reply: &Json| {
            let points = reply["tracks"][0]["points"].as_array().unwrap().clone();
            (points[0][0].as_i64().unwrap(), points.last().unwrap()[0].as_i64().unwrap())
        };
        assert_eq!(ends(&ask(&mut p, &db, &sim.t, start + STEP_MS, &EVERYWHERE, now)), (0, 900));
        // The step that ended 10 minutes ago is made, and the one going on is not.
        assert_eq!(p.period(&db, &sim.t, now).unwrap()["to_ms"], start + 2 * STEP_MS);
        for minute in 41..=48 {
            sim.feed(fix(start + minute * 60_000, (50.0, minute as f64 / 5.0), Some(35_000), 420.0));
        }
        let now = start + 48 * 60_000;
        make_all(&mut p, &db, &sim.t, now);
        assert_eq!(p.period(&db, &sim.t, now).unwrap()["to_ms"], start + 3 * STEP_MS);
        assert_eq!(ends(&ask(&mut p, &db, &sim.t, start + 2 * STEP_MS, &EVERYWHERE, now)), (0, 900));
    }

    /// Memory keeps no earlier leg of an aircraft when neither of its airports is known.
    #[test]
    fn a_leg_that_memory_let_go_of_is_found_in_storage() {
        let db = testing::open();
        // So early that all of the day is made from the legs in memory.
        let noon = DAY_26 + 6 * 3_600_000;
        let now = noon + 50 * 60_000;
        let (first, second) =
            (leg(1, noon, noon + 1_800_000, Some("A")), leg(1, noon + 1_860_000, noon + 2_760_000, None));
        store_own(&db, &first, &eastwards(noon, 30, 50.0, 0.0));
        store_own(&db, &second, &[]);
        let mut t = Tracker::new();
        t.flights.restore(vec![first, second], 2, now);
        assert_eq!(t.legs().count(), 1);
        let mut p = Playback::default();
        make_all(&mut p, &db, &t, now);
        let earlier = [(format!("000001-{noon}"), OWN.to_string())];
        assert_eq!(flights(&ask(&mut p, &db, &t, noon, &EVERYWHERE, now)), earlier);
        assert_eq!(flights(&ask(&mut p, &db, &t, noon + STEP_MS, &EVERYWHERE, now)), earlier);
    }

    #[test]
    fn a_step_of_the_first_simplifier_is_no_silence() {
        // It dropped the points of a straight line: 20 minutes with the aircraft heard.
        let json = "[[0,50.0,0.0,35000,450,90],[1200000,50.0,4.0,35000,450,90]]";
        let points = points_of(stored_points(json, 0));
        assert!(points.windows(2).all(|w| !silence(&w[0], &w[1])), "{points:?}");
        assert_eq!(points[points.len() / 2].lon, 20_000);
        assert_eq!(stored_points(json, 1).len(), 2, "the second keeps a point every 5 minutes");
        assert!(stored_points("not json", 1).is_empty());
    }

    #[test]
    fn a_day_that_is_deleted_or_too_old_goes_and_one_imported_again_is_made_again() {
        let db = testing::open();
        let t = Tracker::new();
        let noon = DAY_25 + 12 * 3_600_000;
        let own = DAY_26 + 12 * 3_600_000;
        let now = DAY_26 + 20 * 3_600_000;
        store_archive(&db, DAY_25, &[(leg(1, noon, noon + 1_800_000, Some("A")), eastwards(noon, 30, 50.0, 0.0))]);
        store_own(&db, &leg(9, own, own + 1_800_000, Some("B")), &eastwards(own, 30, 50.0, 0.0));
        let mut p = Playback::default();
        make_all(&mut p, &db, &t, now);
        let period = p.period(&db, &t, now).unwrap();
        assert_eq!(period["holes"], json!([{ "from_ms": noon + 1_800_000, "to_ms": own }]));

        // The day is imported again with one leg more.
        store_archive(&db, DAY_25, &[(leg(2, noon, noon + 1_800_000, Some("A")), eastwards(noon, 30, 50.0, 0.0))]);
        db.execute("UPDATE archive_days SET imported_ms = imported_ms + 1", []).unwrap();
        make_all(&mut p, &db, &t, now);
        assert_eq!(flights(&ask(&mut p, &db, &t, noon, &EVERYWHERE, now)).len(), 2);

        let tiles = |table: &str| db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get::<_, i64>(0));
        for delete in store::DELETE_ARCHIVE_DAY {
            db.execute(delete, [DAY_25 / DAY_MS]).unwrap();
        }
        make_all(&mut p, &db, &t, now);
        assert_eq!(p.tracks(&db, &t, look(noon, &EVERYWHERE, 1), now, true).unwrap(), Answer::NotHeld);
        assert_eq!((tiles("archive_tiles").unwrap(), tiles("playback_tiles").unwrap() > 0), (0, true));

        // 30 days on, the tiles go with the tracks they were made from.
        let later = own + store::SEGMENT_RETAIN_MS + DAY_MS;
        make_all(&mut p, &db, &t, later);
        assert_eq!(tiles("playback_tiles").unwrap(), 0);
        assert_eq!(p.period(&db, &t, later).unwrap()["from_ms"], Json::Null);
        // Nothing is left to do, and nothing is done.
        assert_eq!(make_all(&mut p, &db, &t, later), 0);
    }

    #[test]
    fn work_that_was_cut_short_goes_on_after_a_restart() {
        let db = testing::open();
        let t = Tracker::new();
        let noon = DAY_25 + 12 * 3_600_000;
        let now = DAY_26 + 20 * 3_600_000;
        store_archive(&db, DAY_25, &[(leg(1, noon, noon + 5_400_000, Some("A")), eastwards(noon, 90, 50.0, 0.0))]);
        let whole = {
            let db = testing::open();
            store_archive(&db, DAY_25, &[(leg(1, noon, noon + 5_400_000, Some("A")), eastwards(noon, 90, 50.0, 0.0))]);
            make_all(&mut Playback::default(), &db, &t, now);
            db.run("SELECT id, tile FROM archive_tiles ORDER BY id", vec![]).unwrap()
        };
        // A restart after every few pieces of work.
        for pieces in (7..).take(200) {
            let mut p = Playback::default();
            if (0..pieces).any(|_| !p.work(&db, &t, now).unwrap()) {
                break;
            }
        }
        assert!(db.run("SELECT id, tile FROM archive_tiles ORDER BY id", vec![]).unwrap() == whole);
        assert!(whole.len() > 6);
    }

    #[test]
    fn a_crowded_view_is_thinned_and_says_so() {
        let db = testing::open();
        let t = Tracker::new();
        let noon = DAY_25 + 12 * 3_600_000;
        let now = DAY_26 + 9 * 3_600_000;
        let legs: Vec<_> = (0..5_000)
            .map(|i| {
                let (lat, lon) = ((i / 100) as f64, (i % 100) as f64);
                (leg(0x40_0000 + i, noon, noon + 900_000, Some("A")), eastwards(noon, 15, lat, lon))
            })
            .collect();
        store_archive(&db, DAY_25, &legs);
        let mut p = Playback::default();
        make_all(&mut p, &db, &t, now);
        let reply = ask(&mut p, &db, &t, noon, &EVERYWHERE, now);
        assert_eq!(reply["one_in"], 2);
        assert!((2_000..=MAX_TRACKS).contains(&reply["tracks"].as_array().unwrap().len()));
        // A small box shows them all, and a sample when one is asked for.
        let small = [[10.0, 10.0, 20.0, 20.0]];
        let all = flights(&ask(&mut p, &db, &t, noon, &small, now));
        assert!(all.len() > 100);
        let Answer::Tracks { body: sample, .. } = p.tracks(&db, &t, look(noon, &small, 4), now, true).unwrap() else {
            panic!()
        };
        let sample = flights(&serde_json::from_str(&sample).unwrap());
        assert!(sample.len() < all.len() / 2 && sample.iter().all(|f| all.contains(f)));
    }

    /// Heard by both sources, an aircraft counts once towards how many there are to show.
    #[test]
    fn two_sources_do_not_thin_a_view_twice() {
        let db = testing::open();
        let t = Tracker::new();
        let noon = DAY_26 + 12 * 3_600_000;
        let now = noon + 20 * 3_600_000;
        let legs: Vec<_> = (0..2_000)
            .map(|i| {
                let (lat, lon) = ((i / 50) as f64, (i % 50) as f64);
                (leg(0x40_0000 + i, noon, noon + 1_800_000, Some("A")), eastwards(noon, 30, lat, lon))
            })
            .collect();
        store_archive(&db, DAY_26, &legs);
        legs.iter().for_each(|(row, points)| store_own(&db, row, points));
        let mut p = Playback::default();
        make_all(&mut p, &db, &t, now);
        let reply = ask(&mut p, &db, &t, noon, &EVERYWHERE, now);
        assert_eq!((&reply["one_in"], &reply["count"]), (&json!(1), &json!(2_000)));
    }

    #[test]
    fn replies_are_kept_and_made_one_at_a_time() {
        let db = testing::open();
        let t = Tracker::new();
        let noon = DAY_25 + 12 * 3_600_000;
        let now = DAY_26 + 9 * 3_600_000;
        store_archive(&db, DAY_25, &[(leg(1, noon, noon + 900_000, Some("A")), eastwards(noon, 15, 50.0, 0.0))]);
        let mut p = Playback::default();
        make_all(&mut p, &db, &t, now);
        let mut get = |west: i32, now_ms: i64, waited: bool| {
            p.tracks(&db, &t, look(noon, &[[f64::from(west), 40.0, 10.0, 60.0]], 1), now_ms, waited).unwrap()
        };
        assert!(matches!(get(-1, now, false), Answer::Tracks { settled: true, .. }));
        for n in 1..=LONGEST_WAIT_MS / TURN_MS {
            assert_eq!(get(-2, now, false), Answer::Wait(n * TURN_MS), "each has a turn of its own");
        }
        assert_eq!(get(-2, now, false), Answer::Busy);
        assert!(matches!(get(-1, now, false), Answer::Tracks { .. }), "kept, so it waits for nothing");
        assert!(matches!(get(-2, now + TURN_MS, true), Answer::Tracks { .. }), "its turn came");
        assert!(matches!(get(-2, now + TURN_MS, false), Answer::Tracks { .. }), "made for the one before it");
        // One turn has passed, so there is room for one more to wait.
        assert_eq!(get(-3, now + TURN_MS, false), Answer::Wait(LONGEST_WAIT_MS));
        assert_eq!(get(-3, now + TURN_MS, false), Answer::Busy);
        assert!(matches!(get(-3, now + 60_000, false), Answer::Tracks { .. }), "nobody waits any longer");
    }

    #[test]
    fn a_reply_is_for_good_only_when_every_source_was_read() {
        let db = testing::open();
        let t = Tracker::new();
        let noon = DAY_26 + 12 * 3_600_000;
        let now = noon + 5 * 3_600_000;
        store_own(&db, &leg(1, noon, noon + 1_800_000, Some("A")), &eastwards(noon, 30, 50.0, 0.0));
        let mut p = Playback::default();
        make_all(&mut p, &db, &t, now);
        assert!(matches!(
            p.tracks(&db, &t, look(noon, &EVERYWHERE, 1), now, true).unwrap(),
            Answer::Tracks { settled: true, .. }
        ));
        // The day is imported, and its tiles are not made yet.
        store_archive(&db, DAY_26, &[(leg(2, noon, noon + 1_800_000, Some("A")), eastwards(noon, 30, 50.0, 0.0))]);
        assert!(matches!(
            p.tracks(&db, &t, look(noon, &EVERYWHERE, 1), now, true).unwrap(),
            Answer::Tracks { settled: false, .. }
        ));
        make_all(&mut p, &db, &t, now);
        let Answer::Tracks { body, settled: true, own: true } =
            p.tracks(&db, &t, look(noon, &EVERYWHERE, 1), now, true).unwrap()
        else {
            panic!()
        };
        assert_eq!(flights(&serde_json::from_str(&body).unwrap()).len(), 2, "the reply kept from before is gone");
    }
}
