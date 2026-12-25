//! Flown tracks, cut into segments. `changed`, `simplify` and `off_line` are ported from
//! `collector/src/index.ts`. Unlike there, both also keep take-offs and landings, and
//! `simplify` keeps the altitude profile.

use serde::ser::{Serialize, SerializeTuple, Serializer};

use crate::model::Fix;

const KEEP_EVERY_MS: i64 = 60_000;
const TURN_DEG: f32 = 5.0;
const CLIMB_FT: i32 = 300;
const SPEED_KT: f32 = 15.0;
/// Douglas-Peucker tolerance in degrees, about 200 m.
const SIMPLIFY_DEG: f64 = 0.002;
/// Douglas-Peucker tolerance in feet, off a steady climb or descent. The same step as
/// `CLIMB_FT`, so a closed segment keeps the altitude about as finely as the open one did.
const SIMPLIFY_FT: f64 = CLIMB_FT as f64;
/// The longest step `simplify` leaves between two points where there were points between.
/// The apps draw a step of over 10 minutes (`flight::GAP_MS`) as a silence, so a stretch
/// flown straight and level, which the tolerances alone would store as its two ends, keeps
/// a point at least this often. Half the gap, since a kept point can be a minute off.
const SIMPLIFY_EVERY_MS: i64 = 5 * 60_000;
/// A segment is closed once it spans this long.
pub const SEGMENT_MAX_MS: i64 = 30 * 60_000;

/// `[t_ms, lat, lon, alt_ft, gs_kt, track]`, as in the collector.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Point {
    pub t_ms: i64,
    pub lat: f64,
    pub lon: f64,
    pub alt_ft: i32,
    pub gs_kt: f32,
    pub track: f32,
}

impl Point {
    pub fn from_fix(f: &Fix) -> Point {
        Point {
            t_ms: f.at_ms,
            lat: f.lat,
            lon: f.lon,
            alt_ft: if f.ground { 0 } else { f.alt_ft.unwrap_or(0) },
            gs_kt: f.gs_kt.unwrap_or(0.0),
            track: f.track_deg.unwrap_or(0.0),
        }
    }

    /// `from_fix` stores 0 ft for a fix on the ground.
    fn on_ground(&self) -> bool {
        self.alt_ft == 0
    }
}

fn round(v: f64, places: i32) -> f64 {
    let k = 10f64.powi(places);
    (v * k).round() / k
}

impl Serialize for Point {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut t = s.serialize_tuple(6)?;
        t.serialize_element(&self.t_ms)?;
        t.serialize_element(&round(self.lat, 5))?;
        t.serialize_element(&round(self.lon, 5))?;
        t.serialize_element(&self.alt_ft)?;
        t.serialize_element(&round(f64::from(self.gs_kt), 1))?;
        t.serialize_element(&round(f64::from(self.track), 1))?;
        t.end()
    }
}

/// Whether `b` is worth keeping after `a`, the last kept point.
pub fn changed(a: &Point, b: &Point) -> bool {
    let turn = ((b.track - a.track + 540.0).rem_euclid(360.0) - 180.0).abs();
    b.t_ms - a.t_ms >= KEEP_EVERY_MS
        || turn >= TURN_DEG
        || (b.alt_ft - a.alt_ft).abs() >= CLIMB_FT
        || (b.gs_kt - a.gs_kt).abs() >= SPEED_KT
        || a.on_ground() != b.on_ground()
}

/// Simplifies a track. Always keeps both endpoints, and the points either side of each
/// take-off and landing, so the stored track still says when they happened.
pub fn simplify(points: &[Point]) -> Vec<Point> {
    let mut out = Vec::with_capacity(points.len());
    for run in points.chunk_by(|a, b| a.on_ground() == b.on_ground()) {
        out.extend(douglas_peucker(run));
    }
    out
}

/// Douglas-Peucker on lat/lon degrees and on altitude over time. Always keeps both
/// endpoints.
fn douglas_peucker(points: &[Point]) -> Vec<Point> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let (a, b) = (&points[0], &points[points.len() - 1]);
    let (mut worst, mut at) = (0.0, 0);
    for (i, p) in points.iter().enumerate().take(points.len() - 1).skip(1) {
        let d = (off_line(p, a, b) / SIMPLIFY_DEG).max(off_climb(p, a, b) / SIMPLIFY_FT);
        if d > worst {
            (worst, at) = (d, i);
        }
    }
    if worst < 1.0 {
        if b.t_ms - a.t_ms <= SIMPLIFY_EVERY_MS {
            return vec![*a, *b];
        }
        // Nothing stands out, but the step is long: keep the point nearest the middle in time.
        let mid = a.t_ms + (b.t_ms - a.t_ms) / 2;
        at = (1..points.len() - 1).min_by_key(|&i| (points[i].t_ms - mid).abs()).expect("three points or more");
    }
    let mut left = douglas_peucker(&points[..=at]);
    left.pop();
    left.extend(douglas_peucker(&points[at..]));
    left
}

/// Distance in degrees from `p` to the line through `a` and `b`.
fn off_line(p: &Point, a: &Point, b: &Point) -> f64 {
    let (dx, dy) = (b.lon - a.lon, b.lat - a.lat);
    let len = dx.hypot(dy);
    if len == 0.0 {
        return (p.lon - a.lon).hypot(p.lat - a.lat);
    }
    (dy * p.lon - dx * p.lat + b.lon * a.lat - b.lat * a.lon).abs() / len
}

/// Feet between `p`'s altitude and the altitude at `p`'s time on a steady climb or descent
/// from `a` to `b`.
fn off_climb(p: &Point, a: &Point, b: &Point) -> f64 {
    let along = (p.t_ms - a.t_ms) as f64 / (b.t_ms - a.t_ms) as f64;
    let line = f64::from(a.alt_ft) + along * f64::from(b.alt_ft - a.alt_ft);
    (f64::from(p.alt_ft) - line).abs()
}

#[derive(Clone, PartialEq, Debug)]
pub struct ClosedSegment {
    pub started_ms: i64,
    pub ended_ms: i64,
    pub points: Vec<Point>,
}

impl ClosedSegment {
    pub fn points_json(&self) -> String {
        serde_json::to_string(&self.points).expect("points serialize")
    }
}

/// The open segment of one aircraft.
#[derive(Clone, PartialEq, Debug)]
pub struct Segment {
    pub started_ms: i64,
    /// Points kept by `changed`.
    kept: Vec<Point>,
    /// The latest point when `changed` dropped it, so the segment still ends where the
    /// aircraft was last seen.
    tail: Option<Point>,
}

impl Segment {
    pub fn start(p: Point) -> Segment {
        Segment { started_ms: p.t_ms, kept: vec![p], tail: None }
    }

    pub fn last(&self) -> &Point {
        self.tail.as_ref().unwrap_or_else(|| self.kept.last().expect("a segment has a point"))
    }

    /// Adds a point. When the point takes the segment to `SEGMENT_MAX_MS`, the segment
    /// closes on that point and a new one starts from it.
    pub fn push(&mut self, p: Point) -> Option<ClosedSegment> {
        if p.t_ms <= self.last().t_ms {
            return None;
        }
        if p.t_ms - self.started_ms >= SEGMENT_MAX_MS {
            let mut full = std::mem::replace(self, Segment::start(p));
            full.tail = Some(p);
            return full.close();
        }
        let last_kept = self.kept.last().expect("a segment has a point");
        if changed(last_kept, &p) {
            self.kept.push(p);
            self.tail = None;
        } else {
            self.tail = Some(p);
        }
        None
    }

    /// The points as stored so far, the tail included.
    pub fn points(&self) -> Vec<Point> {
        let mut pts = self.kept.clone();
        pts.extend(self.tail);
        pts
    }

    /// Simplifies the points. Returns `None` for a segment of fewer than 2 points.
    pub fn close(self) -> Option<ClosedSegment> {
        let points = simplify(&self.points());
        if points.len() < 2 {
            return None;
        }
        Some(ClosedSegment { started_ms: self.started_ms, ended_ms: points[points.len() - 1].t_ms, points })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_800_000_000_000;

    fn pt(t_s: i64, lat: f64, lon: f64) -> Point {
        Point { t_ms: T0 + t_s * 1000, lat, lon, alt_ft: 35_000, gs_kt: 450.0, track: 90.0 }
    }

    #[test]
    fn straight_and_level_keeps_one_point_a_minute() {
        let mut seg = Segment::start(pt(0, 50.0, 8.0));
        for i in 1..=119 {
            assert_eq!(seg.push(pt(i * 5, 50.0, 8.0 + i as f64 * 0.001)), None);
        }
        let kept: Vec<i64> = seg.kept.iter().map(|p| (p.t_ms - T0) / 1000).collect();
        assert_eq!(kept, [0, 60, 120, 180, 240, 300, 360, 420, 480, 540]);
        assert_eq!(seg.points().last().unwrap().t_ms, T0 + 595_000);
    }

    #[test]
    fn turns_climbs_speed_changes_take_offs_and_landings_are_kept() {
        let a = pt(0, 50.0, 8.0);
        assert!(!changed(&a, &Point { track: 94.0, ..pt(5, 50.0, 8.0) }));
        assert!(changed(&a, &Point { track: 95.0, ..pt(5, 50.0, 8.0) }));
        assert!(changed(&Point { track: 358.0, ..a }, &Point { track: 3.0, ..a }));
        assert!(changed(&a, &Point { alt_ft: 34_700, ..pt(5, 50.0, 8.0) }));
        assert!(changed(&a, &Point { gs_kt: 435.0, ..pt(5, 50.0, 8.0) }));
        let (rolling, lifted) = (Point { alt_ft: 0, ..a }, Point { alt_ft: 100, ..pt(5, 50.0, 8.0) });
        assert!(!changed(&lifted, &Point { alt_ft: 200, ..pt(10, 50.0, 8.0) }));
        assert!(changed(&rolling, &lifted));
        assert!(changed(&lifted, &Point { t_ms: lifted.t_ms + 5_000, ..rolling }));
    }

    /// A take-off on a straight course, one point a minute: on the ground until 120 s, then
    /// 2,000 ft a minute up to 30,000 ft at 1,020 s, then level until 1,740 s.
    fn climb_out() -> Vec<Point> {
        (0..=29)
            .map(|i| Point {
                alt_ft: (2_000 * (i as i32 - 2)).clamp(0, 30_000),
                ..pt(i * 60, 50.0, 8.0 + i as f64 * 0.05)
            })
            .collect()
    }

    fn seconds(points: &[Point]) -> Vec<i64> {
        points.iter().map(|p| (p.t_ms - T0) / 1000).collect()
    }

    #[test]
    fn simplify_keeps_take_off_landing_and_the_top_of_climb() {
        // The ground run, the take-off, the top of the climb at 1,020 s, and between them a
        // point every five minutes or less.
        assert_eq!(seconds(&simplify(&climb_out())), [0, 120, 180, 360, 600, 780, 1020, 1200, 1380, 1560, 1740]);
        let landing: Vec<Point> =
            climb_out().iter().rev().map(|p| Point { t_ms: 2 * T0 + 1_740_000 - p.t_ms, ..*p }).collect();
        assert_eq!(seconds(&simplify(&landing)), [0, 180, 360, 540, 720, 900, 1140, 1320, 1560, 1620, 1740]);
    }

    /// The apps draw over 10 minutes between two points as a silence, so a straight and level
    /// stretch that was heard all along must not be stored as two points far apart.
    #[test]
    fn simplify_leaves_no_long_step_where_the_aircraft_was_heard() {
        let cruise: Vec<Point> = (0..=30).map(|i| pt(i * 60, 50.0, 8.0 + i as f64 * 0.1)).collect();
        let out = simplify(&cruise);
        let widest = out.windows(2).map(|w| w[1].t_ms - w[0].t_ms).max().unwrap();
        assert!(widest <= SIMPLIFY_EVERY_MS, "widest step {} s in {:?}", widest / 1000, seconds(&out));
        assert!(out.len() <= 9, "{:?}", seconds(&out));

        // A real silence stays one step: nothing is made up inside it.
        let mut heard = cruise[..=5].to_vec();
        heard.extend_from_slice(&cruise[25..]);
        assert_eq!(seconds(&simplify(&heard)), [0, 300, 1500, 1800]);
    }

    #[test]
    fn simplify_drops_altitude_within_300_ft_of_a_steady_climb() {
        let bump = |ft| [pt(0, 50.0, 8.0), Point { alt_ft: 35_000 + ft, ..pt(60, 50.0, 8.01) }, pt(120, 50.0, 8.02)];
        assert_eq!(simplify(&bump(299)).len(), 2);
        assert_eq!(simplify(&bump(300)).len(), 3);
    }

    #[test]
    fn simplify_keeps_the_endpoints_and_the_corner() {
        let mut points: Vec<Point> = (0..=10).map(|i| pt(i * 60, 50.0, 8.0 + i as f64 * 0.01)).collect();
        points.extend((1..=10).map(|i| pt(600 + i * 60, 50.0 + i as f64 * 0.01, 8.1)));
        let out = simplify(&points);
        assert_eq!(out, [points[0], points[5], points[10], points[15], points[20]]);

        let wiggle: Vec<Point> =
            (0..=20).map(|i| pt(i * 60, 50.0 + (i % 2) as f64 * 0.0005, 8.0 + i as f64 * 0.01)).collect();
        let out = simplify(&wiggle);
        assert_eq!(out, [wiggle[0], wiggle[5], wiggle[10], wiggle[15], wiggle[20]]);
    }

    #[test]
    fn closing_simplifies_and_drops_single_points() {
        assert_eq!(Segment::start(pt(0, 50.0, 8.0)).close(), None);
        let mut seg = Segment::start(pt(0, 50.0, 8.0));
        seg.push(pt(5, 50.0, 8.001));
        seg.push(pt(10, 50.0, 8.002));
        let closed = seg.close().unwrap();
        assert_eq!(closed.points, [pt(0, 50.0, 8.0), pt(10, 50.0, 8.002)]);
        assert_eq!((closed.started_ms, closed.ended_ms), (T0, T0 + 10_000));
        assert_eq!(
            closed.points_json(),
            "[[1800000000000,50.0,8.0,35000,450.0,90.0],[1800000010000,50.0,8.002,35000,450.0,90.0]]"
        );
    }

    #[test]
    fn a_segment_closes_after_30_minutes_and_the_next_starts_where_it_ended() {
        let mut seg = Segment::start(pt(0, 50.0, 8.0));
        let mut closed = Vec::new();
        for i in 1..=200 {
            closed.extend(seg.push(pt(i * 10, 50.0 + (i / 20) as f64 * 0.01, 8.0 + i as f64 * 0.001)));
        }
        assert_eq!(closed.len(), 1);
        let c = &closed[0];
        assert_eq!(c.started_ms, T0);
        assert_eq!(c.ended_ms, T0 + 1_800_000);
        assert_eq!(c.points.first().unwrap().t_ms, T0);
        assert_eq!(seg.started_ms, T0 + 1_800_000);
        assert_eq!(seg.kept[0], *c.points.last().unwrap());
    }

    #[test]
    fn older_points_are_ignored() {
        let mut seg = Segment::start(pt(10, 50.0, 8.0));
        assert_eq!(seg.push(pt(10, 51.0, 8.0)), None);
        assert_eq!(seg.push(pt(5, 51.0, 8.0)), None);
        assert_eq!(seg.points(), [pt(10, 50.0, 8.0)]);
    }
}
