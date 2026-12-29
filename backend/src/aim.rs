//! Aims each circle call where it cuts the served error most. Pure, so the shell only asks
//! for a centre just before each fetch, and each choice sees the fixes of the call before.

use std::collections::VecDeque;

use crate::feeds::{self, Coverage, TILES};
use crate::model::{Bbox, EARTH_RADIUS_M, SourceId, distance_m};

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

/// A place someone requested in the last 30 s is watched now. The app asks every 10 s.
pub const ACTIVE_MS: i64 = 30_000;
/// A watched place is due for another call once its last covering call is this old.
const DUE_MS: i64 = 10_000;
/// Each request refreshes the active view of the same place or adds one. When this many
/// are kept, the one requested longest ago makes room.
const MAX_ACTIVE: usize = 256;
/// A call covers a view when its circle holds the view's circle, or as much of it as one
/// circle can hold, to within this much at the edge. 50 km of a 463 km circle is about 7%
/// of its area.
const COVER_SLACK_KM: f64 = 50.0;

/// A call for a watched place is centred to the nearest half degree, 55 km, not on the
/// point requested. See `view_centre`.
const VIEW_CENTRE_DEG: f64 = 0.5;

/// A circle on the Earth's surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Circle {
    pub lat: f64,
    pub lon: f64,
    pub radius_km: f64,
}

impl Circle {
    /// The circle about the boxes' centre that reaches their farthest corner. Two boxes
    /// are one box split at the antimeridian, as `api::parse_bbox` makes them.
    pub fn around(boxes: &[Bbox]) -> Option<Circle> {
        let (west, east) = match boxes {
            [b] => (b[0], b[2]),
            [a, b] => (a[0], b[2] + 360.0),
            _ => return None,
        };
        let (south, north) = (boxes[0][1], boxes[0][3]);
        let (lat, mid) = ((south + north) / 2.0, (west + east) / 2.0);
        let lon = (mid + 180.0).rem_euclid(360.0) - 180.0;
        let corners = [(south, west), (south, east), (north, west), (north, east)];
        let radius_m = corners.iter().map(|&(clat, clon)| distance_m(lat, lon, clat, clon)).fold(0.0, f64::max);
        Some(Circle { lat, lon, radius_km: radius_m / 1000.0 })
    }

    /// Two requests for the same place, to 0.01° and 1 km, share one active view.
    fn key(&self) -> (i64, i64, i64) {
        ((self.lat * 100.0).round() as i64, (self.lon * 100.0).round() as i64, self.radius_km.round() as i64)
    }
}

/// A follower whose lead makes no call in a tick explores on every this many of its calls.
const ALONE_EXPLORE_EVERY: usize = 5;

/// A place someone is watching now: the circle of a map request that arrived in the last
/// `ACTIVE_MS`. `Aim` owns the active views. A request for the same place refreshes its
/// view, and a view nobody requested for `ACTIVE_MS` is ignored and later dropped.
///
/// A call of a source with `view_every` set may go to the view that is due, so the people
/// watching it see positions at most about `DUE_MS` old.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActiveView {
    pub circle: Circle,
    /// When the latest request for this place arrived.
    pub seen_ms: i64,
    /// When a successful call of the lead last covered the view. `i64::MIN` until then.
    ///
    /// A follower's reply does not count here, however full. Its fixes rarely become the
    /// served fix while the lead's are recent: FlyItalyADSB's 1.2 s time resolution costs a
    /// 450 kt aircraft 127 m, as much as 16 s of age, so the served fix of a fast aircraft
    /// stays the lead's older one. An empty or thin reply would not help either.
    pub lead_polled_ms: i64,
    /// When a successful call of any feed last covered the view.
    pub polled_ms: i64,
}

impl ActiveView {
    fn is_active(&self, now_ms: i64) -> bool {
        now_ms - self.seen_ms <= ACTIVE_MS
    }
}

/// One 2° cell that people viewed, for `/v1/views`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewedCell {
    /// The cell's centre.
    pub lat: f64,
    pub lon: f64,
    /// The sum of the recent views of the cell, each 1 when new and halving every 10
    /// minutes, before aiming caps it at 8.
    pub weight: f64,
    /// A view of the cell arrived in the last `ACTIVE_MS`.
    pub active: bool,
}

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
    /// The places watched now, in the order first requested. At most `MAX_ACTIVE`.
    active: Vec<ActiveView>,
    /// Per source, whether it is a follower whose lead makes no call in this tick.
    alone: [bool; SourceId::COUNT],
    /// Per source, the calls aimed by demand since it last explored.
    since_explore: [usize; SourceId::COUNT],
    /// Per source, the calls of its opening sweep so far. See `opens`.
    opened: [usize; SourceId::COUNT],
}

impl Default for Aim {
    fn default() -> Self {
        Aim {
            polled: std::array::from_fn(|_| vec![NEVER; CELLS]),
            tick: Default::default(),
            followed: [0; SourceId::COUNT],
            views: VecDeque::new(),
            active: Vec::new(),
            alone: [false; SourceId::COUNT],
            since_explore: [0; SourceId::COUNT],
            opened: [0; SourceId::COUNT],
        }
    }
}

impl Aim {
    #[cfg(any(test, feature = "replay"))]
    pub(crate) fn memory(&self) -> usize {
        self.polled.iter().map(|p| p.capacity() * size_of::<i64>()).sum::<usize>()
            + self.views.capacity() * size_of::<(i64, Bbox)>()
            + self.active.capacity() * size_of::<ActiveView>()
    }

    /// Forgets the centres of the last tick.
    pub fn start_tick(&mut self) {
        self.tick.iter_mut().for_each(Vec::clear);
        self.followed = [0; SourceId::COUNT];
    }

    /// Says which followers have a lead that makes no call in this tick: it is switched off,
    /// or it failed and waits. Nothing explores for them then, so every
    /// `ALONE_EXPLORE_EVERY`th of their calls does: demand only goes back to aircraft some
    /// feed already reported.
    pub fn set_alone(&mut self, alone: [bool; SourceId::COUNT]) {
        self.alone = alone;
    }

    /// The centres aimed at so far in this tick.
    pub fn tick_centres(&self, source: SourceId) -> &[(f64, f64)] {
        &self.tick[source.index()]
    }

    /// Records one map request: its boxes for the view weights, and the circle it shows as
    /// an active view. A request without a bbox gets the world box, which is too wide to
    /// count.
    pub fn note_view(&mut self, boxes: &[Bbox], circle: Circle, now_ms: i64) {
        let width: f64 = boxes.iter().map(|b| b[2] - b[0]).sum();
        let height = boxes.iter().map(|b| b[3] - b[1]).fold(0.0, f64::max);
        if boxes.is_empty() || width > MAX_VIEW_DEG || height > MAX_VIEW_DEG {
            return;
        }
        self.views.extend(boxes.iter().map(|&b| (now_ms, b)));
        while self.views.front().is_some_and(|&(at, _)| at < now_ms - VIEW_KEEP_MS) || self.views.len() > MAX_VIEWS {
            self.views.pop_front();
        }
        self.active.retain(|v| v.is_active(now_ms));
        if let Some(view) = self.active.iter_mut().find(|v| v.circle.key() == circle.key()) {
            view.seen_ms = view.seen_ms.max(now_ms);
            return;
        }
        if self.active.len() >= MAX_ACTIVE
            && let Some(oldest) = self.active.iter().enumerate().min_by_key(|(_, v)| v.seen_ms).map(|(i, _)| i)
        {
            self.active.remove(oldest);
        }
        self.active.push(ActiveView { circle, seen_ms: now_ms, lead_polled_ms: NEVER, polled_ms: NEVER });
    }

    /// The places watched now.
    pub fn active_views(&self, now_ms: i64) -> impl Iterator<Item = &ActiveView> {
        self.active.iter().filter(move |v| v.is_active(now_ms))
    }

    /// The `limit` cells with the most view weight, heaviest first.
    pub fn viewed_cells(&self, now_ms: i64, limit: usize) -> Vec<ViewedCell> {
        let (mut weight, mut active) = (vec![0.0; CELLS], vec![false; CELLS]);
        self.each_viewed_cell(now_ms, |cell, w, at| {
            weight[cell] += w;
            active[cell] |= now_ms - at <= ACTIVE_MS;
        });
        let mut cells: Vec<ViewedCell> = (0..CELLS)
            .filter(|&cell| weight[cell] > 0.0)
            .map(|cell| {
                let (lat, lon) = cell_centre(cell);
                ViewedCell { lat, lon, weight: weight[cell], active: active[cell] }
            })
            .collect();
        cells.sort_by(|a, b| b.weight.total_cmp(&a.weight));
        cells.truncate(limit);
        cells
    }

    /// Picks the centre of the next call of `source`. `None` for a world source.
    ///
    /// A call that may serve a watched place goes to the one that is due, if any. Otherwise
    /// a follower reuses its lead's latest centre in this tick. The lead sweeps every seed once
    /// after a start, and its first call in a tick explores. Every other call goes where it covers the most demand, or explores
    /// when there is none.
    pub fn aim(
        &mut self,
        source: SourceId,
        served: impl IntoIterator<Item = ServedFix>,
        now_ms: i64,
    ) -> Option<(f64, f64)> {
        let spec = feeds::spec(source);
        let Coverage::Circles { radius_km } = spec.coverage else { return None };
        let centre = if let Some(view) = self.due_view(source, now_ms) {
            view_centre(&view)
        } else if let Some(centre) = self.follow(source) {
            centre
        } else {
            let views = self.view_factors(now_ms);
            let i = source.index();
            let alone_due = self.alone[i] && self.since_explore[i] + 1 >= ALONE_EXPLORE_EVERY;
            let opens = self.opens(source);
            if opens {
                self.opened[i] += 1;
            }
            if opens || (spec.follows.is_none() && self.tick[i].is_empty()) || alone_due {
                self.since_explore[i] = 0;
                self.explore(source, &views)
            } else {
                self.since_explore[i] += 1;
                let demand = self.demand(source, served, &views, now_ms);
                best(&demand, radius_km).unwrap_or_else(|| self.explore(source, &views))
            }
        };
        self.tick[source.index()].push(centre);
        Some(centre)
    }

    /// Marks the cells and the active views a successful call of `source` covered.
    pub fn note_polled(&mut self, source: SourceId, centre: (f64, f64), now_ms: i64) {
        let spec = feeds::spec(source);
        let Coverage::Circles { radius_km } = spec.coverage else { return };
        let polled = &mut self.polled[source.index()];
        for_each_covered(centre, radius_km, |cell| polled[cell] = polled[cell].max(now_ms));
        for view in self.active.iter_mut().filter(|v| covers(centre, radius_km, &v.circle)) {
            view.polled_ms = view.polled_ms.max(now_ms);
            if spec.follows.is_none() {
                view.lead_polled_ms = view.lead_polled_ms.max(now_ms);
            }
        }
    }

    /// The circle of the watched place that the next call of `source` serves, if this call
    /// may serve one and one is due.
    ///
    /// The lead serves views on every `view_every`th call after its first, and counts only
    /// its own calls, since a follower's fixes rarely become the served fix. A follower
    /// counts any feed's call, so it fills in where nothing called for a while and does not
    /// keep going back where it hears little. Of the views last covered more than `DUE_MS`
    /// ago, the one covered longest ago goes first. With no view due, the call is aimed as
    /// it would be without views.
    fn due_view(&self, source: SourceId, now_ms: i64) -> Option<Circle> {
        let spec = feeds::spec(source);
        let every = spec.view_every;
        if every == 0 || self.tick[source.index()].len() % every != every - 1 {
            return None;
        }
        let lead = spec.follows.is_none();
        self.active_views(now_ms)
            .map(|v| (if lead { v.lead_polled_ms } else { v.polled_ms }, v.circle))
            .filter(|&(at, _)| now_ms.saturating_sub(at) > DUE_MS)
            .min_by_key(|&(at, _)| at)
            .map(|(_, circle)| circle)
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

    /// Whether the next call of `source` belongs to the sweep over every seed that a lead
    /// makes after a start. Nothing is known then, and demand only goes back to aircraft some
    /// feed already reported, so without the sweep the calls stay around the first seeds: a
    /// live snapshot showed no aircraft over Europe for 12 minutes. The sweep is at most one
    /// call per seed, so seeds that fail are left to the exploring call of later ticks.
    fn opens(&self, source: SourceId) -> bool {
        let i = source.index();
        feeds::spec(source).follows.is_none()
            && self.opened[i] < TILES.len()
            && TILES.iter().any(|&(lat, lon)| self.polled[i][cell_of(lat, lon)] == NEVER)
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
        self.each_viewed_cell(now_ms, |cell, weight, _| views[cell] += weight);
        views.iter_mut().for_each(|v| *v = v.min(MAX_VIEW_FACTOR));
        views
    }

    /// Calls `f(cell, weight, at_ms)` for each cell that each recent view's box overlaps.
    fn each_viewed_cell(&self, now_ms: i64, mut f: impl FnMut(usize, f64, i64)) {
        for &(at, b) in self.views.iter().filter(|(at, _)| now_ms - at <= VIEW_KEEP_MS) {
            let weight = 0.5f64.powf((now_ms - at).max(0) as f64 / VIEW_HALF_LIFE_MS);
            let col = |lon: f64| (((lon + 180.0) / CELL_DEG).floor() as i64).clamp(0, COLS as i64 - 1) as usize;
            for row in row_of(b[1])..=row_of(b[3]) {
                for c in col(b[0])..=col(b[2]) {
                    f(row * COLS + c, weight, at);
                }
            }
        }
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

/// Where a call for a watched place is centred: the place's centre to the nearest
/// `VIEW_CENTRE_DEG`. The centre goes to a third party in the request's address and into the
/// tick's log, and the point someone asked for can be where they stand. The call still
/// covers the place: the centre moves 39 km at most, within `COVER_SLACK_KM`.
fn view_centre(view: &Circle) -> (f64, f64) {
    let snap = |v: f64| (v / VIEW_CENTRE_DEG).round() * VIEW_CENTRE_DEG;
    (snap(view.lat).clamp(-90.0, 90.0), snap(view.lon))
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

/// Whether a circle of `radius_km` about `centre` covers `view`: it holds the view's circle,
/// or, for a view wider than the call, is centred on it, to within `COVER_SLACK_KM`.
fn covers(centre: (f64, f64), radius_km: f64, view: &Circle) -> bool {
    let apart_km = distance_m(centre.0, centre.1, view.lat, view.lon) / 1000.0;
    apart_km + view.radius_km.min(radius_km) <= radius_km + COVER_SLACK_KM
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
    const OPENSKY_ONCE: Config = Config {
        opensky_auth: false,
        opensky_every_s: Some(1_000_000_000),
        flyitaly_key: false,
        disabled: [false; SourceId::COUNT],
        adsblol_daily: None,
    };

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
                tele: crate::model::Telemetry::default(),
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
    /// aircraft it hears inside the circle, each 1 s old, and a call takes 1.1 s.
    struct Sim {
        tracker: Tracker,
        cfg: Config,
        planes: Vec<Plane>,
        now: i64,
        calls: Vec<(i64, Call)>,
        /// Places an app requests every 10 s, as `/v2/point` would record them.
        watching: Vec<Circle>,
        next_watch_ms: i64,
    }

    impl Sim {
        fn new(planes: Vec<Plane>, cfg: Config) -> Sim {
            Sim {
                tracker: Tracker::new(),
                cfg,
                planes,
                now: T0,
                calls: Vec::new(),
                watching: Vec::new(),
                next_watch_ms: T0,
            }
        }

        /// Sends the app's requests that are due by now.
        fn requests(&mut self) {
            while self.next_watch_ms <= self.now {
                for &c in &self.watching {
                    self.tracker.note_view(&[box_around((c.lat, c.lon))], c, self.next_watch_ms);
                }
                self.next_watch_ms += 10_000;
            }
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
            self.requests();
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

    fn circle_of(boxes: &[Bbox]) -> Circle {
        Circle::around(boxes).unwrap()
    }

    /// One map request of `boxes`, as a `bbox` route records it.
    fn look(aim: &mut Aim, boxes: &[Bbox], at_ms: i64) {
        aim.note_view(boxes, circle_of(boxes), at_ms);
    }

    /// One `/v2/point` request of `circle`, with a box around its centre for the weights.
    fn watch(aim: &mut Aim, circle: Circle, at_ms: i64) {
        aim.note_view(&[box_around((circle.lat, circle.lon))], circle, at_ms);
    }

    /// Far from each other and from every seed and cell centre.
    const PACIFIC: Circle = Circle { lat: -30.0, lon: -134.0, radius_km: 463.0 };
    const PACIFIC_EAST: Circle = Circle { lat: -30.0, lon: -98.0, radius_km: 463.0 };

    fn at(circle: Circle) -> (f64, f64) {
        (circle.lat, circle.lon)
    }

    /// Aims and answers one call with no traffic. Returns its centre.
    fn call_at(aim: &mut Aim, source: SourceId, now_ms: i64) -> (f64, f64) {
        let centre = aim.aim(source, std::iter::empty(), now_ms).unwrap();
        aim.note_polled(source, centre, now_ms);
        centre
    }

    /// Runs `ticks` ticks and samples, every second of each whole minute, how old the served
    /// fix of the first aircraft at each place is. Returns the ages in seconds per place.
    fn ages(sim: &mut Sim, ticks: usize, places: &[(f64, f64)]) -> Vec<Vec<f64>> {
        let first: Vec<Icao> = places
            .iter()
            .map(|&p| Icao(sim.planes.iter().find(|pl| pl.at == p).expect("a plane there").icao))
            .collect();
        let mut ages = vec![Vec::new(); places.len()];
        // (time, served fix time) of each place after each call.
        let mut log: Vec<(i64, Vec<i64>)> = Vec::new();
        for _ in 0..ticks {
            let start = sim.now;
            let cfg = sim.cfg;
            for source in sim.tracker.claim(sim.now, &cfg) {
                sim.call(source);
                let served =
                    first.iter().map(|&i| sim.tracker.craft(i).and_then(|c| c.served()).map_or(NEVER, |f| f.at_ms));
                log.push((sim.now, served.collect()));
            }
            sim.tracker.sweep(sim.now);
            sim.now = start + MIN;
            sim.requests();
            for t in (start..start + MIN).step_by(1_000) {
                let Some((_, served)) = log.iter().rev().find(|(at, _)| *at <= t) else { continue };
                for (place, &at) in served.iter().enumerate().filter(|(_, at)| **at != NEVER) {
                    ages[place].push((t - at) as f64 / 1000.0);
                }
            }
        }
        ages
    }

    /// NaN for no samples.
    fn quantile(xs: &[f64], q: f64) -> f64 {
        let mut xs = xs.to_vec();
        xs.sort_by(f64::total_cmp);
        xs.get(((xs.len().max(1) - 1) as f64 * q).round() as usize).copied().unwrap_or(f64::NAN)
    }

    #[test]
    fn watched_places_stay_fresh_without_more_calls() {
        // New York and Barcelona, heard by every feed, and Delhi, where FlyItalyADSB hears
        // nothing, so its replies there are empty. OpenSky does not hear Delhi either, so
        // unwatched it is found only when exploring reaches its seed.
        let nyc = Circle { lat: 40.72, lon: -73.98, radius_km: 463.0 };
        let bcn = Circle { lat: 41.4, lon: 2.1, radius_km: 222.2 };
        let del = Circle { lat: 28.56, lon: 77.1, radius_km: 463.0 };
        let places = [at(nyc), at(bcn), at(del)];
        let run = |watching: bool| {
            let mut planes = Vec::new();
            for at in lattice() {
                cluster(&mut planes, 3, at, EVERY_FEED);
            }
            cluster(&mut planes, 30, places[0], EVERY_FEED);
            cluster(&mut planes, 10, places[1], EVERY_FEED);
            cluster(&mut planes, 20, places[2], ADSB_FI_AND_LOL);
            let cfg = Config { flyitaly_key: true, opensky_every_s: Some(120), ..OPENSKY_ONCE };
            let mut sim = Sim::new(planes, cfg);
            ages(&mut sim, 3, &places);
            let from = sim.now;
            if watching {
                sim.watching = vec![nyc, bcn, del];
                sim.next_watch_ms = sim.now;
            }
            let ages = ages(&mut sim, 9, &places);
            (sim, from, ages)
        };
        let (idle, idle_from, idle_ages) = run(false);
        let (busy, busy_from, busy_ages) = run(true);
        for (i, name) in ["New York", "Barcelona", "Delhi"].iter().enumerate() {
            let (a, b) = (&idle_ages[i], &busy_ages[i]);
            println!(
                "{name}: age p50 {:.1} s, p90 {:.1} s, max {:.1} s unwatched; {:.1}, {:.1}, {:.1} watched",
                quantile(a, 0.5),
                quantile(a, 0.9),
                quantile(a, 1.0),
                quantile(b, 0.5),
                quantile(b, 0.9),
                quantile(b, 1.0)
            );
            assert!(quantile(b, 0.5) < 8.0, "{name} p50 {}", quantile(b, 0.5));
            // Delhi's oldest was 18.9 s with 6 FlyItalyADSB calls a tick and is 21.1 s with 5:
            // none of them is aimed at it, but adsb.fi's calls start at other times.
            assert!(quantile(b, 1.0) < 22.0, "{name} max {}", quantile(b, 1.0));
        }
        // Watching moves calls, never adds any: the same calls per feed in every tick, each
        // feed's calls at least its gap apart, and FlyItalyADSB at most 5 a tick.
        let per_tick = |sim: &Sim, from: i64| {
            let mut counts: Vec<[usize; SourceId::COUNT]> = Vec::new();
            for (t, call) in sim.calls.iter().filter(|(t, _)| *t >= from) {
                let tick = ((t - from) / MIN) as usize;
                counts.resize(counts.len().max(tick + 1), [0; SourceId::COUNT]);
                counts[tick][call.source.index()] += 1;
            }
            counts
        };
        let counts = per_tick(&busy, busy_from);
        assert_eq!(counts, per_tick(&idle, idle_from));
        assert!(counts.iter().all(|c| c[SourceId::AdsbFi.index()] == 40 && c[SourceId::FlyItaly.index()] == 5));
        for source in SourceId::ALL {
            let starts: Vec<i64> = busy.calls.iter().filter(|(_, c)| c.source == source).map(|(t, _)| *t).collect();
            assert!(starts.windows(2).all(|w| w[1] - w[0] >= feeds::spec(source).gap_ms), "{source:?}");
        }
        let lol: Vec<i64> = busy.calls.iter().filter(|(_, c)| c.source == SourceId::AdsbLol).map(|(t, _)| *t).collect();
        assert!(lol.windows(2).all(|w| w[1] - w[0] >= 180_000 - feeds::DUE_SLACK_MS), "{lol:?}");
        let fly_at = |p: (f64, f64)| {
            let fly = busy.calls.iter().filter(|(t, c)| *t >= busy_from && c.source == SourceId::FlyItaly);
            fly.filter(|(_, c)| c.centre == Some(p)).count()
        };
        println!(
            "FlyItalyADSB calls aimed at New York {}, Barcelona {}, Delhi {} of {}",
            fly_at(places[0]),
            fly_at(places[1]),
            fly_at(places[2]),
            counts.len() * 5
        );
    }

    #[test]
    fn active_views_collapse_expire_and_stay_bounded() {
        let mut aim = Aim::default();
        for i in 0..3 {
            watch(&mut aim, PACIFIC, T0 + i * 10_000);
        }
        assert_eq!(aim.active.len(), 1, "repeated requests of one place are one view");
        assert_eq!(aim.active[0].seen_ms, T0 + 20_000);
        // A request 0.004° away is the same place; another radius is another view.
        watch(&mut aim, Circle { lat: -30.004, ..PACIFIC }, T0 + 20_000);
        watch(&mut aim, Circle { radius_km: 222.0, ..PACIFIC }, T0 + 20_000);
        assert_eq!(aim.active.len(), 2);
        // A view ends 30 s after its last request.
        assert_eq!(aim.active_views(T0 + 50_000).count(), 2);
        assert_eq!(aim.active_views(T0 + 50_001).count(), 0);
        // Many places at once: the table keeps the 256 requested last.
        for i in 0..300 {
            let lat = -60.0 + 0.4 * i as f64;
            watch(&mut aim, Circle { lat, ..PACIFIC }, T0 + 30_000 + i);
        }
        assert_eq!(aim.active.len(), MAX_ACTIVE);
        assert_eq!(aim.active.iter().map(|v| v.seen_ms).min(), Some(T0 + 30_000 + 44));
        // A wide box becomes the circle that reaches its corners.
        let c = circle_of(&[[170.0, -10.0, 180.0, 10.0], [-180.0, -10.0, -170.0, 10.0]]);
        assert_eq!((c.lat, c.lon), (0.0, -180.0));
        assert!((c.radius_km - 1_568.0).abs() < 5.0, "{}", c.radius_km);
    }

    #[test]
    fn viewed_cells_list_the_heaviest_first_and_which_are_watched_now() {
        let mut aim = Aim::default();
        // One view of the cell centred on 1° N 1° E, then two of the one on 11° N 11° E.
        look(&mut aim, &[[0.5, 0.5, 1.5, 1.5]], T0);
        look(&mut aim, &[[10.5, 10.5, 11.5, 11.5]], T0 + 5 * MIN);
        look(&mut aim, &[[10.5, 10.5, 11.5, 11.5]], T0 + 10 * MIN);
        let cells = aim.viewed_cells(T0 + 10 * MIN + 1_000, 10);
        assert_eq!(cells.len(), 2);
        assert_eq!((cells[0].lat, cells[0].lon, cells[0].active), (11.0, 11.0, true));
        assert!((cells[0].weight - 1.705).abs() < 0.001, "{}", cells[0].weight);
        assert_eq!((cells[1].lat, cells[1].lon, cells[1].active), (1.0, 1.0, false));
        assert!((cells[1].weight - 0.499).abs() < 0.001, "{}", cells[1].weight);
        assert_eq!(aim.viewed_cells(T0 + 10 * MIN, 1).len(), 1);
    }

    #[test]
    fn a_watched_place_gets_a_reserved_lead_call_whenever_it_is_due() {
        let mut aim = Aim::default();
        let mut hits = Vec::new();
        for tick in 0..3 {
            aim.start_tick();
            for k in 0..40 {
                let now = T0 + tick * MIN + k * 1_250;
                // The app asks every 10 s, and stops after the second tick.
                if tick < 2 && k % 9 == 0 {
                    watch(&mut aim, PACIFIC, now);
                }
                if call_at(&mut aim, SourceId::AdsbFi, now) == at(PACIFIC) {
                    hits.push((tick, k));
                }
            }
        }
        // The first call of a tick explores. Then every other call may serve the view, and
        // does once its last call is more than 10 s old. The view ends 30 s after the last
        // request, at 105 s.
        let want = [(0, 1), (0, 11), (0, 21), (0, 31), (1, 1), (1, 11), (1, 21), (1, 31), (2, 1), (2, 11)];
        assert_eq!(hits, want);
    }

    /// The point of a request can be where someone stands, and a call's centre goes to the
    /// feed in the request's address and into the tick's log.
    #[test]
    fn a_call_for_a_watched_place_is_not_centred_on_the_point_requested() {
        let munich = Circle { lat: 48.137154, lon: 11.576124, radius_km: 37.0 };
        for source in [SourceId::AdsbFi, SourceId::AdsbLol, SourceId::FlyItaly] {
            let mut aim = Aim::default();
            aim.start_tick();
            watch(&mut aim, munich, T0);
            let centres: Vec<(f64, f64)> = (0..4).map(|k| call_at(&mut aim, source, T0 + k * 1_100)).collect();
            assert!(centres.contains(&(48.0, 11.5)), "{source:?}: {centres:?}");
            assert!(centres.iter().all(|c| great_circle_km(*c, at(munich)) > 10.0), "{source:?}: {centres:?}");
            // The call covers the place all the same: it is not due again at once.
            let view = aim.active_views(T0 + 5_000).next().unwrap();
            assert!(view.polled_ms > T0 - 1, "{source:?}");
        }
        // The widest view a call can serve is still covered from the nearest half degree.
        let wide = Circle { lat: 48.24, lon: 11.74, radius_km: 463.0 };
        assert!(covers(view_centre(&wide), 463.0, &wide));
        assert_eq!(view_centre(&Circle { lat: 89.9, lon: -179.9, radius_km: 10.0 }), (90.0, -180.0));
    }

    #[test]
    fn the_watched_place_covered_longest_ago_goes_first() {
        let mut aim = Aim::default();
        aim.start_tick();
        let mut order = Vec::new();
        for k in 0..16 {
            let now = T0 + k * 1_100;
            if k == 0 {
                watch(&mut aim, PACIFIC, now);
                watch(&mut aim, PACIFIC_EAST, now);
            }
            match call_at(&mut aim, SourceId::AdsbFi, now) {
                c if c == at(PACIFIC) => order.push((k, "west")),
                c if c == at(PACIFIC_EAST) => order.push((k, "east")),
                _ => {}
            }
        }
        assert_eq!(order, [(1, "west"), (3, "east"), (11, "west"), (13, "east")]);
    }

    #[test]
    fn flyitaly_serves_due_views_first_and_never_stands_in_for_the_lead() {
        let mut aim = Aim::default();
        watch(&mut aim, PACIFIC, T0);
        aim.start_tick();
        let explored = call_at(&mut aim, SourceId::AdsbFi, T0);
        assert_ne!(explored, at(PACIFIC));
        // FlyItalyADSB goes to the due view instead of following adsb.fi.
        assert_eq!(call_at(&mut aim, SourceId::FlyItaly, T0 + 500), at(PACIFIC));
        // adsb.fi's reserved call goes there too: FlyItalyADSB's fixes would rarely be served.
        assert_eq!(call_at(&mut aim, SourceId::AdsbFi, T0 + 1_100), at(PACIFIC));
        // With no view due, FlyItalyADSB follows adsb.fi as before.
        let lead = call_at(&mut aim, SourceId::AdsbFi, T0 + 2_200);
        assert_eq!(call_at(&mut aim, SourceId::FlyItaly, T0 + 2_700), lead);
        // When adsb.fi has not covered the view for 10 s, FlyItalyADSB fills in, once.
        let later = T0 + 12_000;
        watch(&mut aim, PACIFIC, later);
        assert_eq!(call_at(&mut aim, SourceId::FlyItaly, later), at(PACIFIC));
        assert_ne!(call_at(&mut aim, SourceId::FlyItaly, later + 2_000), at(PACIFIC));
    }

    #[test]
    fn a_call_covers_a_view_it_holds_to_within_50_km() {
        let nyc = Circle { lat: 40.72, lon: -73.98, radius_km: 463.0 };
        assert!(covers(at(nyc), 463.0, &nyc));
        // The nearest cell centre is 88 km off, so a demand call there does not cover it.
        assert!(!covers((41.0, -73.0), 463.0, &nyc));
        // FlyItalyADSB's 500 km circle holds it from 80 km away, but not from 88 km.
        assert!(covers((41.0, -73.1), 500.0, &nyc));
        assert!(!covers((41.0, -73.0), 500.0, &nyc));
        // A 120 nm view is held by any 463 km circle centred within about 290 km.
        let bcn = Circle { lat: 41.4, lon: 2.1, radius_km: 222.2 };
        assert!(covers((41.0, 3.0), 463.0, &bcn));
        assert!(!covers((43.0, 5.0), 463.0, &bcn));
        // A view wider than any call is covered by a call centred on it.
        let wide = Circle { radius_km: 1_500.0, ..nyc };
        assert!(covers((41.0, -74.0), 463.0, &wide));
        assert!(!covers((41.0, -73.0), 463.0, &wide));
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
            sim.tracker.note_view(&[box_around(viewed)], circle_of(&[box_around(viewed)]), sim.now);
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
                    sim.tracker.note_view(&[box_around(unknown)], circle_of(&[box_around(unknown)]), sim.now);
                }
                sim.tick();
            }
            assert_eq!(!sim.visits(SourceId::AdsbFi, unknown, from).is_empty(), view, "view {view}");
        }
    }

    #[test]
    fn views_wider_than_30_degrees_and_old_views_do_not_count() {
        let mut aim = Aim::default();
        look(&mut aim, &[[-180.0, -90.0, 180.0, 90.0]], T0);
        look(&mut aim, &[[170.0, 0.0, 180.0, 10.0], [-180.0, 0.0, -159.0, 10.0]], T0);
        look(&mut aim, &[[0.0, 0.0, 10.0, 31.0]], T0);
        assert!(aim.view_factors(T0).iter().all(|&v| v == 0.0));
        assert_eq!(aim.active_views(T0).count(), 0, "too wide to be watched");
        look(&mut aim, &[[170.0, 0.0, 180.0, 1.0], [-180.0, 0.0, -179.0, 1.0]], T0);
        let views = aim.view_factors(T0 + 10 * MIN);
        assert_eq!(views[cell_of(0.5, 179.0)], 0.5);
        assert_eq!(views[cell_of(0.5, -179.5)], 0.5);
        assert_eq!(views.iter().filter(|&&v| v > 0.0).count(), 6);
        assert!(aim.view_factors(T0 + 31 * MIN).iter().all(|&v| v == 0.0));
        for i in 0..2_500 {
            look(&mut aim, &[box_around((0.0, 0.0))], T0 + i);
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
    fn with_no_world_feed_the_first_tick_after_a_start_visits_every_seed() {
        // Traffic at every seed, most of it at the first, which would otherwise keep the calls.
        let mut planes = Vec::new();
        for (i, at) in TILES.into_iter().enumerate() {
            cluster(&mut planes, if i < 4 { 300 } else { 3 }, at, EVERY_FEED);
        }
        let (off, _) = feeds::disabled_feeds("OpenSky");
        let mut sim = Sim::new(planes, Config { disabled: off, ..OPENSKY_ONCE });
        sim.tick();
        for seed in TILES {
            assert!(!sim.visits(SourceId::AdsbFi, seed, T0).is_empty(), "{seed:?} not visited in the first tick");
        }
        // The sweep happens once. Later ticks go back to demand, with one call exploring.
        let second = sim.now;
        sim.tick();
        let busy = TILES[..4].iter().map(|&at| sim.visits(SourceId::AdsbFi, at, second).len()).sum::<usize>();
        assert!(busy > 4, "the busy places got {busy} calls in the second tick");
    }

    #[test]
    #[ignore = "measurement: reads a snapshot of live positions named by PLANES"]
    fn measure_the_ramp_after_a_start() {
        let text = std::fs::read_to_string(std::env::var("PLANES").unwrap()).unwrap();
        let mut planes = Vec::new();
        for line in text.lines() {
            let (lat, lon) = line.split_once('\t').unwrap();
            cluster(&mut planes, 1, (lat.parse().unwrap(), lon.parse().unwrap()), ADSB_FI_AND_LOL);
        }
        let europe = |p: &Plane| (35.0..60.0).contains(&p.at.0) && (-10.0..30.0).contains(&p.at.1);
        let (all, eu) = (planes.len(), planes.iter().filter(|p| europe(p)).count());
        let (off, _) = feeds::disabled_feeds("OpenSky");
        let mut sim = Sim::new(planes, Config { disabled: off, ..OPENSKY_ONCE });
        let mut heard = std::collections::HashSet::new();
        let mut from = 0;
        for minute in 1..=20 {
            sim.tick();
            for (_, c) in &sim.calls[from..] {
                let Some(centre) = c.centre else { continue };
                for p in &sim.planes {
                    if p.heard_by.contains(&c.source) && great_circle_km(centre, p.at) <= radius_km(c.source) {
                        heard.insert(p.icao);
                    }
                }
            }
            from = sim.calls.len();
            let e = sim.planes.iter().filter(|p| europe(p) && heard.contains(&p.icao)).count();
            println!("minute {minute:2}: world {:3}%  Europe {:3}%", heard.len() * 100 / all, e * 100 / eu.max(1));
        }
    }

    #[test]
    fn with_adsb_fi_and_opensky_switched_off_the_other_feeds_still_find_every_seed() {
        // Traffic at every seed and nothing known at the start: no world call tells where it is.
        let mut planes = Vec::new();
        for at in TILES {
            cluster(&mut planes, 3, at, EVERY_FEED);
        }
        let (off, unknown) = feeds::disabled_feeds("adsb.fi, OpenSky");
        assert!(unknown.is_empty());
        // adsb.lol with a feeder's 7,200 requests a day, and no FlyItalyADSB key.
        let cfg = Config { disabled: off, adsblol_daily: Some(7_200), ..OPENSKY_ONCE };
        let mut sim = Sim::new(planes, cfg);
        for _ in 0..60 {
            sim.tick();
        }
        let count = |source| sim.calls.iter().filter(|(_, c)| c.source == source).count();
        assert_eq!((count(SourceId::OpenSky), count(SourceId::AdsbFi), count(SourceId::FlyItaly)), (0, 0, 0));
        assert_eq!(count(SourceId::AdsbLol), 240, "4 calls a tick");
        for seed in TILES {
            assert!(!sim.visits(SourceId::AdsbLol, seed, T0).is_empty(), "{seed:?} not visited");
        }
        // Most calls still go where demand is: one in five explores.
        let explored = sim.calls.windows(2).filter(|w| w[0].1.centre != w[1].1.centre).count();
        assert!(explored > 100, "{explored}");
        let starts: Vec<i64> = sim.calls.iter().map(|(t, _)| *t).collect();
        assert!(starts.windows(2).all(|w| w[1] - w[0] >= 1_000), "adsb.lol's calls are 1 s apart");

        // The same traffic with the switch unset: adsb.fi leads as before and nothing explores
        // for adsb.lol.
        let mut planes = Vec::new();
        cluster(&mut planes, 3, TILES[0], EVERY_FEED);
        let mut sim = Sim::new(planes, OPENSKY_ONCE);
        sim.tick();
        let count = |source| sim.calls.iter().filter(|(_, c)| c.source == source).count();
        assert_eq!((count(SourceId::OpenSky), count(SourceId::AdsbFi), count(SourceId::AdsbLol)), (1, 40, 1));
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
        assert_eq!(followed, 6, "adsb.lol's call and FlyItalyADSB's five");

        // adsb.fi fails and backs off for an hour. The followers aim by their own demand: each
        // call goes to a different place with traffic. Every fifth explores a seed instead, as
        // when adsb.fi is switched off, since nothing else finds traffic no feed has reported.
        sim.tracker.sched.sources[SourceId::AdsbFi.index()].next_due_ms = T0 + 60 * MIN;
        let before = sim.calls.len();
        for _ in 0..3 {
            sim.tick();
        }
        let alone = &sim.calls[before..];
        let count = |source| alone.iter().filter(|(_, c)| c.source == source).count();
        assert_eq!((count(SourceId::AdsbFi), count(SourceId::AdsbLol), count(SourceId::FlyItaly)), (0, 1, 15));
        let mut places = lattice();
        places.push(busiest);
        for tick in alone.chunk_by(|(a, _), (b, _)| (a - T0) / MIN == (b - T0) / MIN) {
            let centres: Vec<(f64, f64)> = tick.iter().map(|(_, c)| c.centre.unwrap()).collect();
            assert!(centres.iter().enumerate().all(|(i, c)| !centres[..i].contains(c)), "{centres:?}");
            for (_, call) in tick {
                let c = call.centre.unwrap();
                let by_demand = places.iter().any(|&p| great_circle_km(c, p) <= radius_km(call.source));
                assert!(by_demand || TILES.contains(&c), "{c:?}");
            }
        }
        let explored: Vec<(f64, f64)> =
            alone.iter().filter_map(|(_, c)| c.centre).filter(|c| TILES.contains(c)).collect();
        assert_eq!(explored.len(), 3, "one FlyItalyADSB call in five: {explored:?}");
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
        t.ingest(planes.iter().map(|p| p.fix(SourceId::OpenSky, T0 - 30_000)), T0);
        t.settle(T0);
        // The most views kept, each as wide as counts.
        for _ in 0..2_000 {
            let (lat, lon) = (unit() * 120.0 - 60.0, unit() * 300.0 - 150.0);
            let b = [[lon - 15.0, lat - 15.0, lon + 15.0, lat + 15.0]];
            t.note_view(&b, circle_of(&b), T0);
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
