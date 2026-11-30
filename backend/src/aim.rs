//! Aims each circle call where it cuts the served error most. Pure, so the shell only asks
//! for a centre just before each fetch, and each choice sees the fixes of the call before.

use std::collections::VecDeque;

use crate::feeds::{self, Coverage, TILES};
use crate::model::{Bbox, EARTH_RADIUS_M, SourceId};

const CELL_DEG: f64 = 2.0;
const ROWS: usize = 90;
const COLS: usize = 180;
const CELLS: usize = ROWS * COLS;
const NEVER: i64 = i64::MIN;

/// An aircraft's age stops growing here, so aircraft that no feed hears any more cannot
/// pile up demand.
pub const AGE_CAP_MS: i64 = 300_000;
/// A feed that hears an aircraft returns a position at most 60 s old. When the feed's
/// newest fix is older than its last poll by more than this, the feed missed the aircraft.
/// The other 10 s cover clock skew.
const MISSED_AFTER_MS: i64 = 70_000;

/// A view's weight halves every 10 minutes.
const VIEW_HALF_LIFE_MS: f64 = 600_000.0;
const VIEW_KEEP_MS: i64 = 30 * 60_000;
const MAX_VIEWS: usize = 2_000;
/// A wider or taller request shows too much of the world to say where anyone looks.
const MAX_VIEW_DEG: f64 = 30.0;
/// Viewed cells with at least this view factor are explored like seeds.
const EXPLORE_VIEW: f64 = 0.1;
/// The backend cannot tell one client refreshing every 10 s, a view factor near 76, from
/// many viewers. Capped at 8, a watched place gets at most 3 times the polls, the square
/// root of 1 + 8, so one client cannot pull most of the budget.
const MAX_VIEW_FACTOR: f64 = 8.0;

/// One aircraft as aiming sees it, for one feed: where its served fix is, when that fix
/// was taken, how fast its error grows, and when the feed's own newest fix was taken.
#[derive(Clone, Copy, Debug)]
pub struct ServedFix {
    pub lat: f64,
    pub lon: f64,
    pub at_ms: i64,
    pub growth_m_per_s: f64,
    /// `i64::MIN` when the feed never returned this aircraft.
    pub heard_ms: i64,
}

#[derive(Clone, Debug)]
pub struct Aim {
    /// Per source, when one of its successful circles last covered each cell.
    polled: [Vec<i64>; SourceId::COUNT],
    /// Per source, the centres aimed at so far in this tick.
    tick: [Vec<(f64, f64)>; SourceId::COUNT],
    /// Per follower, how many lead calls this tick had when it last followed one.
    followed: [usize; SourceId::COUNT],
    /// The boxes of recent map requests, oldest first, as `(at_ms, bbox)`.
    views: VecDeque<(i64, Bbox)>,
}

impl Default for Aim {
    fn default() -> Self {
        Aim {
            polled: std::array::from_fn(|_| vec![NEVER; CELLS]),
            tick: Default::default(),
            followed: [0; SourceId::COUNT],
            views: VecDeque::new(),
        }
    }
}

impl Aim {
    /// Forgets the centres of the last tick.
    pub fn start_tick(&mut self) {
        self.tick.iter_mut().for_each(Vec::clear);
        self.followed = [0; SourceId::COUNT];
    }

    /// The centres aimed at so far in this tick.
    pub fn tick_centres(&self, source: SourceId) -> &[(f64, f64)] {
        &self.tick[source.index()]
    }

    /// Records the boxes of one map request. A request without a bbox gets the world box,
    /// which is too wide to count.
    pub fn note_view(&mut self, boxes: &[Bbox], now_ms: i64) {
        let width: f64 = boxes.iter().map(|b| b[2] - b[0]).sum();
        let height = boxes.iter().map(|b| b[3] - b[1]).fold(0.0, f64::max);
        if boxes.is_empty() || width > MAX_VIEW_DEG || height > MAX_VIEW_DEG {
            return;
        }
        self.views.extend(boxes.iter().map(|&b| (now_ms, b)));
        while self.views.front().is_some_and(|&(at, _)| at < now_ms - VIEW_KEEP_MS) || self.views.len() > MAX_VIEWS {
            self.views.pop_front();
        }
    }

    /// Picks the centre of the next call of `source`. `None` for a world source.
    ///
    /// A follower reuses its lead's latest centre in this tick. The lead's first call in a
    /// tick explores. Every other call goes where it covers the most demand, or explores
    /// when there is none.
    pub fn aim(
        &mut self,
        source: SourceId,
        served: impl IntoIterator<Item = ServedFix>,
        now_ms: i64,
    ) -> Option<(f64, f64)> {
        let spec = feeds::spec(source);
        let Coverage::Circles { radius_km } = spec.coverage else { return None };
        let centre = if let Some(centre) = self.follow(source) {
            centre
        } else {
            let views = self.view_factors(now_ms);
            if spec.follows.is_none() && self.tick[source.index()].is_empty() {
                self.explore(source, &views)
            } else {
                let demand = self.demand(source, served, &views, now_ms);
                best(&demand, radius_km).unwrap_or_else(|| self.explore(source, &views))
            }
        };
        self.tick[source.index()].push(centre);
        Some(centre)
    }

    /// Marks the cells a successful call of `source` covered.
    pub fn note_polled(&mut self, source: SourceId, centre: (f64, f64), now_ms: i64) {
        let Coverage::Circles { radius_km } = feeds::spec(source).coverage else { return };
        let polled = &mut self.polled[source.index()];
        for_each_covered(centre, radius_km, |cell| polled[cell] = polled[cell].max(now_ms));
    }

    /// The centre of the lead's latest call in this tick, unless this follower already
    /// followed that call. That happens when the lead's round stopped after a failure.
    fn follow(&mut self, source: SourceId) -> Option<(f64, f64)> {
        let lead = &self.tick[feeds::spec(source).follows?.index()];
        let centre = *lead.last()?;
        if self.followed[source.index()] == lead.len() {
            return None;
        }
        self.followed[source.index()] = lead.len();
        Some(centre)
    }

    /// The seed or viewed cell that `source` polled longest ago.
    fn explore(&self, source: SourceId, views: &[f64]) -> (f64, f64) {
        let polled = &self.polled[source.index()];
        let viewed = views.iter().enumerate().filter(|(_, v)| **v > EXPLORE_VIEW).map(|(cell, _)| cell_centre(cell));
        TILES.iter().copied().chain(viewed).min_by_key(|&(lat, lon)| polled[cell_of(lat, lon)]).expect("seeds")
    }

    /// Each cell's view factor. It sums every recent view of the cell, weighted by how
    /// recent it is, up to `MAX_VIEW_FACTOR`.
    fn view_factors(&self, now_ms: i64) -> Vec<f64> {
        let mut views = vec![0.0; CELLS];
        for &(at, b) in self.views.iter().filter(|(at, _)| now_ms - at <= VIEW_KEEP_MS) {
            let weight = 0.5f64.powf((now_ms - at).max(0) as f64 / VIEW_HALF_LIFE_MS);
            let col = |lon: f64| (((lon + 180.0) / CELL_DEG).floor() as i64).clamp(0, COLS as i64 - 1) as usize;
            for row in row_of(b[1])..=row_of(b[3]) {
                for c in col(b[0])..=col(b[2]) {
                    views[row * COLS + c] += weight;
                }
            }
        }
        views.iter_mut().for_each(|v| *v = v.min(MAX_VIEW_FACTOR));
        views
    }

    fn demand(
        &self,
        source: SourceId,
        served: impl IntoIterator<Item = ServedFix>,
        views: &[f64],
        now_ms: i64,
    ) -> Vec<f64> {
        let polled = &self.polled[source.index()];
        let mut demand = vec![0.0; CELLS];
        for a in served {
            let cell = cell_of(a.lat, a.lon);
            // `source` polled the cell after the served fix was taken and did not return
            // the aircraft, so it does not hear it there. Without this, it would keep coming
            // back whenever everything else had just been polled. The aircraft counts again
            // once another feed reports it.
            if polled[cell] >= a.at_ms && a.heard_ms < polled[cell].saturating_sub(MISSED_AFTER_MS) {
                continue;
            }
            let age_ms = (now_ms - a.at_ms).min(now_ms.saturating_sub(polled[cell])).clamp(0, AGE_CAP_MS);
            let age_s = age_ms as f64 / 1000.0;
            // The age is squared on purpose. Polling a place once weight × age² reaches a
            // common level gives it a poll rate that grows with the square root of its
            // weight, which minimises the average error for a fixed number of calls.
            // weight × age would starve quiet places.
            demand[cell] += a.growth_m_per_s * age_s * age_s;
        }
        // Each view of a cell counts its aircraft once more.
        demand.iter_mut().zip(views).for_each(|(d, v)| *d *= 1.0 + v);
        demand
    }
}

/// The centre of the cell whose circle covers the most demand. Ties go to the lower cell.
fn best(demand: &[f64], radius_km: f64) -> Option<(f64, f64)> {
    let mut best: Option<(f64, usize)> = None;
    for (cell, score) in scores(demand, radius_km) {
        if best.is_none_or(|(top, _)| score > top) {
            best = Some((score, cell));
        }
    }
    best.map(|(_, cell)| cell_centre(cell))
}

/// For each cell with demand, the demand that a circle centred on it covers.
fn scores(demand: &[f64], radius_km: f64) -> impl Iterator<Item = (usize, f64)> {
    // A circle centred on a cell covers the runs of a circle centred on column 0 of the
    // same row, shifted by the cell's column. So the trigonometry runs once per row.
    let runs: Vec<Vec<(usize, i64, i64)>> = (0..ROWS)
        .map(|row| {
            let mut runs = Vec::new();
            for_each_run(cell_centre(row * COLS), radius_km, |r, first, last| runs.push((r, first, last)));
            runs
        })
        .collect();
    demand.iter().enumerate().filter(|(_, d)| **d > 0.0).map(move |(cell, _)| {
        let (row, col) = (cell / COLS, (cell % COLS) as i64);
        let mut score = 0.0;
        for &(r, first, last) in &runs[row] {
            for c in first + col..=last + col {
                score += demand[r * COLS + c.rem_euclid(COLS as i64) as usize];
            }
        }
        (cell, score)
    })
}

fn row_of(lat: f64) -> usize {
    (((lat + 90.0) / CELL_DEG).floor() as i64).clamp(0, ROWS as i64 - 1) as usize
}

fn cell_of(lat: f64, lon: f64) -> usize {
    let col = (((lon + 180.0) / CELL_DEG).floor() as i64).rem_euclid(COLS as i64) as usize;
    row_of(lat) * COLS + col
}

fn cell_centre(cell: usize) -> (f64, f64) {
    let (row, col) = (cell / COLS, cell % COLS);
    (-90.0 + CELL_DEG * (row as f64 + 0.5), -180.0 + CELL_DEG * (col as f64 + 0.5))
}

/// Calls `f` once with each cell whose centre lies within `radius_km` of `centre`, by
/// great-circle distance.
fn for_each_covered(centre: (f64, f64), radius_km: f64, mut f: impl FnMut(usize)) {
    for_each_run(centre, radius_km, |row, first, last| {
        for col in first..=last {
            f(row * COLS + col.rem_euclid(COLS as i64) as usize);
        }
    });
}

/// The covered cells of each row, as `f(row, first, last)` over a run of columns. A run
/// past either end of the row wraps, and a run never holds a column twice.
fn for_each_run(centre: (f64, f64), radius_km: f64, mut f: impl FnMut(usize, i64, i64)) {
    let (lat, lon) = centre;
    let reach = radius_km * 1000.0 / EARTH_RADIUS_M;
    let cos_reach = reach.cos();
    let (sin1, cos1) = lat.to_radians().sin_cos();
    for row in row_of(lat - reach.to_degrees())..=row_of(lat + reach.to_degrees()) {
        let (sin2, cos2) = (-90.0 + CELL_DEG * (row as f64 + 0.5)).to_radians().sin_cos();
        // cos(d) = sin1 sin2 + cos1 cos2 cos(dlon), and d grows with |dlon| up to 180°, so
        // the covered cells of a row are one run of columns around `lon`.
        let (num, den) = (cos_reach - sin1 * sin2, cos1 * cos2);
        let half_deg = if num <= -den {
            180.0
        } else if num > den {
            continue;
        } else {
            (num / den).acos().to_degrees()
        };
        let first = ((lon - half_deg + 180.0) / CELL_DEG - 0.5).ceil() as i64;
        let last = ((lon + half_deg + 180.0) / CELL_DEG - 0.5).floor() as i64;
        if last - first + 1 >= COLS as i64 {
            f(row, 0, COLS as i64 - 1);
        } else if first <= last {
            f(row, first, last);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feeds::{Call, Config, PollOutcome};
    use crate::model::{Fix, FixKind, Icao};
    use crate::tracker::Tracker;

    const MIN: i64 = 60_000;
    const T0: i64 = 1_800_000_000_000;
    const EVERY_FEED: &[SourceId] = &SourceId::ALL;
    const OPENSKY_ONLY: &[SourceId] = &[SourceId::OpenSky];
    const ADSB_FI_AND_LOL: &[SourceId] = &[SourceId::AdsbFi, SourceId::AdsbLol];
    /// OpenSky is due at the first tick and never again.
    const OPENSKY_ONCE: Config =
        Config { opensky_auth: false, opensky_every_s: Some(1_000_000_000), flyitaly_key: false };

    /// An aircraft that holds its position in the air at 450 kt, heard by `heard_by`.
    struct Plane {
        icao: u32,
        at: (f64, f64),
        heard_by: &'static [SourceId],
    }

    impl Plane {
        fn fix(&self, source: SourceId, at_ms: i64) -> Fix {
            Fix {
                source,
                icao: Icao(self.icao),
                at_ms,
                lat: self.at.0,
                lon: self.at.1,
                alt_ft: Some(35_000),
                ground: false,
                gs_kt: Some(450.0),
                track_deg: None,
                kind: FixKind::Adsb,
                epu_m: 10.0,
                callsign: None,
                reg: None,
                type_code: None,
            }
        }
    }

    fn cluster(planes: &mut Vec<Plane>, n: usize, at: (f64, f64), heard_by: &'static [SourceId]) {
        for _ in 0..n {
            planes.push(Plane { icao: planes.len() as u32 + 1, at, heard_by });
        }
    }

    /// 60 places on a 20° by 36° lattice, so far apart that no circle covers two.
    fn lattice() -> Vec<(f64, f64)> {
        let lats = [-50.0, -30.0, -10.0, 10.0, 30.0, 50.0];
        lats.iter().flat_map(|&lat| (0..10).map(move |k| (lat, -170.0 + 36.0 * k as f64))).collect()
    }

    fn radius_km(source: SourceId) -> f64 {
        match feeds::spec(source).coverage {
            Coverage::Circles { radius_km } => radius_km,
            Coverage::World => f64::INFINITY,
        }
    }

    /// Runs whole ticks against a fixed traffic map. Each feed answers a call with the
    /// aircraft it hears inside the circle, each 1 s old, and the calls are 1.1 s apart.
    struct Sim {
        tracker: Tracker,
        cfg: Config,
        planes: Vec<Plane>,
        now: i64,
        calls: Vec<(i64, Call)>,
    }

    impl Sim {
        fn new(planes: Vec<Plane>, cfg: Config) -> Sim {
            Sim { tracker: Tracker::new(), cfg, planes, now: T0, calls: Vec::new() }
        }

        fn tick(&mut self) {
            let start = self.now;
            for source in self.tracker.claim(self.now, &self.cfg) {
                self.call(source);
            }
            self.tracker.sweep(self.now);
            self.now = start + MIN;
        }

        /// Waits out the source's gap as the shell does, aims one call of `source`, answers
        /// it, and moves the clock on 1.1 s.
        fn call(&mut self, source: SourceId) -> Call {
            self.now += self.tracker.wait_ms(source, self.now);
            let call = self.tracker.aim(source, self.now);
            let fixes: Vec<Fix> = self
                .planes
                .iter()
                .filter(|p| p.heard_by.contains(&source))
                .filter(|p| call.centre.is_none_or(|c| great_circle_km(c, p.at) <= radius_km(source)))
                .map(|p| p.fix(source, self.now - 1_000))
                .collect();
            self.tracker.note_poll(&call, self.now, &PollOutcome::Ok { fixes: fixes.len() });
            self.tracker.ingest(fixes, self.now);
            self.tracker.settle(self.now);
            self.calls.push((self.now, call.clone()));
            self.now += 1_100;
            call
        }

        /// When `source`'s circles covered `at`, from `from_ms` on.
        fn visits(&self, source: SourceId, at: (f64, f64), from_ms: i64) -> Vec<i64> {
            self.calls
                .iter()
                .filter(|(t, c)| *t >= from_ms && c.source == source)
                .filter(|(_, c)| c.centre.is_some_and(|centre| great_circle_km(centre, at) <= radius_km(source)))
                .map(|(t, _)| *t)
                .collect()
        }
    }

    #[test]
    fn busy_places_get_more_polls_by_the_square_root_of_their_weight() {
        // Even places hold 9 aircraft and odd places 1, so the weights differ 9 times.
        let places = lattice();
        let mut planes = Vec::new();
        for (i, &at) in places.iter().enumerate() {
            cluster(&mut planes, if i % 2 == 0 { 9 } else { 1 }, at, EVERY_FEED);
        }
        let mut sim = Sim::new(planes, OPENSKY_ONCE);
        for _ in 0..130 {
            sim.tick();
        }
        let polls: Vec<usize> =
            places.iter().map(|&at| sim.visits(SourceId::AdsbFi, at, T0 + 10 * MIN).len()).collect();
        let mean = |odd: usize| polls.iter().skip(odd).step_by(2).sum::<usize>() as f64 / 30.0;
        let (busy, quiet) = (mean(0), mean(1));
        let quietest = polls.iter().skip(1).step_by(2).min().copied().unwrap();
        println!("polls per place over 120 ticks: busy {busy:.1}, quiet {quiet:.1}, quietest {quietest}");
        assert!(quietest > 0, "every quiet place is still polled");
        let ratio = busy / quiet;
        assert!((3.0 / 1.5..=3.0 * 1.5).contains(&ratio), "busy/quiet = {ratio:.2}, want near sqrt(9) = 3");
    }

    #[test]
    fn a_feed_stops_aiming_at_aircraft_it_does_not_hear_until_their_age_regrows() {
        // 20 aircraft only OpenSky hears, in mid-Atlantic. OpenSky also hears the lattice in
        // the first case. In the second, adsb.fi finds the lattice only by exploring, so
        // little else competes for its calls.
        let hidden = (0.0, -26.0);
        for lattice_heard_by in [EVERY_FEED, ADSB_FI_AND_LOL] {
            let mut planes = Vec::new();
            cluster(&mut planes, 20, hidden, OPENSKY_ONLY);
            for at in lattice() {
                cluster(&mut planes, 1, at, lattice_heard_by);
            }
            let mut sim = Sim::new(planes, Config { opensky_every_s: Some(120), ..OPENSKY_ONCE });
            for _ in 0..30 {
                sim.tick();
            }
            let visits = sim.visits(SourceId::AdsbFi, hidden, T0);
            let calls = sim.calls.iter().filter(|(_, c)| c.source == SourceId::AdsbFi).count();
            let gaps: Vec<i64> = visits.windows(2).map(|w| (w[1] - w[0]) / 1000).collect();
            println!("adsb.fi made {} of {calls} calls at aircraft it cannot hear, gaps in s: {gaps:?}", visits.len());
            assert!(visits.len() >= 2, "adsb.fi comes back once another feed reports them");
            assert!(gaps.iter().all(|&g| g >= 10), "adsb.fi re-aimed within seconds: {gaps:?}");
            assert!(visits.len() * 100 < calls * 3, "{} of {calls} calls wasted", visits.len());
        }
    }

    fn box_around((lat, lon): (f64, f64)) -> Bbox {
        [lon - 1.0, lat - 1.0, lon + 1.0, lat + 1.0]
    }

    #[test]
    fn a_viewed_place_gets_more_polls_until_the_view_decays() {
        // Two places with equal traffic, at the same latitude and far from every seed.
        let (viewed, other) = ((-30.0, -134.0), (-30.0, -98.0));
        let mut planes = Vec::new();
        for at in lattice() {
            cluster(&mut planes, 3, at, EVERY_FEED);
        }
        let mut sim = Sim::new(planes, OPENSKY_ONCE);
        let polls = |sim: &Sim, from: i64| {
            (sim.visits(SourceId::AdsbFi, viewed, from).len(), sim.visits(SourceId::AdsbFi, other, from).len())
        };
        for _ in 0..30 {
            sim.tracker.note_view(&[box_around(viewed)], sim.now);
            sim.tick();
        }
        let (a, b) = polls(&sim, T0);
        println!("while viewed: {a} polls of the viewed place, {b} of the other");
        assert!(a as f64 >= 1.5 * b as f64, "viewed {a}, other {b}");
        // Views count for 30 minutes.
        for _ in 0..31 {
            sim.tick();
        }
        let from = sim.now;
        for _ in 0..40 {
            sim.tick();
        }
        let (a, b) = polls(&sim, from);
        println!("after the view decayed: {a} and {b}");
        assert!(a.abs_diff(b) <= 1, "viewed {a}, other {b}");
    }

    #[test]
    fn exploring_finds_traffic_only_where_people_look() {
        // OpenSky does not hear the aircraft at `unknown`, and no seed is near it.
        let unknown = (-60.0, 0.0);
        for view in [false, true] {
            let mut planes = Vec::new();
            for at in lattice() {
                cluster(&mut planes, 3, at, EVERY_FEED);
            }
            cluster(&mut planes, 5, unknown, ADSB_FI_AND_LOL);
            let mut sim = Sim::new(planes, OPENSKY_ONCE);
            for _ in 0..45 {
                sim.tick();
            }
            let from = sim.now;
            for _ in 0..2 {
                if view {
                    sim.tracker.note_view(&[box_around(unknown)], sim.now);
                }
                sim.tick();
            }
            assert_eq!(!sim.visits(SourceId::AdsbFi, unknown, from).is_empty(), view, "view {view}");
        }
    }

    #[test]
    fn views_wider_than_30_degrees_and_old_views_do_not_count() {
        let mut aim = Aim::default();
        aim.note_view(&[[-180.0, -90.0, 180.0, 90.0]], T0);
        aim.note_view(&[[170.0, 0.0, 180.0, 10.0], [-180.0, 0.0, -159.0, 10.0]], T0);
        aim.note_view(&[[0.0, 0.0, 10.0, 31.0]], T0);
        assert!(aim.view_factors(T0).iter().all(|&v| v == 0.0));
        aim.note_view(&[[170.0, 0.0, 180.0, 1.0], [-180.0, 0.0, -179.0, 1.0]], T0);
        let views = aim.view_factors(T0 + 10 * MIN);
        assert_eq!(views[cell_of(0.5, 179.0)], 0.5);
        assert_eq!(views[cell_of(0.5, -179.5)], 0.5);
        assert_eq!(views.iter().filter(|&&v| v > 0.0).count(), 6);
        assert!(aim.view_factors(T0 + 31 * MIN).iter().all(|&v| v == 0.0));
        for i in 0..2_500 {
            aim.note_view(&[box_around((0.0, 0.0))], T0 + i);
        }
        assert_eq!(aim.views.len(), 2_000);
        assert_eq!(aim.views.front().map(|v| v.0), Some(T0 + 500));
        // 2,000 views of one place count no more than 8.
        assert_eq!(aim.view_factors(T0 + 2_500)[cell_of(0.0, 0.0)], MAX_VIEW_FACTOR);
    }

    #[test]
    fn exploration_visits_every_seed_within_40_ticks() {
        let mut busy = Vec::new();
        for at in lattice() {
            cluster(&mut busy, 3, at, EVERY_FEED);
        }
        for (planes, name) in [(Vec::new(), "no traffic"), (busy, "the lattice")] {
            let mut sim = Sim::new(planes, OPENSKY_ONCE);
            for _ in 0..40 {
                sim.tick();
            }
            for seed in TILES {
                assert!(!sim.visits(SourceId::AdsbFi, seed, T0).is_empty(), "{seed:?} not visited with {name}");
            }
            // The first adsb.fi call of every tick explores.
            let firsts = sim.calls.iter().filter(|(t, c)| c.source == SourceId::AdsbFi && (t - T0) % MIN == 0);
            assert!(firsts.clone().count() >= 39 && firsts.clone().all(|(_, c)| TILES.contains(&c.centre.unwrap())));
        }
    }

    #[test]
    fn a_follower_reuses_the_leads_latest_centre_and_aims_alone_without_it() {
        let busiest = (30.0, 46.0);
        let mut planes = Vec::new();
        cluster(&mut planes, 20, busiest, EVERY_FEED);
        for at in lattice() {
            cluster(&mut planes, 1, at, EVERY_FEED);
        }
        let mut sim = Sim::new(planes, Config { flyitaly_key: true, ..OPENSKY_ONCE });
        sim.tick();
        let mut followed = 0;
        for (i, (_, call)) in sim.calls.iter().enumerate() {
            if feeds::spec(call.source).follows.is_some() {
                let (_, lead) = sim.calls[..i].iter().rfind(|(_, c)| c.source == SourceId::AdsbFi).unwrap();
                assert_eq!(call.centre, lead.centre, "{:?}", call.source);
                followed += 1;
            }
        }
        assert_eq!(followed, 7, "adsb.lol's call and FlyItalyADSB's six");

        // adsb.fi backs off for an hour. The followers aim by their own demand: each call
        // goes to a different place with traffic.
        sim.tracker.sched.sources[SourceId::AdsbFi.index()].next_due_ms = T0 + 60 * MIN;
        let before = sim.calls.len();
        for _ in 0..3 {
            sim.tick();
        }
        let alone = &sim.calls[before..];
        let count = |source| alone.iter().filter(|(_, c)| c.source == source).count();
        assert_eq!((count(SourceId::AdsbFi), count(SourceId::AdsbLol), count(SourceId::FlyItaly)), (0, 1, 18));
        let mut places = lattice();
        places.push(busiest);
        for tick in alone.chunk_by(|(a, _), (b, _)| (a - T0) / MIN == (b - T0) / MIN) {
            let centres: Vec<(f64, f64)> = tick.iter().map(|(_, c)| c.centre.unwrap()).collect();
            assert!(centres.iter().enumerate().all(|(i, c)| !centres[..i].contains(c)), "{centres:?}");
            for (_, call) in tick {
                let c = call.centre.unwrap();
                assert!(places.iter().any(|&p| great_circle_km(c, p) <= radius_km(call.source)), "{c:?}");
            }
        }
    }

    #[test]
    fn a_follower_follows_each_lead_call_once() {
        let mut planes = Vec::new();
        for at in lattice() {
            cluster(&mut planes, 1, at, EVERY_FEED);
        }
        let mut sim = Sim::new(planes, Config { flyitaly_key: true, ..OPENSKY_ONCE });
        sim.tick();
        // The next tick, adsb.fi fails after its third call, so the shell skips the rest.
        let cfg = sim.cfg;
        sim.tracker.claim(sim.now, &cfg);
        let lead: Vec<Call> = (0..3).map(|_| sim.call(SourceId::AdsbFi)).collect();
        let follower: Vec<Call> = (0..3).map(|_| sim.call(SourceId::FlyItaly)).collect();
        assert_eq!(follower[0].centre, lead[2].centre);
        assert!(follower[1..].iter().all(|c| c.centre != lead[2].centre), "{follower:?}");
    }

    #[test]
    #[ignore = "timing: cargo test --release aim_cost -- --ignored --nocapture"]
    fn aim_cost() {
        // 8,000 aircraft spread evenly between 80° S and 80° N, so most sit in a cell of
        // their own and nearly every occupied cell is a candidate.
        let mut seed = 7u64;
        let mut unit = || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut planes = Vec::new();
        for _ in 0..8_000 {
            cluster(&mut planes, 1, (unit() * 160.0 - 80.0, unit() * 360.0 - 180.0), EVERY_FEED);
        }
        let mut t = Tracker::new();
        t.ingest(planes.iter().map(|p| p.fix(SourceId::OpenSky, T0 - 30_000)).collect(), T0);
        t.settle(T0);
        // The most views kept, each as wide as counts.
        for _ in 0..2_000 {
            let (lat, lon) = (unit() * 120.0 - 60.0, unit() * 300.0 - 150.0);
            t.note_view(&[[lon - 15.0, lat - 15.0, lon + 15.0, lat + 15.0]], T0);
        }
        t.claim(T0, &OPENSKY_ONCE);
        t.aim(SourceId::AdsbFi, T0);
        let n = 50;
        let started = std::time::Instant::now();
        for _ in 0..n {
            std::hint::black_box(t.aim(SourceId::AdsbFi, T0));
        }
        let per_call = started.elapsed() / n;
        println!("aim with 8,000 aircraft and 2,000 views: {per_call:?} per call");
        assert!(per_call < std::time::Duration::from_millis(10));
    }

    #[test]
    fn scores_match_summing_the_covered_cells() {
        let mut seed = 11u64;
        let mut demand = vec![0.0; CELLS];
        for _ in 0..3_000 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            demand[(seed >> 33) as usize % CELLS] += (seed % 1_000) as f64;
        }
        for radius_km in [463.0, 500.0] {
            for (cell, score) in scores(&demand, radius_km) {
                let mut want = 0.0;
                for_each_covered(cell_centre(cell), radius_km, |c| want += demand[c]);
                assert!((score - want).abs() <= 1e-9 * want, "cell {cell}: {score} != {want}");
            }
        }
    }

    fn great_circle_km(a: (f64, f64), b: (f64, f64)) -> f64 {
        let (la1, la2) = (a.0.to_radians(), b.0.to_radians());
        let h =
            ((la2 - la1) / 2.0).sin().powi(2) + la1.cos() * la2.cos() * ((b.1 - a.1).to_radians() / 2.0).sin().powi(2);
        2.0 * EARTH_RADIUS_M / 1000.0 * h.sqrt().asin()
    }

    #[test]
    fn cells_follow_the_2_degree_grid() {
        assert_eq!(cell_of(-90.0, -180.0), 0);
        assert_eq!(cell_of(90.0, 180.0), 89 * COLS);
        assert_eq!(cell_of(50.0, 8.6), 70 * COLS + 94);
        assert_eq!(cell_centre(70 * COLS + 94), (51.0, 9.0));
        assert_eq!(cell_of(-0.1, -179.9), 44 * COLS);
        assert_eq!(cell_of(0.0, 179.99), 45 * COLS + 179);
    }

    #[test]
    fn covered_cells_match_a_brute_force_distance_check() {
        let mut centres: Vec<(f64, f64)> = TILES.to_vec();
        centres.extend([(89.9, 0.0), (-88.5, 37.0), (0.3, 179.6), (65.0, -179.0), (-1.0, -180.0)]);
        centres.extend((0..ROWS).map(|row| cell_centre(row * COLS + row)));
        for radius_km in [463.0, 500.0] {
            for &centre in &centres {
                let mut got = Vec::new();
                for_each_covered(centre, radius_km, |c| got.push(c));
                got.sort_unstable();
                let want: Vec<usize> =
                    (0..CELLS).filter(|&c| great_circle_km(centre, cell_centre(c)) <= radius_km).collect();
                assert_eq!(got, want, "{centre:?} at {radius_km} km");
            }
        }
    }
}
