//! HTTP routes, parameter parsing and response bodies. Pure, so the 400 paths and the
//! row shapes are tested natively. Storage rows come in from the shell.

use serde::Serialize;
use serde_json::{Value, json};

use crate::feeds;
use crate::fuse;
use crate::model::{Fix, Icao, SourceId};
use crate::motion::Motion;
use crate::tracker::{Craft, SourceHourRow, StayRow, Tracker};

/// `[minLon, minLat, maxLon, maxLat]`.
pub type Bbox = [f64; 4];

const DAY_MS: i64 = 24 * 3_600_000;
const MAX_HISTORY_MS: i64 = 7 * DAY_MS;
const WORLD: Bbox = [-180.0, -90.0, 180.0, 90.0];
/// How long a served fix stays listed: one OpenSky cycle with an account (120 s), plus the
/// age its fixes already have when polled, plus cron jitter. Fusion itself only compares
/// fixes younger than `fuse::MAX_AGE_MS`.
pub const LIVE_MAX_AGE_MS: i64 = 180_000;

#[derive(Clone, PartialEq, Debug)]
pub enum Route {
    Health,
    Tick,
    Aircraft { boxes: Vec<Bbox> },
    Stationary { boxes: Vec<Bbox> },
    One { icao: Icao },
    History { icao: Icao, from_ms: i64, to_ms: i64 },
    Sources,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ApiError {
    pub status: u16,
    pub message: String,
}

fn bad(message: impl Into<String>) -> ApiError {
    ApiError { status: 400, message: message.into() }
}

pub fn route(method: &str, path: &str, query: &[(String, String)], now_ms: i64) -> Result<Route, ApiError> {
    let param = |name: &str| query.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
    let parts: Vec<&str> = path.trim_end_matches('/').split('/').skip(1).collect();
    let route = match parts.as_slice() {
        ["tick"] => return Ok(Route::Tick),
        ["health"] => Route::Health,
        ["v1", "aircraft"] => Route::Aircraft { boxes: parse_bbox(param("bbox"))? },
        ["v1", "stationary"] => Route::Stationary { boxes: parse_bbox(param("bbox"))? },
        ["v1", "aircraft", icao] => Route::One { icao: parse_icao(icao)? },
        ["v1", "aircraft", icao, "history"] => {
            let icao = parse_icao(icao)?;
            let to_ms = parse_ms("to", param("to"))?.unwrap_or(now_ms);
            let from_ms = parse_ms("from", param("from"))?.unwrap_or(to_ms - DAY_MS);
            if from_ms > to_ms {
                return Err(bad("from must not be after to"));
            }
            if to_ms - from_ms > MAX_HISTORY_MS {
                return Err(bad("from and to must be at most 7 days apart"));
            }
            Route::History { icao, from_ms, to_ms }
        }
        ["v1", "sources"] => Route::Sources,
        _ => return Err(ApiError { status: 404, message: "not found".into() }),
    };
    if method != "GET" {
        return Err(ApiError { status: 405, message: "use GET".into() });
    }
    Ok(route)
}

fn parse_icao(s: &str) -> Result<Icao, ApiError> {
    Icao::parse(s).ok_or_else(|| bad("icao must be 6 hex digits, e.g. 4ca7b5"))
}

fn parse_ms(name: &str, v: Option<&str>) -> Result<Option<i64>, ApiError> {
    let Some(v) = v else { return Ok(None) };
    match v.parse::<i64>() {
        Ok(ms) if ms >= 0 => Ok(Some(ms)),
        _ => Err(bad(format!("{name} must be a unix time in milliseconds"))),
    }
}

/// Splits a box that crosses the antimeridian (`minLon > maxLon`) in two. No bbox means
/// the whole world.
pub fn parse_bbox(v: Option<&str>) -> Result<Vec<Bbox>, ApiError> {
    let Some(v) = v else { return Ok(vec![WORLD]) };
    let b: Vec<f64> =
        v.split(',').map(|s| s.trim().parse::<f64>().ok().filter(|x| x.is_finite()).unwrap_or(f64::NAN)).collect();
    if b.len() != 4 || b.iter().any(|x| x.is_nan()) {
        return Err(bad("bbox must be four numbers: minLon,minLat,maxLon,maxLat"));
    }
    let (min_lon, min_lat, max_lon, max_lat) = (b[0], b[1], b[2], b[3]);
    if min_lon.abs() > 180.0 || max_lon.abs() > 180.0 || min_lat.abs() > 90.0 || max_lat.abs() > 90.0 {
        return Err(bad("bbox longitudes must be within ±180 and latitudes within ±90"));
    }
    if min_lat > max_lat {
        return Err(bad("bbox minLat must not exceed maxLat"));
    }
    if min_lon <= max_lon {
        Ok(vec![[min_lon, min_lat, max_lon, max_lat]])
    } else {
        Ok(vec![[min_lon, min_lat, 180.0, max_lat], [-180.0, min_lat, max_lon, max_lat]])
    }
}

fn inside(boxes: &[Bbox], lat: f64, lon: f64) -> bool {
    boxes.iter().any(|b| lon >= b[0] && lon <= b[2] && lat >= b[1] && lat <= b[3])
}

/// One decimal, as `f64` so that JSON does not show the `f32` widening noise.
fn round1(v: f32) -> f64 {
    (f64::from(v) * 10.0).round() / 10.0
}

#[derive(Serialize)]
pub struct LiveRow<'a> {
    icao: Icao,
    callsign: Option<&'a str>,
    reg: Option<&'a str>,
    #[serde(rename = "type")]
    type_code: Option<&'a str>,
    lat: f64,
    lon: f64,
    alt_ft: Option<i32>,
    ground: bool,
    gs_kt: Option<f64>,
    track: Option<f64>,
    fix_ms: i64,
    src: SourceId,
    kind: &'static str,
    err_m: f64,
    sources: u8,
    agree: u8,
    conflict: bool,
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    since_ms: Option<i64>,
}

fn live_row(c: &Craft, now_ms: i64) -> Option<LiveRow<'_>> {
    let d = c.decision.as_ref()?;
    let f = &d.fix;
    Some(LiveRow {
        icao: c.icao,
        callsign: c.callsign.as_deref(),
        reg: c.reg.as_deref(),
        type_code: c.type_code.as_deref(),
        lat: f.lat,
        lon: f.lon,
        alt_ft: f.alt_ft,
        ground: f.ground,
        gs_kt: f.gs_kt.map(round1),
        track: f.track_deg.map(round1),
        fix_ms: f.at_ms,
        src: f.source,
        kind: f.kind.name(),
        err_m: round1(fuse::err_at(f, now_ms) as f32),
        sources: d.sources,
        agree: d.agree,
        conflict: !d.outliers.is_empty(),
        state: c.motion.name(),
        since_ms: c.motion.since_ms(),
    })
}

fn is_live(c: &Craft, now_ms: i64) -> bool {
    c.served().is_some_and(|f| f.at_ms >= now_ms - LIVE_MAX_AGE_MS)
}

pub fn aircraft(t: &Tracker, boxes: &[Bbox], now_ms: i64) -> Value {
    let mut rows: Vec<LiveRow> = t
        .crafts()
        .filter(|c| is_live(c, now_ms))
        .filter_map(|c| live_row(c, now_ms))
        .filter(|r| inside(boxes, r.lat, r.lon))
        .collect();
    rows.sort_unstable_by_key(|r| r.icao);
    json!({ "now_ms": now_ms, "count": rows.len(), "aircraft": rows })
}

#[derive(Serialize)]
struct OpenStay<'a> {
    icao: Icao,
    callsign: Option<&'a str>,
    lat: f64,
    lon: f64,
    ground: bool,
    since_ms: i64,
    last_seen_ms: i64,
}

pub fn stationary(t: &Tracker, boxes: &[Bbox], now_ms: i64) -> Value {
    let mut rows: Vec<OpenStay> = t
        .crafts()
        .filter_map(|c| match c.motion {
            Motion::Stationary { anchor, since_ms, last_seen_ms, ground } if inside(boxes, anchor.0, anchor.1) => {
                Some(OpenStay {
                    icao: c.icao,
                    callsign: c.callsign.as_deref(),
                    lat: anchor.0,
                    lon: anchor.1,
                    ground,
                    since_ms,
                    last_seen_ms,
                })
            }
            _ => None,
        })
        .collect();
    rows.sort_unstable_by_key(|r| r.icao);
    json!({ "now_ms": now_ms, "count": rows.len(), "stays": rows })
}

pub fn open_stay_count(t: &Tracker) -> usize {
    t.crafts().filter(|c| c.motion.is_stationary()).count()
}

pub fn live_count(t: &Tracker, now_ms: i64) -> usize {
    t.crafts().filter(|c| is_live(c, now_ms)).count()
}

fn stay_json(r: &StayRow) -> Value {
    json!({
        "started_ms": r.started_ms,
        "ended_ms": r.ended_ms,
        "last_seen_ms": r.last_seen_ms,
        "lat": r.lat,
        "lon": r.lon,
        "ground": r.ground != 0,
        "callsign": r.callsign,
    })
}

fn fix_json(f: &Fix, now_ms: i64) -> Value {
    json!({
        "fix_ms": f.at_ms,
        "age_s": round1((now_ms - f.at_ms) as f32 / 1000.0),
        "lat": f.lat,
        "lon": f.lon,
        "alt_ft": f.alt_ft,
        "ground": f.ground,
        "gs_kt": f.gs_kt.map(round1),
        "track": f.track_deg.map(round1),
        "kind": f.kind.name(),
        "epu_m": round1(f.epu_m),
    })
}

/// `None` when the aircraft is unknown in memory and has no stored stays.
pub fn one(t: &Tracker, icao: Icao, stays: &[StayRow], now_ms: i64) -> Option<Value> {
    let craft = t.craft(icao);
    if craft.is_none() && stays.is_empty() {
        return None;
    }
    let live = craft.and_then(|c| live_row(c, now_ms));
    let motion = craft.map(|c| match c.motion {
        Motion::Moving { last_ms } => json!({ "state": "moving", "last_ms": last_ms }),
        Motion::Settling { anchor, since_ms, last_ms, ground } => {
            json!({ "state": "settling", "lat": anchor.0, "lon": anchor.1, "since_ms": since_ms, "last_ms": last_ms, "ground": ground })
        }
        Motion::Stationary { anchor, since_ms, last_seen_ms, ground } => {
            json!({ "state": "stationary", "lat": anchor.0, "lon": anchor.1, "since_ms": since_ms, "last_seen_ms": last_seen_ms, "ground": ground })
        }
    });
    let sources: Vec<Value> = craft
        .map(|c| {
            let d = c.decision.as_ref();
            c.latest
                .iter()
                .flatten()
                .map(|f| {
                    let mut v = fix_json(f, now_ms);
                    v["src"] = json!(f.source);
                    v["deviation_m"] = json!(
                        d.and_then(|d| d.deviations.iter().find(|(s, _)| *s == f.source)).map(|(_, m)| round1(*m))
                    );
                    v["outlier"] = json!(d.is_some_and(|d| d.outliers.contains(&f.source)));
                    v
                })
                .collect()
        })
        .unwrap_or_default();
    Some(json!({
        "icao": icao,
        "now_ms": now_ms,
        "live": live.as_ref().filter(|_| craft.is_some_and(|c| is_live(c, now_ms))),
        "last": live,
        "motion": motion,
        "sources": sources,
        "stays": stays.iter().map(stay_json).collect::<Vec<_>>(),
    }))
}

/// A `segments` row as read back from storage.
#[derive(Clone, PartialEq, Debug, serde::Deserialize)]
pub struct SegmentRow {
    pub started_ms: i64,
    pub ended_ms: i64,
    pub points: String,
}

pub fn history(t: &Tracker, icao: Icao, from_ms: i64, to_ms: i64, stays: &[StayRow], segments: &[SegmentRow]) -> Value {
    let mut segs: Vec<Value> = segments
        .iter()
        .map(|s| {
            let points: Value = serde_json::from_str(&s.points).unwrap_or(Value::Null);
            json!({ "started_ms": s.started_ms, "ended_ms": s.ended_ms, "open": false, "points": points })
        })
        .collect();
    if let Some(seg) = t.craft(icao).and_then(|c| c.segment.as_ref()) {
        let points = seg.points();
        let ended = points.last().map_or(seg.started_ms, |p| p.t_ms);
        if seg.started_ms <= to_ms && ended >= from_ms {
            segs.push(json!({ "started_ms": seg.started_ms, "ended_ms": ended, "open": true, "points": points }));
        }
    }
    json!({
        "icao": icao,
        "from_ms": from_ms,
        "to_ms": to_ms,
        "stays": stays.iter().map(stay_json).collect::<Vec<_>>(),
        "segments": segs,
    })
}

pub fn sources(t: &Tracker, rows: &[SourceHourRow], now_ms: i64) -> Value {
    let current: Vec<Value> = SourceId::ALL
        .iter()
        .map(|&s| {
            let sch = t.schedule(s);
            let h = t.hour_stats(s);
            json!({
                "src": s,
                "time_resolution_ms": feeds::spec(s).time_resolution_ms,
                "next_due_ms": sch.next_due_ms,
                "failures": sch.failures,
                "last_ok_ms": sch.last_ok_ms,
                "last_error": sch.last_error,
                "last_error_ms": sch.last_error_ms,
                "hour": {
                    "hour_ms": h.hour_ms,
                    "polls": h.polls,
                    "errors": h.errors,
                    "fixes": h.fixes,
                    "compared": h.compared,
                    "outliers": h.outliers,
                    "dev_p50_m": h.dev_p50_m().map(round1),
                    "dev_p90_m": h.dev_p90_m().map(round1),
                    "age_p50_s": h.age_p50_s().map(round1),
                },
            })
        })
        .collect();
    json!({ "now_ms": now_ms, "sources": current, "hours": rows })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feeds::parse_adsbfi;

    fn q(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn bbox_parsing_matches_the_collector() {
        assert_eq!(parse_bbox(None).unwrap(), [WORLD]);
        assert_eq!(parse_bbox(Some("-1,50,2,52")).unwrap(), [[-1.0, 50.0, 2.0, 52.0]]);
        assert_eq!(
            parse_bbox(Some("170,-20,-170,20")).unwrap(),
            [[170.0, -20.0, 180.0, 20.0], [-180.0, -20.0, -170.0, 20.0]]
        );
        for (input, message) in [
            ("1,2,3", "bbox must be four numbers: minLon,minLat,maxLon,maxLat"),
            ("1,2,3,x", "bbox must be four numbers: minLon,minLat,maxLon,maxLat"),
            ("1,,3,4", "bbox must be four numbers: minLon,minLat,maxLon,maxLat"),
            ("1,2,3,inf", "bbox must be four numbers: minLon,minLat,maxLon,maxLat"),
            ("-181,0,0,1", "bbox longitudes must be within ±180 and latitudes within ±90"),
            ("0,0,1,91", "bbox longitudes must be within ±180 and latitudes within ±90"),
            ("0,10,1,5", "bbox minLat must not exceed maxLat"),
        ] {
            assert_eq!(parse_bbox(Some(input)).unwrap_err(), bad(message), "{input}");
        }
    }

    #[test]
    fn routes_and_params() {
        let now = 1_800_000_000_000;
        assert_eq!(route("GET", "/health", &[], now), Ok(Route::Health));
        assert_eq!(route("POST", "/tick", &[], now), Ok(Route::Tick));
        assert_eq!(route("GET", "/v1/sources", &[], now), Ok(Route::Sources));
        assert_eq!(route("GET", "/v1/aircraft/4CA7B5", &[], now), Ok(Route::One { icao: Icao(0x4ca7b5) }));
        assert_eq!(
            route("GET", "/v1/aircraft/4ca7b5/history", &[], now),
            Ok(Route::History { icao: Icao(0x4ca7b5), from_ms: now - DAY_MS, to_ms: now })
        );
        assert_eq!(
            route("GET", "/v1/aircraft/4ca7b5/history", &q(&[("from", "1000"), ("to", "2000")]), now),
            Ok(Route::History { icao: Icao(0x4ca7b5), from_ms: 1000, to_ms: 2000 })
        );
        let err = |path: &str, query: &[(&str, &str)]| route("GET", path, &q(query), now).unwrap_err();
        assert_eq!(err("/v1/aircraft/~4ca7b5", &[]).status, 400);
        assert_eq!(
            err("/v1/aircraft/4ca7b5/history", &[("from", "-1")]).message,
            "from must be a unix time in milliseconds"
        );
        assert_eq!(
            err("/v1/aircraft/4ca7b5/history", &[("from", "2"), ("to", "1")]).message,
            "from must not be after to"
        );
        assert_eq!(
            err("/v1/aircraft/4ca7b5/history", &[("from", "0")]).message,
            "from and to must be at most 7 days apart"
        );
        assert_eq!(err("/v1/aircraft", &[("bbox", "1")]).status, 400);
        assert_eq!(err("/v1/nope", &[]).status, 404);
        assert_eq!(route("DELETE", "/v1/sources", &[], now).unwrap_err().status, 405);
    }

    #[test]
    fn aircraft_rows_have_the_documented_fields() {
        let body =
            std::fs::read_to_string(format!("{}/tests/fixtures/lon-adsbfi.json", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let now = 1_795_826_476_001;
        let mut t = Tracker::new();
        t.ingest(parse_adsbfi(&body).unwrap(), now);
        t.settle(now);
        let all = aircraft(&t, &[WORLD], now);
        assert_eq!(all["count"], 25);
        let heathrow = aircraft(&t, &parse_bbox(Some("-0.5,51.45,-0.4,51.5")).unwrap(), now);
        let row = heathrow["aircraft"].as_array().unwrap().iter().find(|r| r["icao"] == "40649f").unwrap();
        let keys: Vec<&str> = row.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "icao", "callsign", "reg", "type", "lat", "lon", "alt_ft", "ground", "gs_kt", "track", "fix_ms", "src",
                "kind", "err_m", "sources", "agree", "conflict", "state", "since_ms",
            ]
        );
        assert_eq!(row["callsign"], "BAW5GU");
        assert_eq!(row["src"], "adsb.fi");
        assert_eq!(row["state"], "settling");
        let err_at = |t_ms: i64| {
            let rows = aircraft(&t, &[WORLD], t_ms);
            rows["aircraft"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["icao"] == "40649f")
                .map(|r| r["err_m"].as_f64().unwrap())
        };
        let fresh = err_at(now).unwrap();
        let aged = err_at(now + 150_000).expect("a fix stays listed between OpenSky polls");
        assert!(aged > fresh, "err_m grows with age: {fresh} then {aged}");
        assert_eq!(aircraft(&t, &[WORLD], now + LIVE_MAX_AGE_MS + 1_000)["count"], 0);
    }
}
