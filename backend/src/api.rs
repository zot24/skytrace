//! HTTP routes, parameter parsing and response bodies. Pure, so the 400 paths and the
//! row shapes are tested natively. Storage rows come in from the shell.

use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::aim::{ACTIVE_MS, Circle, ViewedCell};
use crate::airports::{self, Airport, AirportId};
use crate::archive;
use crate::feeds;
use crate::flight::{
    self, Basis, Flight, FlightRow, GROUND_AIRPORT_KM, GROUND_REACH, Inferred, Prediction, RECENT_MS, Status,
};
use crate::fuse;
use crate::habits::{self, Habit};
use crate::model::{Bbox, Class, EARTH_RADIUS_M, Fix, Icao, SourceId, Squawk, Telemetry, distance_m, great_circle_m};
use crate::motion::Motion;
use crate::places::{self, Lands, PlaceId, Stop};
use crate::playback;
use crate::routes::{self, Callsign};
use crate::score::{self, Checkpoint, Entry, Scores, Source, Tally};
use crate::search::{self, Found, Key, Query};
use crate::standing;
use crate::track::{self, Point};
use crate::tracker::{Craft, InferredStand, PARKED_EXPIRE_MS, SourceHourRow, StayRow, Tracker};

const DAY_MS: i64 = 24 * 3_600_000;
const MAX_HISTORY_MS: i64 = 7 * DAY_MS;
const WORLD: Bbox = [-180.0, -90.0, 180.0, 90.0];
/// How long a served fix stays listed: one OpenSky cycle with an account (120 s), plus the
/// age its fixes already have when polled, plus cron jitter. Fusion itself only compares
/// fixes younger than `fuse::MAX_AGE_MS`.
pub const LIVE_MAX_AGE_MS: i64 = 180_000;
/// readsb, which serves adsb.lol, treats a position older than this as invalid. Its area
/// queries skip the aircraft, and its lookups move the position into `lastPosition`.
const V2_POSITION_MAX_AGE_MS: i64 = 60_000;
/// adsb.lol's largest point radius.
const V2_MAX_RADIUS_NM: f64 = 250.0;
/// A point query lists at most this many parked aircraft, the nearest first. On 6 December
/// 2026 the most parked aircraft within 5 nm of one place, the app's smallest radius, were
/// 143 around Tokyo Haneda, so the airport in view is listed whole. Within 250 nm of Los
/// Angeles there were 835. A full row is about 230 bytes of JSON, so 200 add about 45 KB to a
/// reply. They are half of the 400 resting aircraft the app keeps.
const V2_PARKED_MAX: usize = 200;
const M_PER_NM: f64 = 1_852.0;
/// `/v1/views` lists at most this many cells.
const VIEWED_CELLS: usize = 100;
/// `/v1/search` lists this many aircraft unless `limit` asks for fewer or more, up to
/// `SEARCH_MAX`. A row is about 330 bytes of JSON, so 25 rows are about 8 KB.
const SEARCH_DEFAULT: usize = 10;
const SEARCH_MAX: usize = 25;
/// The flight routes list this many legs unless `limit` asks otherwise, up to `FLIGHTS_MAX`.
/// A leg is about 600 bytes of JSON.
const FLIGHTS_DEFAULT: usize = 20;
const FLIGHTS_MAX: usize = 100;
/// Each list of an airport's board holds this many rows unless `limit` asks otherwise.
const BOARD_DEFAULT: usize = 50;
const BOARD_MAX: usize = 200;
/// A flight number's history looks under at most this many callsigns: the one typed and
/// the airlines that share its IATA code.
const CALLSIGNS_MAX: usize = 4;
/// An airport's route map lists this many destinations unless `limit` asks otherwise.
const AIRPORT_ROUTES_DEFAULT: usize = 200;
const AIRPORT_ROUTES_MAX: usize = 1_000;
/// `/v1/stats` ranks airports by their take-offs and landings of the last hour, and lists
/// this many.
const BUSIEST_WINDOW_MS: i64 = 3_600_000;
const BUSIEST_MAX: usize = 10;

/// `vehicles` is true when the request asks for parked surface vehicles and fixed
/// transmitters too. The `V2` routes answer adsb.lol's URLs in its shape. `V2Point::boxes` bound the circle,
/// for views. `V2Hex` drops addresses that do not parse, which adsb.lol answers with no
/// aircraft.
#[derive(Clone, PartialEq, Debug)]
pub enum Route {
    Health,
    Tick,
    Aircraft {
        boxes: Vec<Bbox>,
    },
    Stationary {
        boxes: Vec<Bbox>,
        vehicles: bool,
    },
    One {
        icao: Icao,
    },
    History {
        icao: Icao,
        from_ms: i64,
        to_ms: i64,
    },
    Sources,
    Views,
    V2Point {
        lat: f64,
        lon: f64,
        radius_nm: f64,
        boxes: Vec<Bbox>,
        vehicles: bool,
    },
    V2Hex {
        icaos: Vec<Icao>,
    },
    V2Callsign {
        callsign: String,
    },
    V2Reg {
        reg: String,
    },
    Search {
        query: Query,
        limit: usize,
        vehicles: bool,
    },
    Emergencies,
    /// `archive` is true when the request asks for the legs of adsb.lol's archive too.
    /// `before_ms` asks for the legs that began before a time: the next page.
    AircraftFlights {
        icao: Icao,
        limit: usize,
        archive: bool,
        before_ms: Option<i64>,
    },
    /// One leg, by the two halves of its id.
    Flight {
        icao: Icao,
        started_ms: i64,
    },
    /// `kind` is `None` for all three lists.
    Board {
        airport: AirportId,
        kind: Option<BoardKind>,
        limit: usize,
    },
    /// The callsign asked for, then those its flight number stands for.
    CallsignFlights {
        callsigns: Vec<String>,
        limit: usize,
        archive: bool,
        before_ms: Option<i64>,
    },
    /// The days of adsb.lol's archive that were imported, and its licence.
    Archive,
    /// The time the map can be played back over. See `playback`.
    Playback,
    /// The tracks flown in `boxes` in the step that begins at `from_ms`, of one aircraft in
    /// `one_in` at least.
    PlaybackStep {
        from_ms: i64,
        boxes: Vec<Bbox>,
        one_in: u32,
    },
    /// Not a public route: makes the tiles of `playback` for a minute, beside a tick.
    MakeTiles,
    /// The learned and the published routes of the callsign asked for and of those its
    /// flight number stands for.
    CallsignRoutes {
        callsigns: Vec<String>,
    },
    /// The destinations seen from an airport.
    AirportRoutes {
        airport: AirportId,
        limit: usize,
    },
    /// The airport's latest weather report: see `weather`.
    Weather {
        airport: AirportId,
    },
    Stats,
    /// How often the predictions were right.
    PredictionStats,
}

impl Route {
    /// Where a map request looked: its boxes, and the circle it shows. `None` for a route
    /// that is not a map request.
    pub fn view(&self) -> Option<(&[Bbox], Circle)> {
        match self {
            Route::Aircraft { boxes } | Route::Stationary { boxes, .. } => Some((boxes, Circle::around(boxes)?)),
            Route::V2Point { lat, lon, radius_nm, boxes, .. } => {
                Some((boxes, Circle { lat: *lat, lon: *lon, radius_km: radius_nm * M_PER_NM / 1000.0 }))
            }
            _ => None,
        }
    }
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
        ["tiles"] => return Ok(Route::MakeTiles),
        ["health"] => Route::Health,
        ["v1", "aircraft"] => Route::Aircraft { boxes: parse_bbox(param("bbox"))? },
        ["v1", "stationary"] => {
            Route::Stationary { boxes: parse_bbox(param("bbox"))?, vehicles: parse_vehicles(param("vehicles"))? }
        }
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
        ["v1", "views"] => Route::Views,
        ["v1", "emergencies"] => Route::Emergencies,
        ["v1", "search"] => {
            let query = Query::parse(param("q").ok_or_else(|| bad("q is required"))?).map_err(bad)?;
            let limit = parse_limit(param("limit"), SEARCH_DEFAULT, SEARCH_MAX)?;
            Route::Search { query, limit, vehicles: parse_vehicles(param("vehicles"))? }
        }
        ["v1", "aircraft", icao, "flights"] => Route::AircraftFlights {
            icao: parse_icao(icao)?,
            limit: parse_limit(param("limit"), FLIGHTS_DEFAULT, FLIGHTS_MAX)?,
            archive: parse_flag("archive", param("archive"))?,
            before_ms: parse_ms("before_ms", param("before_ms"))?,
        },
        ["v1", "archive"] => Route::Archive,
        ["v1", "playback"] => Route::Playback,
        ["v1", "playback", from] => {
            let from_ms = parse_ms("the start of a step", Some(from))?.unwrap_or(0);
            if from_ms % playback::STEP_MS != 0 {
                return Err(bad(format!("a step begins at a multiple of {} ms", playback::STEP_MS)));
            }
            let one_in = match param("one_in") {
                None => 1,
                Some(v) => v
                    .parse::<u32>()
                    .ok()
                    .filter(|n| n.is_power_of_two() && *n <= playback::MAX_ONE_IN)
                    .ok_or_else(|| bad("one_in must be 1, 2, 4, 8 or 16"))?,
            };
            Route::PlaybackStep { from_ms, boxes: parse_bbox(param("bbox"))?, one_in }
        }
        ["v1", "flights", id] => {
            let key = id.split_once('-').and_then(|(icao, started)| {
                Some((Icao::parse(icao)?, started.parse::<i64>().ok().filter(|ms| *ms >= 0)?))
            });
            let (icao, started_ms) = key.ok_or_else(|| bad("a flight id is like 4ca7b5-1800000000000"))?;
            Route::Flight { icao, started_ms }
        }
        ["v1", "airports", code, "board"] => {
            let kind = match param("kind") {
                None => None,
                Some("arrivals") => Some(BoardKind::Arrivals),
                Some("departures") => Some(BoardKind::Departures),
                Some("ground") => Some(BoardKind::Ground),
                Some(_) => return Err(bad("kind must be arrivals, departures or ground")),
            };
            let limit = parse_limit(param("limit"), BOARD_DEFAULT, BOARD_MAX)?;
            Route::Board { airport: parse_airport(code)?, kind, limit }
        }
        ["v1", "airports", code, "routes"] => {
            let limit = parse_limit(param("limit"), AIRPORT_ROUTES_DEFAULT, AIRPORT_ROUTES_MAX)?;
            Route::AirportRoutes { airport: parse_airport(code)?, limit }
        }
        ["v1", "airports", code, "weather"] => Route::Weather { airport: parse_airport(code)? },
        ["v1", "callsign", callsign, "flights"] => Route::CallsignFlights {
            callsigns: parse_callsigns(callsign)?,
            limit: parse_limit(param("limit"), FLIGHTS_DEFAULT, FLIGHTS_MAX)?,
            archive: parse_flag("archive", param("archive"))?,
            before_ms: parse_ms("before_ms", param("before_ms"))?,
        },
        ["v1", "routes", callsign] => Route::CallsignRoutes { callsigns: parse_callsigns(callsign)? },
        ["v1", "stats"] => Route::Stats,
        ["v1", "stats", "predictions"] => Route::PredictionStats,
        ["v2", "point", lat, lon, radius] => parse_point(lat, lon, radius, parse_vehicles(param("vehicles"))?)?,
        ["v2", "hex", list] => {
            let mut icaos: Vec<Icao> = Vec::new();
            for icao in list.split(',').filter_map(Icao::parse) {
                if !icaos.contains(&icao) {
                    icaos.push(icao);
                }
            }
            Route::V2Hex { icaos }
        }
        ["v2", "callsign", callsign] => Route::V2Callsign { callsign: callsign.to_string() },
        ["v2", "reg", reg] => Route::V2Reg { reg: reg.to_string() },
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

/// A heliport or a small airfield has no board, routes or weather, and says so.
fn parse_airport(code: &str) -> Result<AirportId, ApiError> {
    airports::find(code).ok_or_else(|| {
        let message = match places::find_ident(&code.trim().to_ascii_uppercase()).map(PlaceId::get) {
            Some(p) => format!(
                "{} is {}, a {}: only a large or medium airport has a board, routes and weather",
                p.ident,
                p.name,
                p.kind.name()
            ),
            None => format!("no airport {code}: use the ICAO or IATA code of a large or medium airport"),
        };
        ApiError { status: 404, message }
    })
}

/// The callsign asked for, then those its flight number stands for: `BA117` is also
/// `BAW117` and `SHT117`.
fn parse_callsigns(callsign: &str) -> Result<Vec<String>, ApiError> {
    let query = Query::parse(callsign).map_err(|_| bad("a callsign has 2 to 16 letters and digits"))?;
    let mut callsigns = vec![query.typed().to_string()];
    callsigns.extend(query.flights.iter().map(|f| f.callsign().to_string()));
    callsigns.dedup();
    callsigns.truncate(CALLSIGNS_MAX);
    Ok(callsigns)
}

fn parse_limit(v: Option<&str>, default: usize, max: usize) -> Result<usize, ApiError> {
    let Some(v) = v else { return Ok(default) };
    v.parse::<usize>()
        .ok()
        .filter(|n| (1..=max).contains(n))
        .ok_or_else(|| bad(format!("limit must be a whole number from 1 to {max}")))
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

/// `vehicles=1` asks for parked surface vehicles and fixed transmitters too. Without it,
/// or with `vehicles=0`, a parked listing holds aircraft only.
fn parse_vehicles(v: Option<&str>) -> Result<bool, ApiError> {
    parse_flag("vehicles", v)
}

fn parse_flag(name: &str, v: Option<&str>) -> Result<bool, ApiError> {
    match v {
        None | Some("0") => Ok(false),
        Some("1") => Ok(true),
        Some(_) => Err(bad(format!("{name} must be 0 or 1"))),
    }
}

fn parse_point(lat: &str, lon: &str, radius: &str, vehicles: bool) -> Result<Route, ApiError> {
    let num = |s: &str| s.parse::<f64>().ok().filter(|x| x.is_finite());
    let lat = num(lat).filter(|x| x.abs() <= 90.0).ok_or_else(|| bad("lat must be a number within ±90"))?;
    let lon = num(lon).filter(|x| x.abs() <= 180.0).ok_or_else(|| bad("lon must be a number within ±180"))?;
    let radius_nm = num(radius)
        .filter(|r| *r > 0.0 && *r <= V2_MAX_RADIUS_NM)
        .ok_or_else(|| bad("radius must be nautical miles, above 0 and at most 250"))?;
    Ok(Route::V2Point { lat, lon, radius_nm, boxes: circle_boxes(lat, lon, radius_nm), vehicles })
}

/// The box around a circle, split at the antimeridian like a `bbox`. A circle that reaches
/// a pole spans every longitude.
fn circle_boxes(lat: f64, lon: f64, radius_nm: f64) -> Vec<Bbox> {
    let reach = radius_nm * M_PER_NM / EARTH_RADIUS_M;
    let reach_deg = reach.to_degrees();
    let (south, north) = ((lat - reach_deg).max(-90.0), (lat + reach_deg).min(90.0));
    let ratio = reach.sin() / lat.to_radians().cos();
    if south <= -90.0 || north >= 90.0 || ratio >= 1.0 {
        return vec![[-180.0, south, 180.0, north]];
    }
    let half = ratio.asin().to_degrees();
    let (west, east) = (lon - half, lon + half);
    if west < -180.0 {
        vec![[west + 360.0, south, 180.0, north], [-180.0, south, east, north]]
    } else if east > 180.0 {
        vec![[west, south, 180.0, north], [-180.0, south, east - 360.0, north]]
    } else {
        vec![[west, south, east, north]]
    }
}

fn inside(boxes: &[Bbox], lat: f64, lon: f64) -> bool {
    boxes.iter().any(|b| lon >= b[0] && lon <= b[2] && lat >= b[1] && lat <= b[3])
}

/// One decimal, as `f64` so that JSON does not show the `f32` widening noise.
fn round1(v: f32) -> f64 {
    (f64::from(v) * 10.0).round() / 10.0
}

/// What an aircraft reports besides its position, for a `/v1` row. A field no feed gave
/// is left out, so most rows carry a few of these and a row from OpenSky alone three.
#[derive(Serialize, Default)]
struct Reported {
    #[serde(skip_serializing_if = "Option::is_none")]
    squawk: Option<Squawk>,
    /// Why the aircraft counts as in an emergency. Left out when it does not.
    #[serde(skip_serializing_if = "Option::is_none")]
    emergency: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    vert_rate_fpm: Option<i16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    alt_geom_ft: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mag_heading: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    true_heading: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ias_kt: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tas_kt: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mach: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    nav_alt_ft: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    nav_heading: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wind_dir: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wind_kt: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    oat_c: Option<i8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tat_c: Option<i8>,
}

/// Three decimals, for a Mach number.
fn round3(v: f32) -> f64 {
    (f64::from(v) * 1000.0).round() / 1000.0
}

impl Reported {
    fn of(t: &Telemetry) -> Reported {
        Reported {
            squawk: t.squawk,
            emergency: t.declared().map(|e| e.name()),
            vert_rate_fpm: t.vert_rate_fpm(),
            alt_geom_ft: t.alt_geom_ft,
            mag_heading: t.mag_heading.map(round1),
            true_heading: t.true_heading.map(round1),
            ias_kt: t.ias_kt,
            tas_kt: t.tas_kt,
            mach: t.mach.map(round3),
            nav_alt_ft: t.nav_alt_ft,
            nav_heading: t.nav_heading.map(round1),
            wind_dir: t.wind_dir,
            wind_kt: t.wind_kt,
            oat_c: t.oat_c,
            tat_c: t.tat_c,
        }
    }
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
    #[serde(skip_serializing_if = "Option::is_none")]
    class: Option<&'static str>,
    #[serde(flatten)]
    reported: Reported,
    /// Where the aircraft's leg is expected to land. Left out when nothing predicts it.
    #[serde(skip_serializing_if = "Option::is_none")]
    predicted: Option<PredictedRow>,
}

#[derive(Serialize)]
struct AirportRow {
    icao: &'static str,
    iata: Option<&'static str>,
    lat: f64,
    lon: f64,
}

impl AirportRow {
    fn of(id: AirportId) -> AirportRow {
        let a = id.get();
        AirportRow { icao: a.ident, iata: Some(a.iata).filter(|s| !s.is_empty()), lat: a.lat, lon: a.lon }
    }
}

/// A predicted destination, on a leg and on an aircraft's row. It is never an observation:
/// a leg's `destination` is where it landed, and this is where it is expected to.
#[derive(Serialize)]
struct PredictedRow {
    destination: AirportRow,
    /// `learned` or `standing`.
    source: &'static str,
    /// From 0.5 to under 1 for `learned`, null for `standing`.
    confidence: Option<f64>,
    observations: u16,
    /// A learned route flown fewer than `routes::FEW_OBSERVATIONS` times: too few for the
    /// confidence to be shown as a percentage.
    few_observations: bool,
    distance_remaining_km: f64,
    eta_ms: Option<i64>,
}

impl PredictedRow {
    fn of(p: Prediction) -> PredictedRow {
        PredictedRow {
            destination: AirportRow::of(p.dest),
            source: p.basis.name(),
            confidence: p.confidence.map(|c| (f64::from(c) * 100.0).round() / 100.0),
            observations: p.observations,
            few_observations: p.basis == Basis::Learned && p.observations < routes::FEW_OBSERVATIONS,
            distance_remaining_km: p.remaining_km,
            eta_ms: p.eta_ms,
        }
    }
}

/// An aircraft that went silent at cruise, at the place it is estimated to be now. It is a
/// row of `estimated`, a list of its own beside the aircraft that were heard, so a client
/// that does not know the list draws none of them, and none is ever counted as live.
/// `lat`, `lon` and `track` are worked out, never measured: see `Flight::coast`.
#[derive(Serialize)]
pub struct EstimatedRow<'a> {
    icao: Icao,
    callsign: Option<&'a str>,
    reg: Option<&'a str>,
    #[serde(rename = "type")]
    type_code: Option<&'a str>,
    /// Always true: what marks the row wherever it is carried on.
    estimated: bool,
    lat: f64,
    lon: f64,
    /// Altitude and ground speed as last heard.
    alt_ft: i32,
    gs_kt: f64,
    track: f64,
    /// How far the aircraft may be from `lat` and `lon`. It grows with the silence.
    err_m: f64,
    /// When and where the aircraft was last heard.
    last: LastHeard,
    /// The airport the estimate flies towards: the leg's predicted destination.
    destination: AirportRow,
    distance_remaining_km: f64,
}

#[derive(Serialize)]
struct LastHeard {
    fix_ms: i64,
    lat: f64,
    lon: f64,
}

/// The aircraft estimated to be at a place `listed` picks, in the order of their addresses.
/// It reads every aircraft's latest leg once and keeps nothing. A leg whose aircraft is live
/// is never estimated, and neither is one that began under a feed that is switched off.
fn estimated_rows<'a>(t: &'a Tracker, now_ms: i64, listed: impl Fn(f64, f64) -> bool) -> Vec<EstimatedRow<'a>> {
    let mut rows: Vec<EstimatedRow> =
        estimates(t, now_ms).filter(|(_, c)| listed(c.lat, c.lon)).map(|(f, c)| estimated_row(f, &c)).collect();
    rows.sort_unstable_by_key(|r| r.icao);
    rows
}

/// Every leg that is estimated now, with where, in no order. It reads every aircraft's latest
/// leg once and keeps nothing.
fn estimates(t: &Tracker, now_ms: i64) -> impl Iterator<Item = (&Flight, flight::Coast)> {
    t.flights
        .latest_legs()
        .filter_map(move |f| Some((f, f.coast(now_ms)?)))
        .filter(move |(f, _)| !t.withholds(f.started_ms) && !t.craft(f.icao).is_some_and(|c| is_live(c, now_ms)))
}

fn estimated_row<'a>(f: &'a Flight, c: &flight::Coast) -> EstimatedRow<'a> {
    let round6 = |v: f64| (v * 1e6).round() / 1e6;
    EstimatedRow {
        icao: f.icao,
        callsign: f.callsign.as_deref(),
        reg: f.reg.as_deref(),
        type_code: f.type_code.as_deref(),
        estimated: true,
        lat: round6(c.lat),
        lon: round6(c.lon),
        alt_ft: c.alt_ft,
        gs_kt: round1(c.gs_kt),
        track: round1(c.track_deg as f32),
        err_m: c.err_m.round(),
        last: LastHeard { fix_ms: c.last_ms, lat: c.last_lat, lon: c.last_lon },
        destination: AirportRow::of(c.dest),
        distance_remaining_km: c.remaining_km,
    }
}

/// The estimate of one aircraft, when it has one.
fn estimated_one(t: &Tracker, icao: Icao, now_ms: i64) -> Option<EstimatedRow<'_>> {
    let f = t.leg(icao).filter(|_| !t.craft(icao).is_some_and(|c| is_live(c, now_ms)))?;
    f.coast(now_ms).map(|c| estimated_row(f, &c))
}

/// `vehicle` or `obstacle` for a row's `class`. `None`, so no field, for an aircraft.
fn class_name(c: &Craft) -> Option<&'static str> {
    Some(c.class()).filter(|class| *class != Class::Aircraft).map(Class::name)
}

/// True when a parked listing may hold this one: an aircraft, or anything when the request
/// asked for vehicles.
fn parked_listed(c: &Craft, vehicles: bool) -> bool {
    vehicles || c.class() == Class::Aircraft
}

fn live_row<'a>(t: &Tracker, c: &'a Craft, now_ms: i64) -> Option<LiveRow<'a>> {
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
        class: class_name(c),
        reported: Reported::of(&c.telemetry()),
        predicted: t.leg(c.icao).and_then(|leg| leg.prediction(now_ms)).map(PredictedRow::of),
    })
}

fn is_live(c: &Craft, now_ms: i64) -> bool {
    c.served().is_some_and(|f| f.at_ms >= now_ms - LIVE_MAX_AGE_MS)
}

/// One airport's line of an area reply's `airports`: how many aircraft are on its ground.
#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct GroundAirport {
    /// The airport's ident, as a leg's `origin.icao`.
    icao: &'static str,
    lat: f64,
    lon: f64,
    /// Aircraft in an open stay on its ground, as a point query lists them, heard or silent.
    parked: u32,
    /// Aircraft heard on its ground in the last `LIVE_MAX_AGE_MS` that are not parked: taxiing,
    /// rolling, or stopped for less than it takes to count as parked.
    moving: u32,
}

/// True when a place is in one of the boxes or within `km` of one.
fn within(boxes: &[Bbox], lat: f64, lon: f64, km: f64) -> bool {
    let reach = (km * 1000.0 / EARTH_RADIUS_M).to_degrees();
    boxes.iter().any(|b| {
        if lat < b[1] - reach || lat > b[3] + reach {
            return false;
        }
        let side = reach / lat.to_radians().cos().max(0.01);
        (lon - (b[0] - side)).rem_euclid(360.0) <= b[2] - b[0] + 2.0 * side
    })
}

/// Where an aircraft is on the ground now, and whether it is parked there. `None` for one in
/// the air, one not heard for `LIVE_MAX_AGE_MS` that is not parked, and a vehicle or a
/// transmitter. These are the aircraft an airport's board lists under `ground`.
fn on_the_ground(t: &Tracker, c: &Craft, now_ms: i64) -> Option<(f64, f64, bool)> {
    if c.class() != Class::Aircraft {
        return None;
    }
    match parked_stand(t, c, now_ms) {
        Some(stand) => Some((stand.anchor.0, stand.anchor.1, true)),
        None => c.served().filter(|f| f.ground && is_live(c, now_ms)).map(|f| (f.lat, f.lon, false)),
    }
}

/// The ground of the airports of an area, counted over every aircraft held and not over the
/// rows of a reply, which a point query cuts at `V2_PARKED_MAX` parked. An aircraft belongs
/// to the nearest airport within `GROUND_AIRPORT_KM`, as on the airport's board, so
/// `parked + moving` is that board's `counts.ground`. It is fed from the pass a reply makes
/// over the aircraft anyway: a pass of its own over 32,000 cost more than the counting.
struct GroundTally<'a> {
    /// These bound the airports that will be listed. An aircraft farther than three times
    /// `GROUND_AIRPORT_KM` from them stands at none of those, and is not looked up.
    boxes: &'a [Bbox],
    /// Parked and moving, by the airport's place in the table. Empty until the first.
    counts: Vec<[u32; 2]>,
}

impl<'a> GroundTally<'a> {
    fn new(boxes: &'a [Bbox]) -> GroundTally<'a> {
        GroundTally { boxes, counts: Vec::new() }
    }

    fn see(&mut self, t: &Tracker, c: &Craft, now_ms: i64) {
        let Some((lat, lon, parked)) = on_the_ground(t, c, now_ms) else { return };
        if !within(self.boxes, lat, lon, 3.0 * GROUND_AIRPORT_KM) {
            return;
        }
        if let Some((id, _)) = airports::nearest(lat, lon, GROUND_AIRPORT_KM) {
            if self.counts.is_empty() {
                self.counts.resize(airports::all().len(), [0, 0]);
            }
            self.counts[usize::from(id.index())][usize::from(!parked)] += 1;
        }
    }

    /// The airports that `listed` picks, in the order of their idents. One with nobody on
    /// its ground is left out.
    fn list(self, listed: impl Fn(&Airport) -> bool) -> Vec<GroundAirport> {
        let rows = self.counts.iter().zip(airports::all()).filter(|(n, a)| **n != [0, 0] && listed(a));
        rows.map(|(n, a)| GroundAirport { icao: a.ident, lat: a.lat, lon: a.lon, parked: n[0], moving: n[1] }).collect()
    }

    /// For a `bbox`: the airports in it, and those within `GROUND_AIRPORT_KM` of it, since
    /// an aircraft in the box can stand at one of those.
    fn list_near_boxes(self) -> Vec<GroundAirport> {
        let boxes = self.boxes;
        self.list(|a| within(boxes, a.lat, a.lon, GROUND_AIRPORT_KM))
    }
}

/// At most this many rows of `inferred` in a reply. `airports_inferred` counts them all.
const INFERRED_MAX: usize = 200;

/// An aircraft taken to stand at an airport where no feed heard it on the ground: its last
/// leg was closed as landed there from its last fixes in the air. It is never a row of
/// `aircraft`, `ac` or a board's `ground`, and never in their counts: those are measured.
/// `lat` and `lon` are the airport's reference point, not a position of the aircraft.
#[derive(Serialize)]
pub struct InferredGround<'a> {
    icao: Icao,
    callsign: Option<&'a str>,
    reg: Option<&'a str>,
    #[serde(rename = "type")]
    type_code: Option<&'a str>,
    category: Option<&'a str>,
    /// Always true.
    inferred: bool,
    /// What the landing was inferred from: `approach` or `descent`. See `flight::Inferred`.
    basis: &'static str,
    airport: AirportRow,
    lat: f64,
    lon: f64,
    /// What `lat` and `lon` are: always `airport`, its reference point.
    position: &'static str,
    /// When the aircraft was last heard, in the air.
    since_ms: i64,
    last_heard: HeardAt,
    /// The leg that came down there.
    flight_id: String,
}

/// Where an aircraft was last heard before it was taken to have landed.
#[derive(Serialize)]
struct HeardAt {
    lat: f64,
    lon: f64,
    alt_ft: Option<i32>,
    /// From the airport's reference point.
    km: f64,
}

impl<'a> InferredGround<'a> {
    fn of(s: &'a InferredStand) -> InferredGround<'a> {
        let a = s.airport.get();
        let round5 = |v: f64| (v * 1e5).round() / 1e5;
        let km = great_circle_m(s.last_lat, s.last_lon, a.lat, a.lon) / 1000.0;
        InferredGround {
            icao: s.icao,
            callsign: s.callsign.as_deref(),
            reg: s.reg.as_deref(),
            type_code: s.type_code.as_deref(),
            category: s.category.as_deref(),
            inferred: true,
            basis: s.how.name(),
            airport: AirportRow::of(s.airport),
            lat: a.lat,
            lon: a.lon,
            position: "airport",
            since_ms: s.since_ms,
            last_heard: HeardAt {
                lat: round5(s.last_lat),
                lon: round5(s.last_lon),
                alt_ft: s.last_alt_ft,
                km: (km * 10.0).round() / 10.0,
            },
            flight_id: format!("{}-{}", s.icao, s.started_ms),
        }
    }
}

/// One airport's line of an area reply's `airports_inferred`.
#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct InferredAirport {
    icao: &'static str,
    lat: f64,
    lon: f64,
    /// Aircraft taken to stand there that nobody hears on its ground.
    inferred: u32,
}

/// The inferred stands at the airports that `listed` picks: the latest `INFERRED_MAX` rows,
/// newest first, and the count of all of them by airport, in the order of the idents.
fn inferred_ground(
    t: &Tracker,
    now_ms: i64,
    listed: impl Fn(&Airport) -> bool,
) -> (Vec<InferredGround<'_>>, Vec<InferredAirport>) {
    let mut stands: Vec<&InferredStand> = t.inferred(now_ms).filter(|s| listed(s.airport.get())).collect();
    stands.sort_unstable_by_key(|s| (s.airport.get().ident, std::cmp::Reverse(s.since_ms), s.icao));
    let mut airports: Vec<InferredAirport> = Vec::new();
    for s in &stands {
        let a = s.airport.get();
        match airports.last_mut().filter(|row| row.icao == a.ident) {
            Some(row) => row.inferred += 1,
            None => airports.push(InferredAirport { icao: a.ident, lat: a.lat, lon: a.lon, inferred: 1 }),
        }
    }
    stands.sort_unstable_by_key(|s| (std::cmp::Reverse(s.since_ms), s.icao));
    (stands.into_iter().take(INFERRED_MAX).map(InferredGround::of).collect(), airports)
}

/// The reply of `/v1/aircraft`, written out row by row. With no bbox it is every live
/// aircraft, 6.5 MB for 20,000, and as a `Value` it took about 50 MB to build. `airports` is
/// the ground of the airports in the boxes and of those within `GROUND_AIRPORT_KM` of them.
#[derive(Serialize)]
pub struct AircraftList<'a> {
    now_ms: i64,
    count: usize,
    aircraft: Vec<LiveRow<'a>>,
    airports: Vec<GroundAirport>,
    /// Aircraft not heard for `COAST_AFTER_MS` or longer, where they are estimated to be.
    /// Never among `aircraft` and never in `count`.
    estimated: Vec<EstimatedRow<'a>>,
    /// Aircraft taken to stand at the airports of `airports`' reach, unheard on the ground:
    /// the latest `INFERRED_MAX`. Never among `aircraft`, never in `count` or `airports`.
    inferred: Vec<InferredGround<'a>>,
    /// How many of those each airport has, over all of them.
    airports_inferred: Vec<InferredAirport>,
}

pub fn aircraft_list<'a>(t: &'a Tracker, boxes: &[Bbox], now_ms: i64) -> AircraftList<'a> {
    let mut rows: Vec<LiveRow> = Vec::new();
    let mut ground = GroundTally::new(boxes);
    for c in t.crafts() {
        ground.see(t, c, now_ms);
        // The box is asked first: a row is built only for an aircraft that is listed.
        if is_live(c, now_ms)
            && c.served().is_some_and(|f| inside(boxes, f.lat, f.lon))
            && let Some(row) = live_row(t, c, now_ms)
        {
            rows.push(row);
        }
    }
    rows.sort_unstable_by_key(|r| r.icao);
    let estimated = estimated_rows(t, now_ms, |lat, lon| inside(boxes, lat, lon));
    let (inferred, airports_inferred) = inferred_ground(t, now_ms, |a| within(boxes, a.lat, a.lon, GROUND_AIRPORT_KM));
    AircraftList {
        now_ms,
        count: rows.len(),
        aircraft: rows,
        airports: ground.list_near_boxes(),
        estimated,
        inferred,
        airports_inferred,
    }
}

/// `aircraft_list` as a `Value`, for what reads the reply and does not send it.
pub fn aircraft(t: &Tracker, boxes: &[Bbox], now_ms: i64) -> Value {
    json!(aircraft_list(t, boxes, now_ms))
}

/// Every live aircraft, anywhere, that declares an emergency: squawk 7500, 7600 or 7700,
/// or an ADS-B emergency status other than `none`. The rows are those of `aircraft`, and
/// each has `emergency`.
pub fn emergencies(t: &Tracker, now_ms: i64) -> Value {
    let mut rows: Vec<LiveRow> = t
        .crafts()
        .filter(|c| is_live(c, now_ms) && c.telemetry().declared().is_some())
        .filter_map(|c| live_row(t, c, now_ms))
        .collect();
    rows.sort_unstable_by_key(|r| r.icao);
    json!({ "now_ms": now_ms, "count": rows.len(), "aircraft": rows })
}

#[derive(Serialize)]
struct OpenStay<'a> {
    icao: Icao,
    callsign: Option<&'a str>,
    reg: Option<&'a str>,
    #[serde(rename = "type")]
    type_code: Option<&'a str>,
    category: Option<&'a str>,
    lat: f64,
    lon: f64,
    ground: bool,
    since_ms: i64,
    last_seen_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    class: Option<&'static str>,
    /// Where it stands, for a stay on the ground: see `standing_at`.
    #[serde(skip_serializing_if = "Option::is_none")]
    place: Option<Value>,
}

/// Open stays in the boxes, in the air too, except those not heard for `PARKED_EXPIRE_MS`.
/// Surface vehicles and fixed transmitters are listed only when `vehicles` is true.
pub fn stationary(t: &Tracker, boxes: &[Bbox], vehicles: bool, now_ms: i64) -> Value {
    let mut rows: Vec<OpenStay> = t
        .crafts()
        .filter_map(|c| match c.motion {
            Motion::Stationary { anchor, since_ms, last_seen_ms, ground }
                if inside(boxes, anchor.0, anchor.1) && !stay_unlisted(t, c, now_ms) && parked_listed(c, vehicles) =>
            {
                Some(OpenStay {
                    icao: c.icao,
                    callsign: c.callsign.as_deref(),
                    reg: c.reg.as_deref(),
                    type_code: c.type_code.as_deref(),
                    category: c.category.as_deref(),
                    lat: anchor.0,
                    lon: anchor.1,
                    ground,
                    since_ms,
                    last_seen_ms,
                    class: class_name(c),
                    place: ground.then(|| standing_at(c, anchor.0, anchor.1)).flatten(),
                })
            }
            _ => None,
        })
        .collect();
    rows.sort_unstable_by_key(|r| r.icao);
    json!({ "now_ms": now_ms, "count": rows.len(), "stays": rows })
}

/// `GET /health`: the counts and the last tick's log line. The apps take a server address only
/// when it answers this: `ok` as a boolean, `now_ms`, and the counts `tracked` and `live`.
pub fn health(t: &Tracker, ticking: bool, last_tick: &Value, now_ms: i64) -> Value {
    json!({
        "ok": true,
        "now_ms": now_ms,
        "tracked": t.crafts().count(),
        "live": live_count(t, now_ms),
        "stationary": open_stay_count(t),
        "inferred": t.inferred(now_ms).count(),
        "ticking": ticking,
        "last_tick": last_tick,
    })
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
        "reg": r.reg,
        "type": r.type_code,
        "category": r.category,
        "expired": r.expired != 0,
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

/// `None` when the aircraft is unknown in memory, has no stored stays, is not estimated and
/// is not taken to stand anywhere. `estimated` is the row of an area reply's `estimated`, or
/// null, and `inferred` the row of its `inferred`, or null.
pub fn one(t: &Tracker, icao: Icao, stays: &[StayRow], now_ms: i64) -> Option<Value> {
    let craft = t.craft(icao);
    let estimated = estimated_one(t, icao, now_ms);
    let inferred = t.inferred_one(icao, now_ms).map(InferredGround::of);
    if craft.is_none() && stays.is_empty() && estimated.is_none() && inferred.is_none() {
        return None;
    }
    let live = craft.and_then(|c| live_row(t, c, now_ms));
    // Where it stands is withheld with its stay.
    let motion = craft.filter(|c| !c.motion.since_ms().is_some_and(|s| t.withholds(s))).map(|c| match c.motion {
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
                .map(|f| {
                    let mut v = fix_json(f, now_ms);
                    v["src"] = json!(f.source);
                    v["deviation_m"] = json!(d.and_then(|d| d.deviations.get(f.source)).map(round1));
                    v["outlier"] = json!(d.is_some_and(|d| d.outliers.contains(f.source)));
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
        "estimated": estimated,
        "inferred": inferred,
        "motion": motion,
        "sources": sources,
        "stays": stays.iter().filter(|s| !t.withholds(s.started_ms)).map(stay_json).collect::<Vec<_>>(),
    }))
}

/// A `segments` row as read back from storage.
#[derive(Clone, PartialEq, Debug, serde::Deserialize)]
pub struct SegmentRow {
    pub started_ms: i64,
    pub ended_ms: i64,
    pub points: String,
    /// `track::SIMPLIFIER` as it was when the row was written, 0 before the column existed.
    #[serde(default)]
    pub simplifier: i64,
}

impl SegmentRow {
    /// The stored points, and the times of those that start a bridged step. See
    /// `track::bridged`.
    fn read(&self) -> (Value, Vec<i64>) {
        let stored: Value = serde_json::from_str(&self.points).unwrap_or(Value::Null);
        let points: Option<Vec<Point>> = stored.as_array().and_then(|p| p.iter().map(Point::from_json).collect());
        let bridged = points.map_or_else(Vec::new, |p| track::bridged(&p, self.simplifier));
        (stored, bridged)
    }
}

pub fn history(t: &Tracker, icao: Icao, from_ms: i64, to_ms: i64, stays: &[StayRow], segments: &[SegmentRow]) -> Value {
    let mut segs: Vec<Value> = segments
        .iter()
        .filter(|s| !t.withholds(s.started_ms))
        .map(|s| {
            let (points, bridged) = s.read();
            json!({ "started_ms": s.started_ms, "ended_ms": s.ended_ms, "open": false, "points": points, "bridged": bridged })
        })
        .collect();
    if let Some(seg) = t.craft(icao).and_then(|c| c.segment.as_ref()) {
        let points = seg.points();
        let ended = points.last().map_or(seg.started_ms, |p| p.t_ms);
        if seg.started_ms <= to_ms && ended >= from_ms && !t.withholds(seg.started_ms) {
            segs.push(json!({ "started_ms": seg.started_ms, "ended_ms": ended, "open": true, "points": points, "bridged": [] }));
        }
    }
    json!({
        "icao": icao,
        "from_ms": from_ms,
        "to_ms": to_ms,
        "stays": stays.iter().filter(|s| !t.withholds(s.started_ms)).map(stay_json).collect::<Vec<_>>(),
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
                "used_month": sch.used_month,
                "quota_month": sch.quota_month,
                "quota_day": sch.quota_day,
                "quota_left": sch.quota_left,
                "bytes_day": sch.bytes_day,
                "off": sch.off,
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

/// The most viewed 2° cells, heaviest first, and how many places are watched now. A cell
/// is `active` when a view of it arrived in the last 30 s. Only cells are listed, never the
/// points requested, since a point can be where someone stands.
pub fn views(t: &Tracker, now_ms: i64) -> Value {
    let cell = |c: &ViewedCell| json!({ "lat": c.lat, "lon": c.lon, "weight": (c.weight * 100.0).round() / 100.0, "active": c.active });
    let cells: Vec<Value> = t.viewed_cells(now_ms, VIEWED_CELLS).iter().map(cell).collect();
    json!({
        "now_ms": now_ms,
        "active_ms": ACTIVE_MS,
        "active_views": t.active_views(now_ms).count(),
        "cells": cells,
    })
}

fn put(row: &mut Map<String, Value>, key: &str, value: Value) {
    if !value.is_null() {
        row.insert(key.into(), value);
    }
}

/// The fields that name an aircraft, those the backend holds.
fn v2_names(c: &Craft) -> Map<String, Value> {
    let mut row = Map::new();
    put(&mut row, "hex", json!(c.icao));
    put(&mut row, "flight", json!(c.callsign));
    put(&mut row, "r", json!(c.reg));
    put(&mut row, "t", json!(c.type_code));
    put(&mut row, "category", json!(c.category));
    put(&mut row, "class", json!(class_name(c)));
    row
}

/// One aircraft in adsb.lol's v2 shape, from its served fix, with only the fields the
/// backend holds. `None` once the fix is older than `LIVE_MAX_AGE_MS`. `alt_baro` is the
/// altitude the feed gave, which falls back to geometric altitude when it had no
/// barometric one.
fn v2_row(c: &Craft, now_ms: i64) -> Option<Map<String, Value>> {
    let f = c.served().filter(|f| f.at_ms >= now_ms - LIVE_MAX_AGE_MS)?;
    let mut row = v2_names(c);
    put(&mut row, "alt_baro", if f.ground { json!("ground") } else { json!(f.alt_ft) });
    put(&mut row, "gs", json!(f.gs_kt.map(round1)));
    put(&mut row, "track", json!(f.track_deg.map(round1)));
    v2_reported(&mut row, &c.telemetry());
    let age_ms = (now_ms - f.at_ms).max(0);
    let position = json!({ "lat": f.lat, "lon": f.lon, "seen_pos": age_ms as f64 / 1000.0 });
    if age_ms <= V2_POSITION_MAX_AGE_MS {
        if let Value::Object(position) = position {
            row.extend(position);
        }
    } else {
        row.insert("lastPosition".into(), position);
    }
    Some(row)
}

/// What the aircraft reports besides its position, under readsb's names. `emergency` is
/// the feed's status, except that squawk 7500, 7600 or 7700 with no status, or with
/// `none`, reads `unlawful`, `nordo` or `general`. `nav_altitude_mcp` is the flight
/// management system's altitude when the feed gave only that.
fn v2_reported(row: &mut Map<String, Value>, t: &Telemetry) {
    put(row, "squawk", json!(t.squawk));
    put(row, "emergency", json!(t.declared().or(t.emergency).map(|e| e.name())));
    put(row, "baro_rate", json!(t.baro_rate_fpm));
    put(row, "geom_rate", json!(t.geom_rate_fpm));
    put(row, "alt_geom", json!(t.alt_geom_ft));
    put(row, "mag_heading", json!(t.mag_heading.map(round1)));
    put(row, "true_heading", json!(t.true_heading.map(round1)));
    put(row, "ias", json!(t.ias_kt));
    put(row, "tas", json!(t.tas_kt));
    put(row, "mach", json!(t.mach.map(round3)));
    put(row, "nav_altitude_mcp", json!(t.nav_alt_ft));
    put(row, "nav_heading", json!(t.nav_heading.map(round1)));
    put(row, "wd", json!(t.wind_dir));
    put(row, "ws", json!(t.wind_kt));
    put(row, "oat", json!(t.oat_c));
    put(row, "tat", json!(t.tat_c));
}

fn v2_body(rows: Vec<Map<String, Value>>, now_ms: i64) -> Value {
    json!({ "ac": rows, "msg": "No error", "now": now_ms, "total": rows.len(), "ctime": now_ms })
}

/// Great-circle distance in nautical miles and initial bearing in degrees, from `a` to `b`.
fn range_and_bearing(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    let (la1, la2) = (a.0.to_radians(), b.0.to_radians());
    let dlon = (b.1 - a.1).to_radians();
    let h = ((la2 - la1) / 2.0).sin().powi(2) + la1.cos() * la2.cos() * (dlon / 2.0).sin().powi(2);
    let nm = 2.0 * EARTH_RADIUS_M * h.sqrt().min(1.0).asin() / M_PER_NM;
    let y = dlon.sin() * la2.cos();
    let x = la1.cos() * la2.sin() - la1.sin() * la2.cos() * dlon.cos();
    (nm, y.atan2(x).to_degrees().rem_euclid(360.0))
}

/// Where an aircraft stands parked on the ground.
struct Stand {
    anchor: (f64, f64),
    since_ms: i64,
    last_seen_ms: i64,
}

/// An open stay that nothing lists. Its aircraft was not heard for `PARKED_EXPIRE_MS`: the
/// tracker closes it at its next sweep, or a few sweeps later after a restart. Or it began
/// while a feed ran that is switched off now: see `Tracker::withholds`.
fn stay_unlisted(t: &Tracker, c: &Craft, now_ms: i64) -> bool {
    matches!(c.motion, Motion::Stationary { since_ms, last_seen_ms, .. }
        if now_ms - last_seen_ms >= PARKED_EXPIRE_MS || t.withholds(since_ms))
}

/// `None` unless the aircraft is in an open stay on the ground that may be listed.
fn parked_stand(t: &Tracker, c: &Craft, now_ms: i64) -> Option<Stand> {
    match c.motion {
        Motion::Stationary { anchor, since_ms, last_seen_ms, ground: true } if !stay_unlisted(t, c, now_ms) => {
            Some(Stand { anchor, since_ms, last_seen_ms })
        }
        _ => None,
    }
}

/// An aircraft parked on the ground and silent for more than 60 s, in the same shape. Its
/// stand is under `lastPosition`, where readsb puts an old position, with `seen_pos` the
/// time since it was last heard, so a client that reads only `lat` and `lon` skips it.
/// `parked_since` is when the stay began, in Unix milliseconds like the body's `now`.
fn v2_parked_row(c: &Craft, stand: &Stand, now_ms: i64) -> Map<String, Value> {
    let mut row = v2_names(c);
    row.insert("alt_baro".into(), json!("ground"));
    put(&mut row, "track", json!(c.served().and_then(|f| f.track_deg).map(round1)));
    let age_ms = (now_ms - stand.last_seen_ms).max(0);
    let (lat, lon) = stand.anchor;
    row.insert("lastPosition".into(), json!({ "lat": lat, "lon": lon, "seen_pos": age_ms as f64 / 1000.0 }));
    row.insert("parked_since".into(), json!(stand.since_ms));
    put(&mut row, "parked_at", json!(standing_at(c, lat, lon)));
    row
}

/// adsb.lol's `/v2/point`: aircraft whose served position is at most 60 s old and within
/// `radius_nm` of the point, with readsb's `dst` and `dir` from the point. Then, as
/// `v2_parked_row`, the `V2_PARKED_MAX` nearest aircraft parked on the ground whose last
/// fix is older than that. An aircraft is listed once: a fix younger than 60 s makes it a
/// live row again. A parked surface vehicle or fixed transmitter is listed only when
/// `vehicles` is true. A live one always is, with its `class`.
///
/// `airports` is not adsb.lol's: the ground of every airport in the circle or within
/// `GROUND_AIRPORT_KM` of it, counted over every aircraft held. The parked rows are cut at
/// `V2_PARKED_MAX`, so a client that counted them would count the nearest 200 only.
pub fn v2_point(t: &Tracker, lat: f64, lon: f64, radius_nm: f64, vehicles: bool, now_ms: i64) -> Value {
    let mut rows: Vec<(Icao, Map<String, Value>)> = Vec::new();
    let mut parked: Vec<(f64, f64, &Craft, Stand)> = Vec::new();
    // The box around the circle, asked before the distance: most aircraft held are far away.
    let boxes = circle_boxes(lat, lon, radius_nm);
    let maybe_near = |at: (f64, f64)| within(&boxes, at.0, at.1, 1.0);
    let mut ground = GroundTally::new(&boxes);
    for c in t.crafts() {
        ground.see(t, c, now_ms);
        if let Some(f) = c.served().filter(|f| f.at_ms >= now_ms - V2_POSITION_MAX_AGE_MS) {
            if !maybe_near((f.lat, f.lon)) {
                continue;
            }
            let (nm, bearing) = range_and_bearing((lat, lon), (f.lat, f.lon));
            if nm <= radius_nm
                && let Some(row) = v2_row(c, now_ms)
            {
                rows.push((c.icao, with_point(row, nm, bearing)));
            }
        } else if let Some(stand) =
            parked_stand(t, c, now_ms).filter(|s| parked_listed(c, vehicles) && maybe_near(s.anchor))
        {
            let (nm, bearing) = range_and_bearing((lat, lon), stand.anchor);
            if nm <= radius_nm {
                parked.push((nm, bearing, c, stand));
            }
        }
    }
    parked.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.2.icao.cmp(&b.2.icao)));
    for (nm, bearing, c, stand) in parked.into_iter().take(V2_PARKED_MAX) {
        rows.push((c.icao, with_point(v2_parked_row(c, &stand, now_ms), nm, bearing)));
    }
    rows.sort_unstable_by_key(|r| r.0);
    let reach_nm = radius_nm + GROUND_AIRPORT_KM * 1000.0 / M_PER_NM;
    let airports = ground.list(|a| range_and_bearing((lat, lon), (a.lat, a.lon)).0 <= reach_nm);
    let mut body = v2_body(rows.into_iter().map(|r| r.1).collect(), now_ms);
    body["airports"] = json!(airports);
    let near = |at_lat: f64, at_lon: f64| {
        maybe_near((at_lat, at_lon)) && range_and_bearing((lat, lon), (at_lat, at_lon)).0 <= radius_nm
    };
    body["estimated"] = json!(estimated_rows(t, now_ms, near));
    let (inferred, airports_inferred) =
        inferred_ground(t, now_ms, |a| range_and_bearing((lat, lon), (a.lat, a.lon)).0 <= reach_nm);
    body["inferred"] = json!(inferred);
    body["airports_inferred"] = json!(airports_inferred);
    body
}

fn with_point(mut row: Map<String, Value>, nm: f64, bearing: f64) -> Map<String, Value> {
    row.insert("dst".into(), json!((nm * 1000.0).round() / 1000.0));
    row.insert("dir".into(), json!((bearing * 10.0).round() / 10.0));
    row
}

/// adsb.lol's `/v2/hex`, in the order asked. An aircraft that is neither live nor parked is
/// left out, so a lookup of it has an empty `ac`, as adsb.lol answers.
///
/// A parked aircraft has the row `/v2/point` lists it with: its stand under `lastPosition`
/// and no `lat` or `lon`. Without it a lookup of an aircraft parked for two days found
/// nothing, though a search found it and an area listed it, so its link opened nothing.
///
/// `estimated` is not adsb.lol's: the rows of an area reply's `estimated` for the addresses
/// asked, in the order asked. An estimate is never a row of `ac` and is not counted in `total`.
///
/// Nor is `inferred`: the rows of an area reply's `inferred` for the addresses asked, in the
/// order asked. An aircraft last seen landing somewhere and not heard on the ground there has
/// no row of `ac`, so a lookup of it found nothing, and it could not be opened.
pub fn v2_hex(t: &Tracker, icaos: &[Icao], now_ms: i64) -> Value {
    let row = |c: &Craft| {
        v2_row(c, now_ms).or_else(|| parked_stand(t, c, now_ms).map(|stand| v2_parked_row(c, &stand, now_ms)))
    };
    let mut body = v2_body(icaos.iter().filter_map(|&i| t.craft(i)).filter_map(row).collect(), now_ms);
    let estimated: Vec<EstimatedRow> = icaos.iter().filter_map(|&i| estimated_one(t, i, now_ms)).collect();
    body["estimated"] = json!(estimated);
    let inferred: Vec<InferredGround> =
        icaos.iter().filter_map(|&i| t.inferred_one(i, now_ms)).map(InferredGround::of).collect();
    body["inferred"] = json!(inferred);
    body
}

fn v2_matching(t: &Tracker, now_ms: i64, field: impl Fn(&Craft) -> Option<&str>, want: &str) -> Value {
    let mut crafts: Vec<&Craft> =
        t.crafts().filter(|c| field(c).is_some_and(|v| v.eq_ignore_ascii_case(want))).collect();
    crafts.sort_unstable_by_key(|c| c.icao);
    v2_body(crafts.into_iter().filter_map(|c| v2_row(c, now_ms)).collect(), now_ms)
}

/// adsb.lol's `/v2/callsign`, ignoring case.
pub fn v2_callsign(t: &Tracker, callsign: &str, now_ms: i64) -> Value {
    v2_matching(t, now_ms, |c| c.callsign.as_deref(), callsign.trim())
}

/// adsb.lol's `/v2/reg`, ignoring case.
pub fn v2_reg(t: &Tracker, reg: &str, now_ms: i64) -> Value {
    v2_matching(t, now_ms, |c| c.reg.as_deref(), reg.trim())
}

/// What `/v1/search` says an aircraft is doing, in the order it lists them.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum SearchState {
    /// Its served fix is at most `LIVE_MAX_AGE_MS` old.
    Live,
    /// Parked on the ground, as `/v2/point` lists it, and not live.
    Parked,
    /// Held but neither: silent for over 180 s and not parked, such as a flight out of reach
    /// of every feed. The tracker drops one after `LOST_MS` of silence.
    Quiet,
}

impl SearchState {
    fn name(self) -> &'static str {
        match self {
            SearchState::Live => "live",
            SearchState::Parked => "parked",
            SearchState::Quiet => "quiet",
        }
    }
}

#[derive(Serialize)]
struct SearchRow<'a> {
    icao: Icao,
    callsign: Option<&'a str>,
    reg: Option<&'a str>,
    #[serde(rename = "type")]
    type_code: Option<&'a str>,
    category: Option<&'a str>,
    state: &'static str,
    lat: f64,
    lon: f64,
    alt_ft: Option<i32>,
    ground: bool,
    gs_kt: Option<f64>,
    track: Option<f64>,
    fix_ms: i64,
    age_s: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    parked_since_ms: Option<i64>,
    /// Where a parked aircraft stands: see `standing_at`.
    #[serde(skip_serializing_if = "Option::is_none")]
    place: Option<Value>,
    #[serde(rename = "match")]
    tier: &'static str,
    field: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    via: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    class: Option<&'static str>,
    /// Only for a live aircraft.
    #[serde(flatten)]
    reported: Reported,
}

/// A row of `/v1/search`'s `estimated`: the row of an area reply's `estimated`, with how the
/// query matched it. It has no `state`, `fix_ms` or `age_s`: nothing a row of `results` is read by.
#[derive(Serialize)]
struct EstimatedHit<'a> {
    #[serde(flatten)]
    row: EstimatedRow<'a>,
    #[serde(rename = "match")]
    tier: &'static str,
    field: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    via: Option<&'static str>,
}

/// The estimated aircraft `query` matches, best match first, `limit` at most. One is matched
/// by the callsign and registration of the leg it was lost on: the tracker drops the aircraft
/// itself after `LOST_MS` of silence, long before the estimate ends.
fn search_estimated<'a>(t: &'a Tracker, query: &Query, limit: usize, now_ms: i64) -> Vec<EstimatedHit<'a>> {
    let mut hits: Vec<_> = estimates(t, now_ms)
        .filter_map(|(f, c)| {
            let names = search::Names::new(f.callsign.as_deref(), f.reg.as_deref(), f.icao);
            let found = query.find(&names)?;
            let hit = EstimatedHit {
                row: estimated_row(f, &c),
                tier: found.tier.name(),
                field: found.field.name(),
                via: found.via.map(|i| query.flights[i].airline.iata),
            };
            Some(((found.rank(), names.value(found.field), f.icao), hit))
        })
        .collect();
    hits.sort_unstable_by(|((a_rank, a_value, a_icao), _), ((b_rank, b_value, b_icao), _)| {
        (a_rank, a_value.len(), a_value.as_bytes(), a_icao).cmp(&(b_rank, b_value.len(), b_value.as_bytes(), b_icao))
    });
    hits.truncate(limit);
    hits.into_iter().map(|h| h.1).collect()
}

/// A row of `/v1/search`'s `inferred`: the row of an area reply's `inferred`, with how the
/// query matched it. It has no `state`, `fix_ms` or `age_s`, as an estimated hit has none.
#[derive(Serialize)]
struct InferredHit<'a> {
    #[serde(flatten)]
    row: InferredGround<'a>,
    #[serde(rename = "match")]
    tier: &'static str,
    field: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    via: Option<&'static str>,
}

/// The aircraft taken to stand at an airport, unheard on its ground, that `query` matches:
/// best match first, `limit` at most. One is matched by the callsign and registration of
/// the leg that came down: the tracker drops the aircraft itself after `LOST_MS` of silence,
/// and it stands there for up to 30 days.
fn search_inferred<'a>(t: &'a Tracker, query: &Query, limit: usize, now_ms: i64) -> Vec<InferredHit<'a>> {
    let mut hits: Vec<_> = t
        .inferred(now_ms)
        .filter_map(|s| {
            let names = search::Names::new(s.callsign.as_deref(), s.reg.as_deref(), s.icao);
            let found = query.find(&names)?;
            let hit = InferredHit {
                row: InferredGround::of(s),
                tier: found.tier.name(),
                field: found.field.name(),
                via: found.via.map(|i| query.flights[i].airline.iata),
            };
            Some(((found.rank(), names.value(found.field), s.icao), hit))
        })
        .collect();
    hits.sort_unstable_by(|((a_rank, a_value, a_icao), _), ((b_rank, b_value, b_icao), _)| {
        (a_rank, a_value.len(), a_value.as_bytes(), a_icao).cmp(&(b_rank, b_value.len(), b_value.as_bytes(), b_icao))
    });
    hits.truncate(limit);
    hits.into_iter().map(|h| h.1).collect()
}

/// A parked aircraft is where it stopped, as of when it was last heard. Any other is at its
/// served fix, or where a stay put back after a restart stood. `None` without a position.
fn search_row<'a>(
    t: &Tracker,
    c: &'a Craft,
    state: SearchState,
    found: Found,
    query: &Query,
    now_ms: i64,
) -> Option<SearchRow<'a>> {
    let mut row = SearchRow {
        icao: c.icao,
        callsign: c.callsign.as_deref(),
        reg: c.reg.as_deref(),
        type_code: c.type_code.as_deref(),
        category: c.category.as_deref(),
        state: state.name(),
        lat: 0.0,
        lon: 0.0,
        alt_ft: None,
        ground: true,
        gs_kt: None,
        track: c.served().and_then(|f| f.track_deg).map(round1),
        fix_ms: 0,
        age_s: 0.0,
        parked_since_ms: None,
        place: None,
        tier: found.tier.name(),
        field: found.field.name(),
        via: found.via.map(|i| query.flights[i].airline.iata),
        class: class_name(c),
        reported: if state == SearchState::Live { Reported::of(&c.telemetry()) } else { Reported::default() },
    };
    match (state, parked_stand(t, c, now_ms), c.served(), c.motion) {
        (SearchState::Parked, Some(stand), _, _) => {
            (row.lat, row.lon) = stand.anchor;
            row.fix_ms = stand.last_seen_ms;
            row.parked_since_ms = Some(stand.since_ms);
            row.place = standing_at(c, stand.anchor.0, stand.anchor.1);
        }
        (_, _, Some(f), _) => {
            (row.lat, row.lon, row.alt_ft, row.ground) = (f.lat, f.lon, f.alt_ft, f.ground);
            row.gs_kt = f.gs_kt.map(round1);
            row.fix_ms = f.at_ms;
        }
        (_, _, None, Motion::Stationary { anchor, last_seen_ms, ground, .. }) => {
            (row.lat, row.lon, row.ground, row.fix_ms) = (anchor.0, anchor.1, ground, last_seen_ms);
        }
        _ => return None,
    }
    row.age_s = ((now_ms - row.fix_ms).max(0) as f64 / 100.0).round() / 10.0;
    Some(row)
}

/// Every aircraft the tracker holds whose callsign, registration or ICAO address matches
/// `query`: exact matches, then prefixes, then values that contain it. Within each, a match
/// on the query as typed comes before one on a flight number's callsign, then callsign before
/// registration before address, live before parked before quiet, and shorter values first.
/// A parked surface vehicle or fixed transmitter is matched only when `vehicles` is true.
/// `total` counts every match, `results` holds the first `limit`. `airlines` counts, for each
/// airline the query names, its live aircraft and those that send an alphanumeric callsign.
///
/// `estimated` lists apart, as an area reply does, the matching aircraft that went silent at
/// cruise, at most `limit`. None is a row of `results` or counted in `total`, so a client that
/// does not know the list shows none of them as heard. For its first 30 minutes of silence such
/// an aircraft is still held, and is also the `quiet` row of `results` it was before.
///
/// `inferred` lists apart, in the same way, the matching aircraft last seen landing at an
/// airport and not heard on its ground. Before it, a search for one found nothing once the
/// tracker had dropped the aircraft, half an hour after its last fix.
///
/// The three lists are each in the order above. A client that shows them as one list merges
/// them by `match`, then `via`, then `field`, so an exact match is first whichever list it
/// is in.
pub fn search(t: &Tracker, query: &Query, limit: usize, vehicles: bool, now_ms: i64) -> Value {
    struct Hit<'a> {
        rank: (search::Tier, bool, search::Field),
        state: SearchState,
        value: Key,
        row: SearchRow<'a>,
    }
    let order = |a: &Hit, b: &Hit| {
        (a.rank, a.state, a.value.len(), a.value.as_bytes(), a.row.icao).cmp(&(
            b.rank,
            b.state,
            b.value.len(),
            b.value.as_bytes(),
            b.row.icao,
        ))
    };
    let mut counts = query.airline_counts();
    let mut hits: Vec<Hit> = Vec::new();
    for c in t.crafts() {
        search::count_callsign(&mut counts, &c.names, || is_live(c, now_ms));
        let Some(found) = query.find(&c.names) else { continue };
        let live = is_live(c, now_ms);
        // Not live and in a stay that no parked listing holds: one too long silent, or a
        // vehicle's or transmitter's when the request did not ask for those.
        if !live && (stay_unlisted(t, c, now_ms) || (c.motion.is_stationary() && !parked_listed(c, vehicles))) {
            continue;
        }
        let state = match (live, parked_stand(t, c, now_ms)) {
            (true, _) => SearchState::Live,
            (false, Some(_)) => SearchState::Parked,
            (false, None) => SearchState::Quiet,
        };
        if let Some(row) = search_row(t, c, state, found, query, now_ms) {
            hits.push(Hit { rank: found.rank(), state, value: c.names.value(found.field), row });
        }
    }
    let total = hits.len();
    if hits.len() > limit {
        hits.select_nth_unstable_by(limit, order);
        hits.truncate(limit);
    }
    hits.sort_unstable_by(order);
    let tried: Vec<&str> =
        std::iter::once(query.typed()).chain(query.flights.iter().map(search::Flight::callsign)).collect();
    let airlines: Vec<Value> = counts
        .iter()
        .map(|n| {
            json!({
                "icao": std::str::from_utf8(&n.icao).unwrap_or(""),
                "iata": n.airline.map(|a| a.iata),
                "name": n.airline.map(|a| a.name),
                "live": n.live,
                "alphanumeric": n.alphanumeric,
                "example": n.example.as_ref().map(Key::as_str),
            })
        })
        .collect();
    json!({
        "now_ms": now_ms,
        "q": query.typed(),
        "tried": tried,
        "airlines": airlines,
        "total": total,
        "results": hits.into_iter().map(|h| h.row).collect::<Vec<_>>(),
        "estimated": search_estimated(t, query, limit, now_ms),
        "inferred": search_inferred(t, query, limit, now_ms),
    })
}

fn airport_json(id: AirportId) -> Value {
    json!(AirportRow::of(id))
}

/// Where a leg began or ended. An airport is as `airport_json` gives it, and the apps hold
/// its name. A heliport or small airfield has the same four keys, `iata` null, and two
/// more: its `name`, which no app holds, and its `kind`, `heliport` or `airfield`.
fn stop_json(stop: Stop) -> Value {
    match stop {
        Stop::Airport(id) => airport_json(id),
        Stop::Place(id) => {
            let p = id.get();
            json!({ "icao": p.ident, "iata": null, "lat": p.lat, "lon": p.lon, "name": p.name, "kind": p.kind.name() })
        }
    }
}

/// Where an aircraft stands on the ground at `(lat, lon)`, for a parked row: `stop_json`
/// with `kind` `airport` for an airport too. `None` when it is nowhere near a place it can
/// land at.
fn standing_at(c: &Craft, lat: f64, lon: f64) -> Option<Value> {
    let lands = Lands::of(c.type_code.as_deref(), c.category.as_deref());
    let (stop, _) = places::stop(lat, lon, lands, GROUND_REACH)?;
    let mut row = stop_json(stop);
    if stop.airport().is_some() {
        row["kind"] = json!("airport");
    }
    Some(row)
}

/// Where a leg ended. A helicopter's leg that was heard to touch down with nothing named,
/// as one stored before the heliports were known and one from the archive, ends at the
/// heliport or small airfield its last fix on the ground is at.
fn destination(f: &Flight) -> Option<Stop> {
    let touched_down = f.status == Status::Landed && f.landed_ms.is_some() && f.lands() == Lands::Anywhere;
    let found = || places::stop(f.last_lat, f.last_lon, Lands::Anywhere, GROUND_REACH).map(|(stop, _)| stop);
    f.dest_stop().or_else(|| touched_down.then(found).flatten().filter(|stop| stop.place().is_some()))
}

/// How a leg's landing is known. `observed`: a feed heard the touchdown, and `landed_ms` is
/// its time. `found`: the aircraft was heard on that airport's ground afterwards. `inferred`:
/// nobody heard it on the ground, and `landing_basis` says what the destination rests on.
/// Null for a leg that has not landed, and for one that came down nobody knows where.
fn landing(f: &Flight) -> Option<&'static str> {
    match (f.status, f.landed_ms, f.inferred, f.dest) {
        (Status::Landed, Some(_), ..) => Some("observed"),
        (Status::Landed, None, Some(_), _) => Some("inferred"),
        (Status::Landed, None, None, Some(_)) => Some("found"),
        _ => None,
    }
}

/// A flight leg, in every route that lists one. `predicted` is null unless the leg is in the
/// air and something says where it is going.
pub fn flight_json(f: &Flight, now_ms: i64) -> Value {
    let round5 = |v: f64| (v * 1e5).round() / 1e5;
    json!({
        "id": f.id(),
        "icao": f.icao,
        "callsign": f.callsign,
        "reg": f.reg,
        "type": f.type_code,
        "status": f.status.name(),
        "first_seen_ms": f.started_ms,
        "takeoff_ms": f.takeoff_ms,
        "takeoff_observed": f.takeoff_ms.is_some(),
        "landed_ms": f.landed_ms,
        "landing_observed": f.landed_ms.is_some(),
        "landing": landing(f),
        "landing_basis": f.inferred.filter(|_| f.status == Status::Landed).map(Inferred::name),
        "last_seen_ms": f.last_ms,
        "origin": f.origin_stop().map(stop_json),
        "destination": destination(f).map(stop_json),
        "predicted": f.prediction(now_ms).map(PredictedRow::of),
        "max_alt_ft": f.max_alt_ft,
        "distance_km": f.distance_km(),
        "touch_and_goes": f.touch_and_goes,
        "last": { "lat": round5(f.last_lat), "lon": round5(f.last_lon), "alt_ft": f.last_alt_ft },
    })
}

/// A stored leg as it is now. While a leg is in the air its row is as old as its take-off,
/// and memory holds where it has got to. A row still marked airborne that memory does not
/// hold was never closed, and reads as lost.
fn leg(t: &Tracker, row: FlightRow, now_ms: i64) -> Option<Flight> {
    let mut f = Flight::from_row(row, now_ms).filter(|f| !t.withholds(f.started_ms))?;
    match t.flights.latest(f.icao).filter(|held| held.started_ms == f.started_ms) {
        Some(held) => f = held.clone(),
        None if f.status == Status::Airborne => f.status = Status::Lost,
        None => {}
    }
    Some(f)
}

fn legs(t: &Tracker, rows: Vec<FlightRow>, now_ms: i64) -> Vec<Value> {
    rows.into_iter().filter_map(|r| leg(t, r, now_ms)).map(|f| flight_json(&f, now_ms)).collect()
}

/// `/v1/aircraft/{icao}/flights`: the stored legs of one aircraft, newest first.
/// `next_before_ms` is null here: `with_next` sets it for a page with another after it.
pub fn aircraft_flights(t: &Tracker, icao: Icao, rows: Vec<FlightRow>, now_ms: i64) -> Value {
    let flights = legs(t, rows, now_ms);
    json!({ "icao": icao, "now_ms": now_ms, "count": flights.len(), "next_before_ms": null, "flights": flights })
}

/// `/v1/callsign/{cs}/flights`: the stored legs flown under a callsign, newest first.
/// `callsigns` are the one asked for and those its flight number stands for.
pub fn callsign_flights(t: &Tracker, callsigns: &[String], rows: Vec<FlightRow>, now_ms: i64) -> Value {
    let flights = legs(t, rows, now_ms);
    json!({
        "callsign": callsigns.first(),
        "tried": callsigns,
        "now_ms": now_ms,
        "count": flights.len(),
        "next_before_ms": null,
        "flights": flights,
    })
}

/// What a reply that holds legs of adsb.lol's archive says about them, under `archive`: the
/// source every such leg names, and the notice its licence asks for.
pub(crate) fn archive_notice() -> Map<String, Value> {
    let Value::Object(notice) = json!({
        "source": archive::SOURCE,
        "licence": archive::LICENCE,
        "licence_url": archive::LICENCE_URL,
        "url": archive::DATABASE_URL,
        "notice": archive::NOTICE,
    }) else {
        unreachable!("an object")
    };
    notice
}

/// An archive leg in the shape of every other leg, with `source`. `None` for a row this
/// code does not know, and for one that has not ended: the importer hands on none.
fn archive_leg(row: FlightRow, now_ms: i64) -> Option<(Flight, Value)> {
    let f = Flight::from_row(row, now_ms).filter(|f| f.status != Status::Airborne)?;
    let mut json = flight_json(&f, now_ms);
    json["source"] = json!(archive::SOURCE);
    Some((f, json))
}

/// One page of a flight list: the newest `limit` legs of those this backend heard and those of
/// the archive together, and where the next page begins.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Page {
    /// The legs of the page this backend heard, newest first.
    pub heard: Vec<FlightRow>,
    /// The legs of the page from the archive, newest first.
    pub archive: Vec<FlightRow>,
    /// `before_ms` of the request for the page after this one. `None` when this is the last.
    pub next_before_ms: Option<i64>,
}

impl Page {
    /// Cuts a page from what the two tables hold before the cursor. Each list is that table's
    /// newest legs, newest first, read with one more than `limit`, so that a list which has
    /// more says so. The page is cut before anything is withheld or left out as the same
    /// flight: it may then show fewer than `limit` legs, and the cursor still moves past
    /// every leg it held.
    pub fn cut(mut heard: Vec<FlightRow>, mut archive: Vec<FlightRow>, limit: usize) -> Page {
        let mut starts: Vec<i64> = heard.iter().chain(&archive).map(|r| r.started_ms).collect();
        starts.sort_unstable_by_key(|ms| std::cmp::Reverse(*ms));
        if starts.len() <= limit {
            return Page { heard, archive, next_before_ms: None };
        }
        // Legs that began in the same millisecond as the last of the page come with it: the
        // next page begins before that time.
        let last = starts[limit.max(1) - 1];
        heard.retain(|r| r.started_ms >= last);
        archive.retain(|r| r.started_ms >= last);
        let more = starts.iter().any(|ms| *ms < last);
        Page { heard, archive, next_before_ms: more.then_some(last) }
    }

    /// The time the page's archive legs cover, first start to last end: the legs this backend
    /// heard in it are read to tell which archive legs are the same flights. `None` for a
    /// page without an archive leg.
    pub fn archive_span(&self) -> Option<(i64, i64)> {
        let from = self.archive.iter().map(|r| r.started_ms).min()?;
        Some((from, self.archive.iter().map(|r| r.last_ms).max()?))
    }
}

/// A flight list without the archive, with the cursor of its page: `before_ms` of the request
/// for the page after it, or null.
pub fn with_next(mut body: Value, next_before_ms: Option<i64>) -> Value {
    body["next_before_ms"] = json!(next_before_ms);
    body
}

/// The legs of a page in one list, newest first, and how many of them are the archive's. An
/// archive leg that overlaps a leg of the same aircraft that this backend heard is left out:
/// it is the same flight. `overlapping` are the legs this backend heard in the page's
/// `archive_span`, whichever page lists them.
fn with_archive(t: &Tracker, page: Page, overlapping: Vec<FlightRow>, now_ms: i64) -> (Vec<Value>, usize) {
    let known: Vec<Flight> = overlapping.into_iter().filter_map(|r| leg(t, r, now_ms)).collect();
    let same =
        |a: &Flight| known.iter().any(|h| h.icao == a.icao && h.started_ms <= a.last_ms && a.started_ms <= h.last_ms);
    let mut all: Vec<(i64, bool, Value)> = page
        .archive
        .into_iter()
        .filter_map(|r| archive_leg(r, now_ms))
        .filter(|(a, _)| !same(a))
        .map(|(a, json)| (a.started_ms, true, json))
        .collect();
    let heard = page.heard.into_iter().filter_map(|r| leg(t, r, now_ms));
    all.extend(heard.map(|h| (h.started_ms, false, flight_json(&h, now_ms))));
    all.sort_by_key(|(started_ms, ..)| std::cmp::Reverse(*started_ms));
    let count = all.iter().filter(|(_, archived, _)| *archived).count();
    (all.into_iter().map(|(.., json)| json).collect(), count)
}

fn put_archive(body: &mut Value, count: usize) {
    let mut notice = archive_notice();
    notice.insert("count".into(), json!(count));
    body["archive"] = Value::Object(notice);
}

/// `/v1/aircraft/{icao}/flights?archive=1`: a page of the aircraft's legs with those of the
/// archive among them, each of those with `source`, `archive` with the notice, and
/// `next_before_ms` for the page after it.
pub fn aircraft_flights_with_archive(
    t: &Tracker,
    icao: Icao,
    page: Page,
    overlapping: Vec<FlightRow>,
    now_ms: i64,
) -> Value {
    let next = page.next_before_ms;
    let (flights, count) = with_archive(t, page, overlapping, now_ms);
    let mut body = json!({
        "icao": icao,
        "now_ms": now_ms,
        "count": flights.len(),
        "next_before_ms": next,
        "flights": flights,
    });
    put_archive(&mut body, count);
    body
}

/// `/v1/callsign/{cs}/flights?archive=1`, as above.
pub fn callsign_flights_with_archive(
    t: &Tracker,
    callsigns: &[String],
    page: Page,
    overlapping: Vec<FlightRow>,
    now_ms: i64,
) -> Value {
    let next = page.next_before_ms;
    let (flights, count) = with_archive(t, page, overlapping, now_ms);
    let mut body = json!({
        "callsign": callsigns.first(),
        "tried": callsigns,
        "now_ms": now_ms,
        "count": flights.len(),
        "next_before_ms": next,
        "flights": flights,
    });
    put_archive(&mut body, count);
    body
}

/// `/v1/flights/{id}` for a leg of the archive: the leg with `source`, its track as it was
/// imported, and `archive` with the notice. `track` is the packed track as hex digits. No
/// step is `bridged`: the importer cuts with the simplifier that keeps a point every 5
/// minutes, so a longer step is a time adsb.lol did not hear the aircraft.
pub fn archive_flight(row: FlightRow, track: Option<&str>, now_ms: i64) -> Option<Value> {
    let (_, flight) = archive_leg(row, now_ms)?;
    let points = track.and_then(archive::from_hex).and_then(|bytes| archive::decode(&bytes)).unwrap_or_default();
    Some(json!({
        "now_ms": now_ms,
        "flight": flight,
        "points": points,
        "bridged": [],
        "archive": archive_notice(),
    }))
}

/// A row of `archive_days`.
#[derive(Clone, PartialEq, Debug, serde::Deserialize)]
pub struct ArchiveDayRow {
    pub day: i64,
    pub release: String,
    pub aircraft: i64,
    pub flights: i64,
    pub points: i64,
    pub track_bytes: i64,
    pub imported_ms: i64,
}

/// `/v1/archive`: which days of adsb.lol's archive were imported, oldest first, and the
/// notice. `from` and `to` are the first and the last day, null when there is none.
pub fn archive_days(rows: &[ArchiveDayRow], now_ms: i64) -> Value {
    let days: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "day": archive::day_name(r.day),
                "release": r.release,
                "aircraft": r.aircraft,
                "flights": r.flights,
                "points": r.points,
                "track_bytes": r.track_bytes,
                "imported_ms": r.imported_ms,
            })
        })
        .collect();
    let mut body = json!({
        "now_ms": now_ms,
        "from": rows.first().map(|r| archive::day_name(r.day)),
        "to": rows.last().map(|r| archive::day_name(r.day)),
        "count": days.len(),
        "flights": rows.iter().map(|r| r.flights).sum::<i64>(),
        "days": days,
    });
    body["archive"] = Value::Object(archive_notice());
    body
}

/// The times between which the stored track of a leg lies: from its first fix to its last,
/// or to now while its row says it is in the air, and then at most a day.
pub fn flight_track_window(row: &FlightRow, now_ms: i64) -> (i64, i64) {
    let to_ms = if row.status == 0 { now_ms.min(row.started_ms + DAY_MS) } else { row.last_ms };
    (row.started_ms, to_ms)
}

/// `/v1/flights/{id}`: one leg with its track, every point once, oldest first. The points
/// come from the stored segments and the open one in memory, cut to the leg. `None` when
/// there is no such leg.
pub fn flight(
    t: &Tracker,
    icao: Icao,
    started_ms: i64,
    row: Option<FlightRow>,
    segments: &[SegmentRow],
    now_ms: i64,
) -> Option<Value> {
    let f = match row {
        Some(row) => leg(t, row, now_ms)?,
        None => t.legs().find(|f| f.icao == icao && f.started_ms == started_ms)?.clone(),
    };
    let to_ms = if f.status == Status::Airborne { i64::MAX } else { f.last_ms };
    let mut points: Vec<(i64, Value)> = Vec::new();
    let mut bridged: Vec<i64> = Vec::new();
    for s in segments.iter().filter(|s| !t.withholds(s.started_ms)) {
        let (Value::Array(stored), steps) = s.read() else { continue };
        points.extend(stored.into_iter().filter_map(|p| Some((p.get(0)?.as_i64()?, p))));
        bridged.extend(steps);
    }
    if let Some(seg) = t.craft(icao).and_then(|c| c.segment.as_ref()).filter(|seg| !t.withholds(seg.started_ms)) {
        points.extend(seg.points().into_iter().map(|p| (p.t_ms, json!(p))));
    }
    points.retain(|(at, _)| (f.started_ms..=to_ms).contains(at));
    points.sort_by_key(|(at, _)| *at);
    points.dedup_by_key(|(at, _)| *at);
    // A step is still bridged when the leg holds both its ends.
    bridged.retain(|at| points.binary_search_by_key(at, |(t, _)| *t).is_ok_and(|i| i + 1 < points.len()));
    let points: Vec<Value> = points.into_iter().map(|(_, p)| p).collect();
    Some(json!({ "now_ms": now_ms, "flight": flight_json(&f, now_ms), "points": points, "bridged": bridged }))
}

/// Which list of an airport's board a request asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BoardKind {
    Arrivals,
    Departures,
    Ground,
}

impl BoardKind {
    const ALL: [BoardKind; 3] = [BoardKind::Arrivals, BoardKind::Departures, BoardKind::Ground];

    fn name(self) -> &'static str {
        match self {
            BoardKind::Arrivals => "arrivals",
            BoardKind::Departures => "departures",
            BoardKind::Ground => "ground",
        }
    }
}

/// When a leg left: its take-off, or when it was first heard.
fn left_ms(f: &Flight) -> i64 {
    f.takeoff_ms.unwrap_or(f.started_ms)
}

/// When a landed leg arrived: its landing, or when it was last heard.
fn arrived_ms(f: &Flight) -> i64 {
    f.landed_ms.unwrap_or(f.last_ms)
}

/// True when `airport` is the nearest one to a place on the ground and near enough to be
/// where it is.
fn on_the_ground_at(airport: AirportId, lat: f64, lon: f64) -> bool {
    let a = airport.get();
    distance_m(a.lat, a.lon, lat, lon) <= GROUND_AIRPORT_KM * 1000.0
        && airports::nearest(lat, lon, GROUND_AIRPORT_KM).is_some_and(|(id, _)| id == airport)
}

/// When an aircraft got to where it is on the ground at `airport`: parked, or else heard
/// there in the last 180 s. Vehicles and transmitters are left out. This runs for every
/// aircraft held, so it builds nothing.
fn on_the_ground_since(t: &Tracker, c: &Craft, airport: AirportId, now_ms: i64) -> Option<i64> {
    if c.class() != Class::Aircraft {
        return None;
    }
    let (lat, lon, since_ms) = match parked_stand(t, c, now_ms) {
        Some(stand) => (stand.anchor.0, stand.anchor.1, stand.since_ms),
        None => c.served().filter(|f| f.ground && is_live(c, now_ms)).map(|f| (f.lat, f.lon, f.at_ms))?,
    };
    on_the_ground_at(airport, lat, lon).then_some(since_ms)
}

/// The board's row of an aircraft that `on_the_ground_since` found.
fn ground_row(t: &Tracker, c: &Craft, now_ms: i64) -> Option<Value> {
    let names = |state: &str| {
        let mut row = Map::new();
        row.insert("icao".into(), json!(c.icao));
        row.insert("callsign".into(), json!(c.callsign));
        row.insert("reg".into(), json!(c.reg));
        row.insert("type".into(), json!(c.type_code));
        row.insert("category".into(), json!(c.category));
        row.insert("state".into(), json!(state));
        row
    };
    if let Some(stand) = parked_stand(t, c, now_ms) {
        let mut row = names("parked");
        row.insert("lat".into(), json!(stand.anchor.0));
        row.insert("lon".into(), json!(stand.anchor.1));
        row.insert("since_ms".into(), json!(stand.since_ms));
        row.insert("last_seen_ms".into(), json!(stand.last_seen_ms));
        return Some(Value::Object(row));
    }
    let f = c.served().filter(|f| f.ground && is_live(c, now_ms))?;
    let mut row = names("active");
    row.insert("lat".into(), json!(f.lat));
    row.insert("lon".into(), json!(f.lon));
    row.insert("last_seen_ms".into(), json!(f.at_ms));
    row.insert("gs_kt".into(), json!(f.gs_kt.map(round1)));
    Some(Value::Object(row))
}

/// `/v1/airports/{code}/board`: the legs that landed at an airport and those that left it,
/// of the last 12 hours and newest first, the legs in the air that are predicted to land
/// there, soonest first, and the aircraft on the ground there now. `kind` picks one list,
/// `arrivals` with `inbound` beside it, and `counts` always says how long each is before
/// `limit` cuts it.
///
/// No schedule is behind this. `arrivals` are the legs that landed. `inbound` are
/// predictions, from what the same callsign flew before or from its published route, and a
/// leg in it has no `destination`, only `predicted`.
///
/// `usual` is neither: it lists the flight numbers that usually leave and arrive in the next
/// hours and were not heard leaving, by what they did on the days before. See `habits`. A row
/// of `departures` says as `habit` how far the flight left from its usual time, when its
/// habit is tight enough to tell.
///
/// `counts` splits `arrivals` by how each landing is known, as the leg's own `landing`
/// says it: `arrivals_found` were found on the ground there after a touchdown nobody heard,
/// `arrivals_inferred` were never heard on the ground, and the rest were heard to touch down.
pub fn board(t: &Tracker, airport: AirportId, kind: Option<BoardKind>, limit: usize, now_ms: i64) -> Value {
    let mut arrivals: Vec<&Flight> =
        t.legs().filter(|f| f.dest == Some(airport) && f.status == Status::Landed).collect();
    arrivals.sort_unstable_by_key(|f| (std::cmp::Reverse(arrived_ms(f)), f.icao));
    let mut inbound: Vec<(Prediction, &Flight)> =
        t.legs().filter_map(|f| Some((f.prediction(now_ms).filter(|p| p.dest == airport)?, f))).collect();
    // Those with no arrival time last, the nearest of them first.
    inbound.sort_unstable_by_key(|(p, f)| (p.eta_ms.unwrap_or(i64::MAX), (p.remaining_km * 10.0) as i64, f.icao));
    let inbound: Vec<&Flight> = inbound.into_iter().map(|(_, f)| f).collect();
    let mut departures: Vec<&Flight> = t.legs().filter(|f| f.origin == Some(airport)).collect();
    departures.sort_unstable_by_key(|f| (std::cmp::Reverse(left_ms(f)), f.icao));
    let mut ground: Vec<(i64, &Craft)> =
        t.crafts().filter_map(|c| Some((on_the_ground_since(t, c, airport, now_ms)?, c))).collect();
    ground.sort_unstable_by_key(|(since_ms, c)| (std::cmp::Reverse(*since_ms), c.icao));
    // Only the rows listed are built: the rest are counted.
    let ground_rows = |limit: usize| -> Vec<Value> {
        let rows = ground.iter().take(limit).filter_map(|(_, c)| {
            let mut row = ground_row(t, c, now_ms)?;
            // The leg that brought it here, when that is its latest.
            let brought = t.leg(c.icao).filter(|f| f.dest == Some(airport) && f.status == Status::Landed);
            if let Some(f) = brought {
                row["flight"] = flight_json(f, now_ms);
            }
            Some(row)
        });
        rows.collect()
    };
    // Those taken to stand here that nobody hears on the ground, newest first: never in
    // `ground`, which is measured.
    let mut unheard: Vec<&InferredStand> = t.inferred(now_ms).filter(|s| s.airport == airport).collect();
    unheard.sort_unstable_by_key(|s| (std::cmp::Reverse(s.since_ms), s.icao));
    let unheard_rows = |limit: usize| -> Vec<Value> {
        let rows = unheard.iter().take(limit).map(|s| {
            let mut row = json!(InferredGround::of(s));
            row["state"] = json!("inferred");
            if let Some(f) = t.leg(s.icao).filter(|f| f.started_ms == s.started_ms) {
                row["flight"] = flight_json(f, now_ms);
            }
            row
        });
        rows.collect()
    };
    let mut body = Map::new();
    body.insert("now_ms".into(), json!(now_ms));
    body.insert("airport".into(), airport_json(airport));
    body.insert("window_ms".into(), json!(RECENT_MS));
    // By `landing`, which is what each row says of itself: the three add up to `arrivals`.
    let known = |how: &str| arrivals.iter().filter(|f| landing(f) == Some(how)).count();
    let counts = json!({
        "arrivals": arrivals.len(),
        "arrivals_found": known("found"),
        "arrivals_inferred": known("inferred"),
        "inbound": inbound.len(),
        "departures": departures.len(),
        "ground": ground.len(),
        "ground_inferred": unheard.len(),
    });
    body.insert("counts".into(), counts);
    let listed =
        |legs: Vec<&Flight>| json!(legs.into_iter().take(limit).map(|f| flight_json(f, now_ms)).collect::<Vec<_>>());
    let with_habit = |f: &Flight| {
        let mut row = flight_json(f, now_ms);
        if let Some(off) = habits::off(&t.flights.routes, f) {
            row["habit"] = json!({ "usual_ms": off.usual_ms, "off_min": off.off_min, "window_min": off.window_min });
        }
        row
    };
    for k in BoardKind::ALL.into_iter().filter(|k| kind.is_none_or(|only| only == *k)) {
        let list = match k {
            BoardKind::Arrivals => listed(std::mem::take(&mut arrivals)),
            BoardKind::Departures => json!(departures.iter().take(limit).map(|f| with_habit(f)).collect::<Vec<_>>()),
            BoardKind::Ground => json!(ground_rows(limit)),
        };
        body.insert(k.name().into(), list);
        if k == BoardKind::Arrivals {
            body.insert("inbound".into(), listed(inbound.clone()));
        }
        if k == BoardKind::Ground {
            body.insert("ground_inferred".into(), json!(unheard_rows(limit)));
        }
    }
    if kind != Some(BoardKind::Ground) {
        body.insert("usual".into(), usual_json(t, airport, kind, limit, now_ms));
    }
    Value::Object(body)
}

/// The board's `usual`: what usually leaves and arrives in the next hours, soonest first. Its
/// `counts` say how long each list is before `limit` cuts it.
fn usual_json(t: &Tracker, airport: AirportId, kind: Option<BoardKind>, limit: usize, now_ms: i64) -> Value {
    let usual = habits::usual(&t.flights.routes, t.legs(), airport, now_ms);
    let row = |(h, state): &(Habit, habits::State), arriving: bool| {
        let mut row = json!({
            "callsign": h.callsign.text(),
            "origin": airport_json(h.origin),
            "destination": h.dest.map(airport_json),
            "usual_ms": if arriving { h.arrival_ms() } else { Some(h.usual_ms()) },
            "window_min": h.window_min,
            "basis": "habit",
            "state": state.name(),
            "seen": h.days.seen,
            "of": h.days.of,
            "weekday": h.weekday.map(|w| json!({ "seen": w.seen, "of": w.of })),
            "days_utc": h.days_utc(),
            "last_left_ms": h.last_left_ms(),
        });
        if arriving {
            row["usual_departure_ms"] = json!(h.usual_ms());
        }
        row
    };
    let mut body = json!({
        "basis": "habit",
        "ahead_ms": habits::AHEAD_MS,
        "counts": { "departures": usual.departures.len(), "arrivals": usual.arrivals.len() },
        "departures_heard": usual.departures_heard,
        "arrivals_heard": usual.arrivals_heard,
    });
    for (k, rows) in [(BoardKind::Departures, &usual.departures), (BoardKind::Arrivals, &usual.arrivals)] {
        if kind.is_none_or(|only| only == k) {
            let arriving = k == BoardKind::Arrivals;
            body[k.name()] = json!(rows.iter().take(limit).map(|r| row(r, arriving)).collect::<Vec<_>>());
        }
    }
    body
}

fn km_between(a: AirportId, b: AirportId) -> f64 {
    let (a, b) = (a.get(), b.get());
    (great_circle_m(a.lat, a.lon, b.lat, b.lon) / 100.0).round() / 10.0
}

/// `/v1/routes/{callsign}`: the routes this backend saw the callsign fly in the last 30 days,
/// newest first, each with the legs counted since it was first learned, and what VRS standing
/// data publishes for it. `callsigns` are the one asked for and those its flight number
/// stands for. A route is what was flown, not a schedule.
///
/// The published route is given twice. `standing` has one row per step between two airports
/// of the table, in the route's order. `standing_routes` has one row per callsign with every
/// stop in order, the ones the table lacks by their ident alone: a client that draws the
/// route as `A → B → A` reads it from there and joins nothing.
pub fn callsign_routes(t: &Tracker, callsigns: &[String], now_ms: i64) -> Value {
    let learned = &t.flights.routes;
    let mut seen: Vec<Callsign> = Vec::new();
    let mut rows: Vec<Value> = Vec::new();
    let mut published: Vec<Value> = Vec::new();
    let mut whole: Vec<Value> = Vec::new();
    for callsign in callsigns.iter().filter_map(|c| Callsign::parse(c)) {
        if seen.contains(&callsign) {
            continue;
        }
        seen.push(callsign);
        let text = callsign.text();
        let mut flown: Vec<&routes::Route> = learned.of(callsign).iter().collect();
        flown.sort_by_key(|r| (std::cmp::Reverse(r.last_ms()), r.origin(), r.dest));
        for r in flown {
            let (share, predicts) = learned.share_of(r, now_ms);
            if share <= 0.0 {
                continue;
            }
            rows.push(json!({
                "callsign": text,
                "origin": airport_json(r.origin()),
                "destination": airport_json(r.dest),
                "observations": r.seen,
                "last_seen_ms": r.last_ms(),
                "share": (f64::from(share) * 100.0).round() / 100.0,
                "predicts": predicts,
                "typical_duration_s": r.typical_duration_s(),
                "typical_departure_utc_min": r.typical_departure_min(),
                "days_utc": r.days(),
                "distance_km": km_between(r.origin(), r.dest),
            }));
        }
        for (from, to) in standing::steps(&text) {
            published.push(json!({
                "callsign": text,
                "origin": airport_json(from),
                "destination": airport_json(to),
                "distance_km": km_between(from, to),
            }));
        }
        let stops = standing::stops(&text);
        if !stops.is_empty() {
            let stops: Vec<Value> = stops
                .iter()
                .map(|s| match s.airport {
                    Some(id) => airport_json(id),
                    None => json!({ "icao": s.ident, "iata": null, "lat": null, "lon": null }),
                })
                .collect();
            whole.push(json!({ "callsign": text, "stops": stops }));
        }
    }
    json!({
        "callsign": callsigns.first(),
        "tried": callsigns,
        "now_ms": now_ms,
        "window_ms": routes::EXPIRE_MS,
        "count": rows.len(),
        "routes": rows,
        "standing_as_of": standing::as_of(),
        "standing": published,
        "standing_routes": whole,
    })
}

/// `/v1/airports/{code}/routes`: where the legs that left an airport landed, on the routes
/// flown in the last 30 days, the most flown lately first: a route map of what was seen.
/// Only the legs of airline callsigns count, as in `routes`. A route's count runs from when
/// it was first learned, so the order is by `Route::weight_at`, where a leg counts half for
/// every week of its age: a year of one daily flight does not outrank ten a day this month.
pub fn airport_routes(t: &Tracker, airport: AirportId, limit: usize, now_ms: i64) -> Value {
    // Destination: legs, callsigns, last seen, weight now.
    let mut to: std::collections::BTreeMap<AirportId, (u32, u32, i64, f32)> = std::collections::BTreeMap::new();
    for r in
        t.flights.routes.all().iter().filter(|r| r.origin() == airport && now_ms - r.last_ms() <= routes::EXPIRE_MS)
    {
        let entry = to.entry(r.dest).or_default();
        entry.0 += u32::from(r.seen);
        entry.1 += 1;
        entry.2 = entry.2.max(r.last_ms());
        entry.3 += r.weight_at(now_ms);
    }
    let observations: u32 = to.values().map(|e| e.0).sum();
    let mut rows: Vec<(AirportId, (u32, u32, i64, f32))> = to.into_iter().collect();
    rows.sort_by(|a, b| b.1.3.total_cmp(&a.1.3).then(b.1.0.cmp(&a.1.0)).then(a.0.cmp(&b.0)));
    let count = rows.len();
    let rows: Vec<Value> = rows
        .into_iter()
        .take(limit)
        .map(|(dest, (legs, callsigns, last_ms, _))| {
            json!({
                "destination": airport_json(dest),
                "observations": legs,
                "callsigns": callsigns,
                "last_seen_ms": last_ms,
                "distance_km": km_between(airport, dest),
            })
        })
        .collect();
    json!({
        "now_ms": now_ms,
        "airport": airport_json(airport),
        "window_ms": routes::EXPIRE_MS,
        "count": count,
        "observations": observations,
        "routes": rows,
    })
}

/// `/v1/stats`: what the backend holds now, how each feed is doing, the legs of today, and
/// the airports with the most take-offs and landings in the last hour.
pub fn stats(t: &Tracker, now_ms: i64) -> Value {
    let (mut live, mut airborne, mut parked) = (0usize, 0usize, 0usize);
    let mut served_by = [0usize; SourceId::COUNT];
    for c in t.crafts() {
        if let Some(f) = c.served().filter(|_| is_live(c, now_ms)) {
            live += 1;
            airborne += usize::from(!f.ground);
            served_by[f.source.index()] += 1;
        }
        parked += usize::from(parked_stand(t, c, now_ms).is_some() && c.class() == Class::Aircraft);
    }
    let feeds: Vec<Value> = SourceId::ALL
        .iter()
        .map(|&s| {
            let (sch, h) = (t.schedule(s), t.hour_stats(s));
            json!({
                "src": s,
                "ok": sch.failures == 0 && sch.last_ok_ms.is_some(),
                "last_ok_ms": sch.last_ok_ms,
                "failures": sch.failures,
                "last_error": sch.last_error,
                "last_error_ms": sch.last_error_ms,
                "next_due_ms": sch.next_due_ms,
                "live": served_by[s.index()],
                "hour": { "hour_ms": h.hour_ms, "polls": h.polls, "errors": h.errors, "fixes": h.fixes },
            })
        })
        .collect();
    let since = now_ms - BUSIEST_WINDOW_MS;
    let mut moved: std::collections::HashMap<AirportId, (u32, u32)> = std::collections::HashMap::new();
    let mut in_the_air = 0usize;
    let estimated = estimated_rows(t, now_ms, |_, _| true).len();
    // The legs in the air with a prediction, by `Basis::ALL`.
    let mut predicted = [0usize; 2];
    for f in t.legs() {
        in_the_air += usize::from(f.status == Status::Airborne);
        if let Some(p) = f.prediction(now_ms) {
            predicted[p.basis as usize] += 1;
        }
        if let Some(a) = f.origin.filter(|_| left_ms(f) >= since) {
            moved.entry(a).or_default().0 += 1;
        }
        if let Some(a) = f.dest.filter(|_| f.status == Status::Landed && arrived_ms(f) >= since) {
            moved.entry(a).or_default().1 += 1;
        }
    }
    let mut busiest: Vec<(AirportId, u32, u32)> = moved.into_iter().map(|(a, (d, l))| (a, d, l)).collect();
    busiest.sort_unstable_by_key(|&(a, d, l)| (std::cmp::Reverse(d + l), a));
    let busiest: Vec<Value> = busiest
        .into_iter()
        .take(BUSIEST_MAX)
        .map(|(a, departures, arrivals)| {
            let mut row = airport_json(a);
            row["departures"] = json!(departures);
            row["arrivals"] = json!(arrivals);
            row["movements"] = json!(departures + arrivals);
            row
        })
        .collect();
    json!({
        "now_ms": now_ms,
        "tracked": t.crafts().count(),
        "live": live,
        "airborne": airborne,
        "on_ground": live - airborne,
        "parked": parked,
        "estimated": estimated,
        "flights": {
            "today": t.flights.opened_today(now_ms),
            "day_start_ms": now_ms - now_ms.rem_euclid(DAY_MS),
            "airborne": in_the_air,
        },
        "predictions": {
            "routes": t.flights.routes.len(),
            "airborne": {
                "learned": predicted[Basis::Learned as usize],
                "standing": predicted[Basis::Standing as usize],
                "none": in_the_air - predicted[0] - predicted[1],
            },
            "since_start": {
                "learned": t.flights.score(Basis::Learned),
                "standing": t.flights.score(Basis::Standing),
            },
            "accuracy": accuracy_json(&t.flights.accuracy, week_start(now_ms), |_| true),
        },
        "habits": habits_json(t, now_ms),
        "feeds": feeds,
        "busiest_window_ms": BUSIEST_WINDOW_MS,
        "busiest_airports": busiest,
    })
}

/// How the flights turned out that were listed as due by their habit, by the days of
/// `accuracy`. See `habits::Watch`.
fn habits_json(t: &Tracker, now_ms: i64) -> Value {
    let from_ms = week_start(now_ms);
    let n = t.flights.watch.since(from_ms);
    let count = |v: i64| u32::try_from(v).unwrap_or(0);
    json!({
        "from_ms": from_ms,
        "listed": n.listed,
        "in_window": n.in_window,
        "outside": n.outside,
        "unheard": n.unheard,
        "share": share(count(n.in_window), count(n.listed)),
    })
}

/// The days `predictions.accuracy` of `/v1/stats` covers: today and the six before.
pub const ACCURACY_WINDOW_MS: i64 = 7 * DAY_MS;
/// How many days `/v1/stats/predictions` lists one by one.
const ACCURACY_DAYS: i64 = 30;

/// 00:00 UTC six days before today.
fn week_start(now_ms: i64) -> i64 {
    now_ms - now_ms.rem_euclid(DAY_MS) - (ACCURACY_WINDOW_MS - DAY_MS)
}

fn share(part: u32, of: u32) -> Value {
    if of == 0 { Value::Null } else { json!((f64::from(part) / f64::from(of) * 1000.0).round() / 1000.0) }
}

/// One tally: how many legs were scored, how many landed where predicted, and how far the
/// arrival times of those were from the landing.
fn tally_json(t: &Tally) -> Value {
    let mean = |sum: f64| if t.eta_n == 0 { Value::Null } else { json!((sum / f64::from(t.eta_n)).round() as i64) };
    json!({
        "flights": t.n,
        "right": t.right,
        "share": share(t.right, t.n),
        "eta": {
            "flights": t.eta_n,
            "within_5_min": t.eta_5,
            "within_10_min": t.eta_10,
            "within_20_min": t.eta_20,
            "within_10_min_share": share(t.eta_10, t.eta_n),
            "mean_abs_error_s": mean(t.eta_abs_s as f64),
            "mean_error_s": mean(t.eta_bias_s as f64),
        },
    })
}

/// The tallies of the days from `from_ms` on that `keep` takes, at each checkpoint, and the
/// legs that were never predicted. `first` counts only the legs that were given a prediction,
/// so `flights` is those and the unpredicted together, and `predicted_share` the share of
/// them that were given one: what "right for 97%" is 97% of.
fn accuracy_json(scores: &Scores, from_ms: i64, keep: impl Fn(&Entry) -> bool) -> Value {
    let at = |c: Checkpoint| scores.total(from_ms, |e| e.checkpoint == c && e.source != Source::None && keep(e));
    let unpredicted = scores.total(from_ms, |e| e.source == Source::None && keep(e)).n;
    let first = at(Checkpoint::First);
    json!({
        "from_ms": from_ms,
        "flights": first.n + unpredicted,
        "unpredicted": unpredicted,
        "predicted_share": share(first.n, first.n + unpredicted),
        "first": tally_json(&first),
        "half_hour": tally_json(&at(Checkpoint::HalfHour)),
    })
}

/// `accuracy_json` with each source apart, and under it each confidence bucket.
fn accuracy_by_source(scores: &Scores, from_ms: i64, buckets: bool, keep: impl Fn(&Entry) -> bool) -> Value {
    let mut body = accuracy_json(scores, from_ms, &keep);
    let sources: Vec<Value> = [Source::Learned, Source::Standing]
        .into_iter()
        .map(|source| {
            let mut row = accuracy_json(scores, from_ms, |e| e.source == source && keep(e));
            let o = row.as_object_mut().expect("an object");
            for key in ["from_ms", "flights", "unpredicted", "predicted_share"] {
                o.remove(key);
            }
            let mut out = json!({ "source": source.name() });
            out.as_object_mut().expect("an object").append(o);
            if buckets {
                let mut held: Vec<u8> = scores
                    .entries()
                    .filter(|e| e.day_ms >= from_ms && e.source == source && keep(e))
                    .map(|e| e.bucket)
                    .collect();
                held.sort_unstable();
                held.dedup();
                let rows: Vec<Value> = held
                    .into_iter()
                    .map(|b| {
                        let at = |c: Checkpoint| {
                            scores
                                .total(from_ms, |e| e.checkpoint == c && e.source == source && e.bucket == b && keep(e))
                        };
                        json!({
                            "bucket": score::bucket_name(source, b),
                            "first": tally_json(&at(Checkpoint::First)),
                            "half_hour": tally_json(&at(Checkpoint::HalfHour)),
                        })
                    })
                    .collect();
                out["buckets"] = json!(rows);
            }
            out
        })
        .collect();
    body["sources"] = json!(sources);
    body
}

/// `/v1/stats/predictions`: how the predictions of the legs heard to land turned out, today,
/// over the last 7 days and over everything kept, by source and confidence bucket, then day
/// by day, and the latest misses. See `score`.
pub fn prediction_stats(t: &Tracker, now_ms: i64) -> Value {
    let scores = &t.flights.accuracy;
    let today = now_ms - now_ms.rem_euclid(DAY_MS);
    let first_day = scores.entries().map(|e| e.day_ms).min().unwrap_or(today);
    let days: Vec<Value> = (0..ACCURACY_DAYS)
        .map(|back| today - back * DAY_MS)
        .filter(|day| *day >= first_day)
        .map(|day| {
            let mut row = accuracy_by_source(scores, day, false, |e| e.day_ms == day);
            let o = row.as_object_mut().expect("an object");
            o.remove("from_ms");
            let mut out = json!({ "day_ms": day });
            out.as_object_mut().expect("an object").append(o);
            out
        })
        .collect();
    let airport = |ident: &Option<String>| ident.as_deref().and_then(airports::find_ident).map(airport_json);
    let misses: Vec<Value> = scores
        .misses()
        .map(|m| {
            let icao = Icao(u32::try_from(m.icao).unwrap_or(0));
            let source = [Source::Learned, Source::Standing].into_iter().find(|s| s.name() == m.source);
            json!({
                "id": format!("{icao}-{}", m.started_ms),
                "icao": icao,
                "callsign": m.callsign,
                "checkpoint": m.checkpoint,
                "predicted_ms": m.at_ms,
                "landed_ms": m.landed_ms,
                "source": m.source,
                "bucket": source.map(|s| score::bucket_name(s, u8::try_from(m.bucket).unwrap_or(0))),
                "origin": airport(&m.origin),
                "predicted": airport(&Some(m.predicted.clone())),
                "actual": airport(&m.actual),
                "eta_error_s": m.eta_error_s,
            })
        })
        .collect();
    json!({
        "now_ms": now_ms,
        "retain_ms": score::RETAIN_MS,
        "half_hour_ms": [score::BEFORE_MS, score::BEFORE_MAX_MS],
        "today": accuracy_by_source(scores, today, true, |_| true),
        "week": accuracy_by_source(scores, week_start(now_ms), true, |_| true),
        "all": accuracy_by_source(scores, first_day, true, |_| true),
        "days": days,
        "misses": misses,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feeds::parse_adsbfi;
    use crate::model::Report;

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
        assert_eq!(route("GET", "/v1/views", &[], now), Ok(Route::Views));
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
        // The reply as it is sent, written without the tree, is the tree's text.
        assert_eq!(serde_json::to_string(&aircraft_list(&t, &[WORLD], now)).unwrap(), all.to_string());
        assert_eq!(all["count"], 25);
        let heathrow = aircraft(&t, &parse_bbox(Some("-0.5,51.45,-0.4,51.5")).unwrap(), now);
        let row = heathrow["aircraft"].as_array().unwrap().iter().find(|r| r["icao"] == "40649f").unwrap();
        let keys: Vec<&str> = row.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "icao", "callsign", "reg", "type", "lat", "lon", "alt_ft", "ground", "gs_kt", "track", "fix_ms", "src",
                "kind", "err_m", "sources", "agree", "conflict", "state", "since_ms", "squawk",
            ]
        );
        assert_eq!(row["squawk"], "2000");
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

    #[test]
    fn v2_routes_take_the_apps_urls() {
        let now = 1_800_000_000_000;
        let get = |path: &str| route("GET", path, &[], now);
        // The app sends `%.3f/%.3f/%.0f`, with the radius between 5 and 250 nm.
        let Ok(Route::V2Point { lat, lon, radius_nm, boxes, .. }) = get("/v2/point/51.470/-0.454/120") else {
            panic!("a point route")
        };
        assert_eq!((lat, lon, radius_nm), (51.47, -0.454, 120.0));
        // 120 nm is 2° of latitude, and about 3.2° of longitude each way at 51.5°.
        let &[b] = boxes.as_slice() else { panic!("{boxes:?}") };
        assert!((b[1] - 49.47).abs() < 0.01 && (b[3] - 53.47).abs() < 0.01, "{b:?}");
        assert!((b[2] - b[0] - 6.42).abs() < 0.02, "{b:?}");
        let Ok(Route::V2Point { boxes, .. }) = get("/v2/point/0/179.5/60") else { panic!() };
        let &[east, west] = boxes.as_slice() else { panic!("{boxes:?}") };
        assert_eq!((east[2], west[0]), (180.0, -180.0));
        assert!((east[0] - 178.5).abs() < 0.01 && (west[2] + 179.5).abs() < 0.01, "{boxes:?}");
        let Ok(Route::V2Point { boxes, .. }) = get("/v2/point/89.5/10/60") else { panic!() };
        assert_eq!(boxes, [[-180.0, 89.5 - (60.0 * M_PER_NM / EARTH_RADIUS_M).to_degrees(), 180.0, 90.0]]);

        assert_eq!(
            get("/v2/hex/4CA7B5,zzzzzz,4ca7b5,~40649f,40649f"),
            Ok(Route::V2Hex { icaos: vec![Icao(0x4ca7b5), Icao(0x40649f)] })
        );
        assert_eq!(get("/v2/hex/zzzzzz"), Ok(Route::V2Hex { icaos: vec![] }));
        // Parked vehicles and transmitters are asked for with `vehicles=1`.
        let vehicles =
            |path: &str, value: &str| match route("GET", path, &q(&[("q", "GND1"), ("vehicles", value)]), now) {
                Ok(
                    Route::V2Point { vehicles, .. }
                    | Route::Stationary { vehicles, .. }
                    | Route::Search { vehicles, .. },
                ) => Ok(vehicles),
                other => Err(other),
            };
        for path in ["/v2/point/51.47/-0.45/5", "/v1/stationary", "/v1/search"] {
            assert_eq!((vehicles(path, "1"), vehicles(path, "0")), (Ok(true), Ok(false)), "{path}");
            assert_eq!(vehicles(path, "yes"), Err(Err(bad("vehicles must be 0 or 1"))), "{path}");
        }
        assert!(matches!(get("/v2/point/51.47/-0.45/5"), Ok(Route::V2Point { vehicles: false, .. })));
        assert_eq!(get("/v2/callsign/BAW5GU"), Ok(Route::V2Callsign { callsign: "BAW5GU".into() }));
        assert_eq!(get("/v2/reg/G-EUYK"), Ok(Route::V2Reg { reg: "G-EUYK".into() }));

        let err = |path: &str| get(path).unwrap_err();
        for (path, message) in [
            ("/v2/point/91/0/10", "lat must be a number within ±90"),
            ("/v2/point/x/0/10", "lat must be a number within ±90"),
            ("/v2/point/0/-180.5/10", "lon must be a number within ±180"),
            ("/v2/point/0/inf/10", "lon must be a number within ±180"),
            ("/v2/point/0/0/0", "radius must be nautical miles, above 0 and at most 250"),
            ("/v2/point/0/0/251", "radius must be nautical miles, above 0 and at most 250"),
            ("/v2/point/0/0/NaN", "radius must be nautical miles, above 0 and at most 250"),
        ] {
            assert_eq!(err(path), bad(message), "{path}");
        }
        assert_eq!(err("/v2/point/0/0").status, 404);
        assert_eq!(err("/v2/hex").status, 404);
        assert_eq!(err("/v2/callsign/A/B").status, 404);
        assert_eq!(route("POST", "/v2/point/0/0/10", &[], now).unwrap_err().status, 405);
    }

    /// What the app's `parseFeed` in `FeedJson.kt` takes from one `ac` row, with its
    /// fallbacks, after checking each field has adsb.lol's JSON type.
    #[derive(Debug, PartialEq)]
    struct AppRow {
        hex: String,
        callsign: String,
        lat: f64,
        lon: f64,
        alt_ft: f64,
        gs_kt: f64,
        track: f64,
        type_code: String,
        reg: String,
        category: String,
        seen_pos: f64,
        parked_since: i64,
    }

    fn app_rows(body: &Value) -> Vec<AppRow> {
        assert!(body["now"].is_i64(), "now is Unix milliseconds");
        let ac = body["ac"].as_array().expect("an `ac` array");
        assert_eq!(body["total"], ac.len());
        ac.iter()
            .map(|row| {
                let row = row.as_object().unwrap();
                for (k, v) in row {
                    let ok = match k.as_str() {
                        "hex" | "flight" | "r" | "t" | "category" => v.as_str().is_some_and(|s| !s.is_empty()),
                        "class" => v == "vehicle" || v == "obstacle",
                        "squawk" => v.as_str().is_some_and(|s| s.len() == 4),
                        "emergency" => v.as_str().is_some_and(|s| crate::model::Emergency::from_readsb(s).is_some()),
                        "alt_baro" => v == "ground" || v.is_i64(),
                        "gs" | "track" | "lat" | "lon" | "seen_pos" | "dst" | "dir" => v.is_f64() || v.is_i64(),
                        "mag_heading" | "true_heading" | "nav_heading" | "mach" => v.is_f64() || v.is_i64(),
                        "baro_rate" | "geom_rate" | "alt_geom" | "ias" | "tas" | "nav_altitude_mcp" | "wd" | "ws"
                        | "oat" | "tat" => v.is_i64(),
                        "lastPosition" => v.is_object(),
                        "parked_since" => v.is_i64(),
                        "parked_at" => v["icao"].is_string() && v["kind"].is_string(),
                        _ => false,
                    };
                    assert!(ok, "{k}: {v}");
                }
                let text = |k: &str| row.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
                let num = |k: &str| row.get(k).and_then(Value::as_f64);
                let pos = if row.contains_key("lat") && row.contains_key("lon") {
                    row
                } else {
                    row["lastPosition"].as_object().unwrap()
                };
                let alt_ft = match row.get("alt_baro") {
                    Some(v) if v == "ground" => 0.0,
                    Some(v) => v.as_f64().unwrap(),
                    None => num("alt_geom").unwrap_or(0.0),
                };
                AppRow {
                    hex: text("hex").to_lowercase(),
                    callsign: text("flight"),
                    lat: pos["lat"].as_f64().unwrap(),
                    lon: pos["lon"].as_f64().unwrap(),
                    alt_ft,
                    gs_kt: num("gs").unwrap_or(0.0),
                    track: num("track").or(num("true_heading")).unwrap_or(0.0),
                    type_code: text("t"),
                    reg: text("r"),
                    category: text("category"),
                    seen_pos: pos.get("seen_pos").and_then(Value::as_f64).unwrap_or(0.0),
                    parked_since: row.get("parked_since").and_then(Value::as_i64).unwrap_or(0),
                }
            })
            .collect()
    }

    pub(super) fn london() -> (Tracker, i64) {
        let body =
            std::fs::read_to_string(format!("{}/tests/fixtures/lon-adsbfi.json", env!("CARGO_MANIFEST_DIR"))).unwrap();
        // The fixture's own `now`, so `seen_pos` comes back as adsb.fi gave it.
        let now = 1_795_826_476_001;
        let mut t = Tracker::new();
        t.ingest(parse_adsbfi(&body).unwrap(), now);
        t.settle(now);
        (t, now)
    }

    #[test]
    fn v2_point_answers_in_adsb_lols_shape() {
        let (t, now) = london();
        let wide = v2_point(&t, 51.47, -0.4543, 250.0, false, now);
        assert_eq!(wide["total"], 25, "the whole fixture lies within 100 nm");
        assert_eq!(app_rows(&wide).len(), 25);
        let keys: Vec<&str> = wide.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            ["ac", "msg", "now", "total", "ctime", "airports", "estimated", "inferred", "airports_inferred"]
        );
        // Heathrow's three aircraft and Gatwick's two, as their boards count them.
        let grounds: Vec<(&str, u64, u64)> = wide["airports"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| (a["icao"].as_str().unwrap(), a["parked"].as_u64().unwrap(), a["moving"].as_u64().unwrap()))
            .collect();
        assert_eq!(grounds, [("EGKK", 0, 2), ("EGLL", 0, 3), ("EGSS", 0, 2)]);
        assert_eq!(wide["now"], now);

        let heathrow = v2_point(&t, 51.47, -0.4543, 5.0, false, now);
        let rows = app_rows(&heathrow);
        let hexes: Vec<&str> = rows.iter().map(|r| r.hex.as_str()).collect();
        assert_eq!(hexes, ["40649f", "407994", "4081bc", "424a66", "42584b", "42584c", "425957"]);
        let ac = heathrow["ac"].as_array().unwrap();
        let baw = &ac[0];
        let keys: Vec<&str> = baw.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "hex",
                "flight",
                "r",
                "t",
                "category",
                "alt_baro",
                "gs",
                "squawk",
                "emergency",
                "lat",
                "lon",
                "seen_pos",
                "dst",
                "dir"
            ]
        );
        assert_eq!((&baw["squawk"], &baw["emergency"]), (&json!("2000"), &json!("none")));
        assert_eq!(baw["alt_baro"], "ground");
        assert_eq!(
            rows[0],
            AppRow {
                hex: "40649f".into(),
                callsign: "BAW5GU".into(),
                lat: 51.472914,
                lon: -0.480347,
                alt_ft: 0.0,
                gs_kt: 0.0,
                track: 0.0,
                type_code: "A320".into(),
                reg: "G-EUYK".into(),
                category: "A3".into(),
                seen_pos: 0.63,
                parked_since: 0,
            }
        );
        assert_eq!((baw["dst"].as_f64().unwrap(), baw["dir"].as_f64().unwrap()), (0.99, 280.2));
        let east = &ac[4];
        assert_eq!(
            (east["hex"].as_str(), east["dst"].as_f64(), east["dir"].as_f64()),
            (Some("42584b"), Some(0.274), Some(82.7))
        );
        // No callsign or category in the feed: `flight` and `category` are left out, and the
        // app reads "".
        assert!(!east.as_object().unwrap().contains_key("flight"));
        assert!(!east.as_object().unwrap().contains_key("category"));
        // A flying one has a number for `alt_baro`, and its speed and track.
        let flying = app_rows(&wide).into_iter().find(|r| r.hex == "407477").unwrap();
        assert_eq!(
            (flying.alt_ft, flying.gs_kt, flying.track, flying.callsign.as_str()),
            (250.0, 116.0, 89.0, "NPT3E")
        );
        // What it reports besides, under readsb's names and in its units.
        let npt = wide["ac"].as_array().unwrap().iter().find(|r| r["hex"] == "407477").unwrap();
        let fields = ["squawk", "emergency", "baro_rate", "geom_rate", "alt_geom", "mag_heading", "true_heading"];
        assert_eq!(
            fields.map(|k| npt[k].clone()),
            [json!("7643"), json!("none"), json!(-832), json!(-768), json!(625), json!(94.4), json!(95.1)]
        );
        let fields = ["ias", "mach", "nav_altitude_mcp", "nav_heading"];
        assert_eq!(fields.map(|k| npt[k].clone()), [json!(129), json!(0.196), json!(3008), json!(94.2)]);
        // The feed gave no true airspeed, wind or temperature, so there is none.
        for k in ["tas", "wd", "ws", "oat", "tat"] {
            assert!(!npt.as_object().unwrap().contains_key(k), "{k}");
        }
    }

    #[test]
    fn views_list_cells_but_not_the_points_requested() {
        let mut t = Tracker::new();
        let now = 1_800_000_000_000;
        let point = route("GET", "/v2/point/40.723/-73.987/50", &[], now).unwrap();
        let (boxes, circle) = point.view().unwrap();
        t.note_view(boxes, circle, now);
        let body = views(&t, now + 1_000);
        assert_eq!(body["active_views"], 1);
        let cells = body["cells"].as_array().unwrap();
        assert_eq!(cells.len(), 4, "a 50 nm circle about 40.7 N 74 W overlaps four 2° cells");
        for c in cells {
            let keys: Vec<&str> = c.as_object().unwrap().keys().map(String::as_str).collect();
            assert_eq!(keys, ["lat", "lon", "weight", "active"]);
            assert_eq!((c["lat"].as_f64().unwrap() % 2.0).abs(), 1.0, "a cell centre");
            assert_eq!(c["active"], true);
        }
        assert!(!body.to_string().contains("40.723"));
    }

    #[test]
    fn v2_lookups_drop_aircraft_that_are_not_live() {
        let (t, now) = london();
        let at = |dt_ms: i64| {
            let body = v2_hex(&t, &[Icao(0x40649f), Icao(0x4ca7b5), Icao(0x407477)], now + dt_ms);
            (body["total"].as_u64().unwrap(), app_rows(&body))
        };
        let (n, rows) = at(0);
        assert_eq!(
            (n, rows[0].hex.as_str(), rows[1].hex.as_str()),
            (2, "40649f", "407477"),
            "asked order, unknown left out"
        );

        // Past 60 s the position moves to `lastPosition`, as readsb does, and area queries
        // skip it. The app reads it from there.
        let (_, rows) = at(61_000);
        assert_eq!((rows[0].lat, rows[0].lon, rows[0].seen_pos), (51.472914, -0.480347, 61.63));
        let body = v2_hex(&t, &[Icao(0x40649f)], now + 61_000);
        let row = body["ac"][0].as_object().unwrap();
        assert!(!row.contains_key("lat") && row["lastPosition"]["seen_pos"] == 61.63, "{row:?}");
        assert_eq!(v2_point(&t, 51.47, -0.4543, 250.0, false, now + 61_000)["total"], 0);

        // Not live: an empty `ac`, which the app treats as not found and parks favourites.
        let gone = v2_hex(&t, &[Icao(0x40649f)], now + LIVE_MAX_AGE_MS + 1_000);
        assert_eq!(gone["ac"], json!([]));
        assert_eq!(gone["total"], 0);

        let by_callsign = v2_callsign(&t, "baw5gu", now);
        assert_eq!(app_rows(&by_callsign).iter().map(|r| r.hex.as_str()).collect::<Vec<_>>(), ["40649f"]);
        let by_reg = v2_reg(&t, "G-EUYK", now);
        assert_eq!(app_rows(&by_reg).iter().map(|r| r.hex.as_str()).collect::<Vec<_>>(), ["40649f"]);
        assert_eq!(v2_reg(&t, "G-EUYK", now + LIVE_MAX_AGE_MS + 1_000)["total"], 0);
        assert_eq!(v2_callsign(&t, "NOPE1", now)["ac"], json!([]));
    }

    #[test]
    fn emergencies_list_live_aircraft_with_an_emergency_squawk_or_status() {
        let (mut t, now) = london();
        assert_eq!(route("GET", "/v1/emergencies", &[], now), Ok(Route::Emergencies));
        assert_eq!(emergencies(&t, now), json!({ "now_ms": now, "count": 0, "aircraft": [] }));
        let fixes = parse_adsbfi(
            &json!({ "now": now + 5_000, "ac": [
                // Squawking 7700 while the status still reads none, 7600 over MLAT with no
                // status, a medical flight by its status alone, and a normal flight.
                { "hex": "4ca001", "flight": "EIN1AB", "lat": 53.0, "lon": -6.0, "seen_pos": 1.0, "alt_baro": 9000,
                  "squawk": "7700", "emergency": "none", "baro_rate": -2500 },
                { "hex": "4ca002", "lat": 53.1, "lon": -6.0, "seen_pos": 1.0, "type": "mlat", "squawk": "7600" },
                { "hex": "4ca003", "lat": 53.2, "lon": -6.0, "seen_pos": 1.0, "squawk": "1000", "emergency": "lifeguard" },
                { "hex": "4ca004", "lat": 53.3, "lon": -6.0, "seen_pos": 1.0, "squawk": "7000", "emergency": "none" },
            ]})
            .to_string(),
        )
        .unwrap();
        let later = now + 5_000;
        t.ingest(fixes, later);
        t.settle(later);
        let body = emergencies(&t, later);
        let keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["now_ms", "count", "aircraft"]);
        assert_eq!(body["count"], 3);
        let rows = body["aircraft"].as_array().unwrap();
        let found: Vec<[&Value; 3]> = rows.iter().map(|r| [&r["icao"], &r["squawk"], &r["emergency"]]).collect();
        assert_eq!(
            json!(found),
            json!([["4ca001", "7700", "general"], ["4ca002", "7600", "nordo"], ["4ca003", "1000", "lifeguard"]])
        );
        // The rows are those of `/v1/aircraft`, where a normal flight has no `emergency`.
        assert_eq!(
            (&rows[0]["callsign"], &rows[0]["alt_ft"], &rows[0]["vert_rate_fpm"]),
            (&json!("EIN1AB"), &json!(9000), &json!(-2500))
        );
        let all = aircraft(&t, &[WORLD], later);
        let normal = all["aircraft"].as_array().unwrap().iter().find(|r| r["icao"] == "4ca004").unwrap();
        assert!(normal["squawk"] == "7000" && !normal.as_object().unwrap().contains_key("emergency"));
        // A `/v2` row says the same in readsb's `emergency`.
        let v2 = v2_hex(&t, &[Icao(0x4ca001), Icao(0x4ca002), Icao(0x4ca004)], later);
        let said: Vec<&Value> = v2["ac"].as_array().unwrap().iter().map(|r| &r["emergency"]).collect();
        assert_eq!(json!(said), json!(["general", "nordo", "none"]));
        app_rows(&v2);
        // Listed only while live.
        assert_eq!(emergencies(&t, later + LIVE_MAX_AGE_MS + 1_000)["count"], 0);
    }

    pub(super) const MIN: i64 = 60_000;

    pub(super) fn open_stay(icao: u32, lat: f64, lon: f64, ground: bool, since_ms: i64, last_seen_ms: i64) -> StayRow {
        StayRow {
            icao: i64::from(icao),
            started_ms: since_ms,
            lat,
            lon,
            ground: i64::from(ground),
            last_seen_ms,
            ended_ms: None,
            callsign: Some("BAW5GU".into()),
            reg: None,
            type_code: None,
            category: None,
            expired: 0,
        }
    }

    #[test]
    fn v2_point_lists_aircraft_parked_on_the_ground_after_they_go_quiet() {
        let (mut t, now) = london();
        // Three minutes of silence after a still fix on the ground parks an aircraft.
        let later = now + 4 * MIN;
        t.sweep(later);
        let body = v2_point(&t, 51.47, -0.4543, 5.0, false, later);
        let rows = app_rows(&body);
        let hexes: Vec<&str> = rows.iter().map(|r| r.hex.as_str()).collect();
        // Those that stood still on the ground: two airliners. 407994 and 424a66 were
        // taxiing at 10 and 11 kt.
        assert_eq!(hexes, ["40649f", "4081bc"]);
        // A lookup of one by its address has the same row, two days on as well, and none of one taxiing then.
        for at in [later, now + 2 * 24 * 60 * MIN] {
            t.sweep(at);
            let looked = v2_hex(&t, &[Icao(0x40649f), Icao(0x407994)], at);
            let area = v2_point(&t, 51.47, -0.4543, 5.0, false, at);
            let mut listed = area["ac"].as_array().unwrap().iter().find(|r| r["hex"] == "40649f").unwrap().clone();
            listed.as_object_mut().unwrap().retain(|k, _| k != "dst" && k != "dir");
            assert_eq!(looked["ac"], json!([listed]));
            assert_eq!((&looked["total"], &looked["ac"][0]["lat"]), (&json!(1), &Value::Null));
            assert!(looked["ac"][0]["parked_since"].is_i64() && looked["ac"][0]["lastPosition"]["lat"].is_f64());
        }
        t.sweep(later);
        // Two tower transmitters and a vehicle stood still too, and are listed on request.
        let with_vehicles = v2_point(&t, 51.47, -0.4543, 5.0, true, later);
        let classes: Vec<[&Value; 2]> =
            with_vehicles["ac"].as_array().unwrap().iter().map(|r| [&r["hex"], &r["class"]]).collect();
        assert_eq!(
            json!(classes),
            json!([
                ["40649f", null],
                ["4081bc", null],
                ["42584b", "obstacle"],
                ["42584c", "obstacle"],
                ["425957", "vehicle"]
            ])
        );
        assert_eq!(stationary(&t, &[WORLD], false, later)["count"], 4);
        let open = stationary(&t, &[WORLD], true, later);
        let squid = open["stays"].as_array().unwrap().iter().find(|r| r["icao"] == "425957").unwrap();
        assert_eq!(
            (open["count"].as_u64(), &squid["type"], &squid["class"]),
            (Some(8), &json!("GND"), &json!("vehicle"))
        );
        // A search finds the parked vehicle by its callsign only on request.
        assert_eq!(found(&t, "SQUID32", 10, later)["total"], 0);
        let hit = search(&t, &Query::parse("SQUID32").unwrap(), 10, true, later);
        assert_eq!((&hit["results"][0]["state"], &hit["results"][0]["class"]), (&json!("parked"), &json!("vehicle")));
        let ac = body["ac"].as_array().unwrap();
        let baw = ac.iter().find(|r| r["hex"] == "40649f").unwrap();
        let keys: Vec<&str> = baw.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "hex",
                "flight",
                "r",
                "t",
                "category",
                "alt_baro",
                "lastPosition",
                "parked_since",
                "parked_at",
                "dst",
                "dir"
            ]
        );
        assert_eq!(baw["alt_baro"], "ground");
        assert_eq!(
            rows.iter().find(|r| r.hex == "40649f").unwrap(),
            &AppRow {
                hex: "40649f".into(),
                callsign: "BAW5GU".into(),
                lat: 51.472914,
                lon: -0.480347,
                alt_ft: 0.0,
                gs_kt: 0.0,
                track: 0.0,
                type_code: "A320".into(),
                reg: "G-EUYK".into(),
                category: "A3".into(),
                seen_pos: 240.63,
                parked_since: now - 630,
            }
        );
        assert_eq!((baw["dst"].as_f64().unwrap(), baw["dir"].as_f64().unwrap()), (0.99, 280.2));
        // A lookup by callsign lists only live aircraft. One by address used to as well.
        assert_eq!(v2_hex(&t, &[Icao(0x40649f)], later)["total"], 1);
        assert_eq!(v2_callsign(&t, "BAW5GU", later)["total"], 0);
    }

    #[test]
    fn a_parked_aircraft_is_listed_once_and_turns_live_when_it_moves() {
        let t0 = 1_800_000_000_000;
        let mut t = Tracker::new();
        // As after a restart: the stay is back, with its callsign and no fix.
        t.restore_open_stays(vec![open_stay(0x40649f, 51.4745, -0.4803, true, t0, t0 + MIN)]);
        let now = t0 + 3 * 60 * MIN;
        let at = |t: &Tracker, ms: i64| app_rows(&v2_point(t, 51.47, -0.45, 10.0, false, ms));
        let rows = at(&t, now);
        assert_eq!(rows.len(), 1);
        let r = &rows[0];
        assert_eq!((r.lat, r.lon, r.alt_ft, r.callsign.as_str()), (51.4745, -0.4803, 0.0, "BAW5GU"));
        assert_eq!((r.seen_pos, r.parked_since), (((now - t0 - MIN) / 1000) as f64, t0));

        let fix = |at_ms: i64, gs: f32| Report {
            fix: Fix {
                source: SourceId::AdsbFi,
                icao: Icao(0x40649f),
                at_ms,
                lat: 51.4745,
                lon: -0.4803,
                alt_ft: None,
                ground: true,
                gs_kt: Some(gs),
                track_deg: Some(270.0),
                kind: crate::model::FixKind::Adsb,
                epu_m: 10.0,
                tele: crate::model::Telemetry::default(),
            },
            callsign: Some("BAW5GU".into()),
            reg: Some("G-EUYK".into()),
            type_code: Some("A320".into()),
            category: Some("A3".into()),
        };
        // The transponder comes on at the stand: one live row, without `parked_since`.
        t.ingest(vec![fix(now, 0.0)], now);
        t.settle(now);
        let rows = at(&t, now + 1_000);
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].lat, rows[0].seen_pos, rows[0].parked_since), (51.4745, 1.0, 0));
        // Quiet again: the same stay, now with its type and heading.
        let rows = at(&t, now + 61_000);
        assert_eq!(rows.len(), 1);
        let r = &rows[0];
        assert_eq!((r.parked_since, r.seen_pos, r.track), (t0, 61.0, 270.0));
        assert_eq!((r.type_code.as_str(), r.reg.as_str(), r.category.as_str()), ("A320", "G-EUYK", "A3"));
        // Pushback closes the stay: one live row.
        t.ingest(vec![fix(now + 2 * MIN, 8.0)], now + 2 * MIN);
        t.settle(now + 2 * MIN);
        let rows = at(&t, now + 2 * MIN + 1_000);
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].gs_kt, rows[0].parked_since), (8.0, 0));
        // Moving and silent past 60 s: neither live nor parked.
        assert_eq!(at(&t, now + 3 * MIN + 1_000), []);
    }

    #[test]
    fn an_aircraft_taken_to_stand_where_nobody_heard_it_is_listed_apart_and_never_as_measured() {
        let (mut sim, at, now) = crate::flight::tests::helicopter_unheard();
        let field = at.get();
        let at_board = board(&sim.t, at, None, 20, now);
        assert_eq!(
            at_board["counts"],
            json!({ "arrivals": 1, "arrivals_found": 0, "arrivals_inferred": 1, "inbound": 0, "departures": 0, "ground": 0, "ground_inferred": 1 })
        );
        assert_eq!(at_board["ground"], json!([]));
        let leg = &at_board["arrivals"][0];
        assert_eq!(
            (&leg["status"], &leg["landing"], &leg["landing_basis"], &leg["landing_observed"], &leg["landed_ms"]),
            (&json!("landed"), &json!("inferred"), &json!("approach"), &json!(false), &Value::Null)
        );
        let row = &at_board["ground_inferred"][0];
        let keys: Vec<&str> = row.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "icao",
                "callsign",
                "reg",
                "type",
                "category",
                "inferred",
                "basis",
                "airport",
                "lat",
                "lon",
                "position",
                "since_ms",
                "last_heard",
                "flight_id",
                "state",
                "flight"
            ]
        );
        assert_eq!(
            (&row["inferred"], &row["state"], &row["basis"]),
            (&json!(true), &json!("inferred"), &json!("approach"))
        );
        // The place is the airport's reference point, and says so.
        assert_eq!(
            (&row["lat"], &row["lon"], &row["position"]),
            (&json!(field.lat), &json!(field.lon), &json!("airport"))
        );
        assert_eq!((&row["airport"]["icao"], &row["flight"]["id"]), (&json!(field.ident), &row["flight_id"]));
        assert_eq!(row["since_ms"], leg["last_seen_ms"]);
        assert!(row["last_heard"]["km"].as_f64().unwrap() <= 5.0, "{row}");
        // A helicopter by its type and its category, as the apps draw it.
        assert!(crate::model::is_rotorcraft(row["type"].as_str(), row["category"].as_str()), "{row}");
        // An area lists it under `inferred` and counts it under `airports_inferred`: never a
        // row of the aircraft, and never in the measured counts of `airports`.
        let point = v2_point(&sim.t, field.lat, field.lon, 10.0, false, now);
        let world = aircraft(&sim.t, &[WORLD], now);
        let counted = json!([{ "icao": field.ident, "lat": field.lat, "lon": field.lon, "inferred": 1 }]);
        for body in [&point, &world] {
            assert_eq!(body["inferred"].as_array().unwrap().len(), 1);
            assert_eq!(body["inferred"][0]["icao"], row["icao"]);
            assert_eq!(body["inferred"][0].get("state"), None);
            assert_eq!((&body["airports_inferred"], &body["airports"]), (&counted, &json!([])));
        }
        assert_eq!((app_rows(&point).len(), &world["count"]), (0, &json!(0)));
        // An area that does not reach the airport says nothing of it.
        let away = v2_point(&sim.t, field.lat + 2.0, field.lon, 10.0, false, now);
        assert_eq!((&away["inferred"], &away["airports_inferred"]), (&json!([]), &json!([])));
        assert_eq!(health(&sim.t, true, &Value::Null, now)["inferred"], 1);
        // The tracker dropped the aircraft itself half an hour after its last fix. A search for
        // its registration or its address, and a lookup of the address, still find it: in a
        // list of their own, `inferred`, with the row above, and never as a row that was heard.
        let icao = Icao::parse(row["icao"].as_str().unwrap()).unwrap();
        assert!(sim.t.craft(icao).is_none());
        let reg = row["reg"].as_str().expect("a registration");
        let area_row = &point["inferred"][0];
        for (q, field_name) in [(reg, "reg"), (row["icao"].as_str().unwrap(), "icao")] {
            let hit = found(&sim.t, q, 8, now);
            assert_eq!((&hit["total"], &hit["results"], &hit["estimated"]), (&json!(0), &json!([]), &json!([])), "{q}");
            let rows = hit["inferred"].as_array().unwrap();
            assert_eq!(rows.len(), 1, "{q}");
            let mut want = area_row.clone();
            want["match"] = json!("exact");
            want["field"] = json!(field_name);
            assert_eq!(rows[0], want, "{q}");
            assert_eq!((rows[0].get("state"), rows[0].get("fix_ms"), rows[0].get("age_s")), (None, None, None));
        }
        assert_eq!(found(&sim.t, "zzzz", 8, now)["inferred"], json!([]));
        let looked_up = v2_hex(&sim.t, &[icao, Icao(0x400000)], now);
        assert_eq!(
            (&looked_up["ac"], &looked_up["total"], &looked_up["estimated"]),
            (&json!([]), &json!(0), &json!([]))
        );
        assert_eq!(looked_up["inferred"], json!([area_row]));
        let detail = one(&sim.t, icao, &[], now).expect("known by its inferred stand");
        assert_eq!(
            (&detail["live"], &detail["last"], &detail["estimated"]),
            (&Value::Null, &Value::Null, &Value::Null)
        );
        assert_eq!(&detail["inferred"], area_row);
        // Heard again, anywhere: it stands there no more.
        sim.feed(fix(now, (field.lat + 0.01, field.lon), Some(900), 80.0));
        assert_eq!(found(&sim.t, reg, 8, now + 2_000)["inferred"], json!([]));
        assert_eq!(v2_hex(&sim.t, &[icao], now + 2_000)["inferred"], json!([]));
        assert_eq!(one(&sim.t, icao, &[], now + 2_000).unwrap()["inferred"], Value::Null);
        let at_board = board(&sim.t, at, None, 20, now + 2_000);
        assert_eq!((&at_board["counts"]["ground_inferred"], &at_board["ground_inferred"]), (&json!(0), &json!([])));
        assert_eq!(v2_point(&sim.t, field.lat, field.lon, 10.0, false, now + 2_000)["inferred"], json!([]));
    }

    #[test]
    fn an_aircraft_not_heard_for_30_days_is_no_longer_listed_as_parked() {
        let t0 = 1_800_000_000_000;
        let mut t = Tracker::new();
        let mut stay = open_stay(0x40649f, 51.4745, -0.4803, true, t0, t0 + MIN);
        stay.reg = Some("G-EUYK".into());
        stay.type_code = Some("A320".into());
        stay.category = Some("A3".into());
        t.restore_open_stays(vec![stay]);
        let listed = |t: &Tracker, now: i64| {
            let point = app_rows(&v2_point(t, 51.47, -0.45, 10.0, false, now));
            let open = stationary(t, &[WORLD], false, now)["count"].as_u64().unwrap();
            (point.len(), open, found(t, "BAW5GU", 10, now)["total"].as_u64().unwrap())
        };
        let last = t0 + MIN + PARKED_EXPIRE_MS - 1;
        assert_eq!(listed(&t, last), (1, 1, 1));
        // After a restart the row has the registration, type and category stored with the stay.
        let row = &app_rows(&v2_point(&t, 51.47, -0.45, 10.0, false, last))[0];
        assert_eq!((row.reg.as_str(), row.type_code.as_str(), row.category.as_str()), ("G-EUYK", "A320", "A3"));
        assert_eq!(found(&t, "geuyk", 10, last)["results"][0]["type"], "A320");
        let open = stationary(&t, &[WORLD], false, last);
        assert_eq!(
            open["stays"][0],
            json!({ "icao": "40649f", "callsign": "BAW5GU", "reg": "G-EUYK", "type": "A320", "category": "A3",
                "lat": 51.4745, "lon": -0.4803, "ground": true, "since_ms": t0, "last_seen_ms": t0 + MIN,
                "place": { "icao": "EGLL", "iata": "LHR", "lat": 51.4707, "lon": -0.4599, "kind": "airport" } })
        );
        // From 30 days of silence on it is listed nowhere, before the tracker's sweep closes it.
        assert_eq!(listed(&t, last + 1), (0, 0, 0));
        t.sweep(last + 1);
        assert_eq!((listed(&t, last + 1), t.crafts().count()), ((0, 0, 0), 0));
    }

    #[test]
    fn search_routes_take_a_query_and_a_limit() {
        let now = 1_800_000_000_000;
        let get = |query: &[(&str, &str)]| route("GET", "/v1/search", &q(query), now);
        let Ok(Route::Search { query, limit, .. }) = get(&[("q", "FR 1234")]) else { panic!("a search route") };
        assert_eq!((query.typed(), limit), ("FR1234", SEARCH_DEFAULT));
        let Ok(Route::Search { limit, .. }) = get(&[("q", "FR1234"), ("limit", "25")]) else { panic!() };
        assert_eq!(limit, 25);
        for (query, message) in [
            (vec![], "q is required"),
            (vec![("q", "F")], "q must have at least 2 letters or digits"),
            (vec![("q", "ABCDEFGHIJKLMNOPQ")], "q must have at most 16 letters or digits"),
            (vec![("q", "FR1"), ("limit", "0")], "limit must be a whole number from 1 to 25"),
            (vec![("q", "FR1"), ("limit", "26")], "limit must be a whole number from 1 to 25"),
            (vec![("q", "FR1"), ("limit", "x")], "limit must be a whole number from 1 to 25"),
        ] {
            assert_eq!(get(&query).unwrap_err(), bad(message), "{query:?}");
        }
        assert_eq!(route("POST", "/v1/search", &q(&[("q", "FR1")]), now).unwrap_err().status, 405);
    }

    fn found(t: &Tracker, q: &str, limit: usize, now: i64) -> Value {
        search(t, &Query::parse(q).unwrap(), limit, false, now)
    }

    fn callsigns(body: &Value) -> Vec<&str> {
        body["results"].as_array().unwrap().iter().map(|r| r["callsign"].as_str().unwrap_or("")).collect()
    }

    #[test]
    fn search_finds_a_flight_number_anywhere_with_what_the_map_needs() {
        let (t, now) = london();
        let body = found(&t, "fr 922", 10, now);
        let keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["now_ms", "q", "tried", "airlines", "total", "results", "estimated", "inferred"]);
        assert_eq!((body["q"].as_str(), body["tried"].clone()), (Some("FR922"), json!(["FR922", "RYR922"])));
        assert_eq!(
            body["airlines"],
            json!([{ "icao": "RYR", "iata": "FR", "name": "Ryanair", "live": 3, "alphanumeric": 1, "example": "RYR46ZG" }])
        );
        assert_eq!(body["total"], 1);
        let row = &body["results"][0];
        let keys: Vec<&str> = row.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "icao",
                "callsign",
                "reg",
                "type",
                "category",
                "state",
                "lat",
                "lon",
                "alt_ft",
                "ground",
                "gs_kt",
                "track",
                "fix_ms",
                "age_s",
                "match",
                "field",
                "via",
                "squawk",
                "vert_rate_fpm",
                "alt_geom_ft",
                "mag_heading",
                "true_heading",
                "ias_kt",
                "tas_kt",
                "mach",
                "nav_alt_ft",
                "nav_heading",
                "wind_dir",
                "wind_kt",
                "oat_c",
                "tat_c"
            ]
        );
        assert_eq!(
            json!([row["squawk"], row["vert_rate_fpm"], row["alt_geom_ft"], row["mag_heading"], row["true_heading"]]),
            json!(["7661", -1024, 32925, 108.6, 108.9])
        );
        assert_eq!(
            json!([row["ias_kt"], row["tas_kt"], row["mach"], row["nav_alt_ft"], row["nav_heading"]]),
            json!([268, 434, 0.752, 20992, 109.7])
        );
        assert_eq!(json!([row["wind_dir"], row["wind_kt"], row["oat_c"], row["tat_c"]]), json!([240, 71, -54, -29]));
        assert_eq!(
            (&row["icao"], &row["callsign"], &row["reg"], &row["type"], &row["state"], &row["alt_ft"], &row["ground"]),
            (
                &json!("4ca6fb"),
                &json!("RYR922"),
                &json!("EI-DYX"),
                &json!("B738"),
                &json!("live"),
                &json!(32650),
                &json!(false)
            )
        );
        assert_eq!((&row["match"], &row["field"], &row["via"]), (&json!("exact"), &json!("callsign"), &json!("FR")));

        // Zeros in the number, a registration without its hyphen, and an address.
        assert_eq!(callsigns(&found(&t, "UKP13", 10, now)), ["UKP013"]);
        assert_eq!(callsigns(&found(&t, "geuyk", 10, now)), ["BAW5GU"]);
        let by_hex = found(&t, "40649F", 10, now);
        assert_eq!((&by_hex["results"][0]["field"], by_hex["total"].as_u64()), (&json!("icao"), Some(1)));
        assert!(!by_hex["results"][0].as_object().unwrap().contains_key("via"));
        // A flight that is not on the air: no rows, and what was tried.
        let none = found(&t, "FR923", 10, now);
        assert_eq!((none["total"].as_u64(), none["results"].clone()), (Some(0), json!([])));
    }

    #[test]
    fn search_ranks_exact_then_shorter_and_caps_the_rows() {
        let (t, now) = london();
        // RYR922, RYR2236 and RYR46ZG start with RYR: the shortest first, then in order.
        let body = found(&t, "RYR", 2, now);
        assert_eq!((body["total"].as_u64(), callsigns(&body)), (Some(3), vec!["RYR922", "RYR2236"]));
        assert_eq!(callsigns(&found(&t, "RYR", 10, now)), ["RYR922", "RYR2236", "RYR46ZG"]);
        // 2236 is RYR2236 exactly by its number with FR, and BCS2234 only contains 223.
        let body = found(&t, "223", 10, now);
        assert_eq!(callsigns(&body), ["BCS2234", "RYR2236"]);
        assert!(body["results"].as_array().unwrap().iter().all(|r| r["match"] == "contains"));
    }

    #[test]
    fn search_lists_parked_and_quiet_aircraft_after_the_live_ones() {
        let (mut t, now) = london();
        let later = now + 4 * MIN;
        t.sweep(later);
        // Parked: where it stopped, since when, and when it was last heard.
        let body = found(&t, "BAW5GU", 10, later);
        let row = &body["results"][0];
        assert_eq!((&row["state"], &row["ground"], &row["gs_kt"]), (&json!("parked"), &json!(true), &json!(null)));
        assert_eq!((row["lat"].as_f64(), row["lon"].as_f64()), (Some(51.472914), Some(-0.480347)));
        assert_eq!((row["parked_since_ms"].as_i64(), row["age_s"].as_f64()), (Some(now - 630), Some(240.6)));
        // Quiet: an airborne aircraft no feed has heard for 4 minutes, at its last fix.
        let row = &found(&t, "NPT3E", 10, later)["results"][0];
        assert_eq!((&row["state"], &row["alt_ft"], row["age_s"].as_f64()), (&json!("quiet"), &json!(250), Some(240.5)));
        assert!(!row.as_object().unwrap().contains_key("parked_since_ms"));
        // A live aircraft comes before a parked one with the same match.
        let fix = Report {
            callsign: Some("BAW5GU".into()),
            ..Report::from(Fix {
                source: SourceId::AdsbFi,
                icao: Icao(0x4ca000),
                at_ms: later,
                lat: 53.0,
                lon: -6.0,
                alt_ft: Some(30_000),
                ground: false,
                gs_kt: Some(450.0),
                track_deg: Some(90.0),
                kind: crate::model::FixKind::Adsb,
                epu_m: 10.0,
                tele: crate::model::Telemetry::default(),
            })
        };
        t.ingest(vec![fix], later);
        t.settle(later);
        let body = found(&t, "BAW5GU", 10, later);
        let states: Vec<&str> =
            body["results"].as_array().unwrap().iter().map(|r| r["state"].as_str().unwrap()).collect();
        assert_eq!(states, ["live", "parked"]);
    }

    #[test]
    fn search_finds_a_stay_put_back_after_a_restart_by_its_callsign() {
        let t0 = 1_800_000_000_000;
        let mut t = Tracker::new();
        let mut stay = open_stay(0x342091, 41.290283, 2.070358, true, t0, t0 + MIN);
        stay.callsign = Some("IBE04BH".into());
        t.restore_open_stays(vec![stay]);
        let now = t0 + 60 * MIN;
        // `/v2/callsign` answers as adsb.lol does, live aircraft only.
        assert_eq!(v2_callsign(&t, "IBE04BH", now)["total"], 0);
        let body = found(&t, "ibe4bh", 10, now);
        let row = &body["results"][0];
        assert_eq!((&row["callsign"], &row["state"], &row["reg"]), (&json!("IBE04BH"), &json!("parked"), &json!(null)));
        let stored = json!({ "started_ms": t0, "ended_ms": t0 + 9 * MIN, "last_seen_ms": t0 + MIN, "lat": 41.290283,
            "lon": 2.070358, "ground": true, "callsign": "IBE04BH", "reg": "EC-MXV", "type": "A359", "category": "A5",
            "expired": true });
        let closed = StayRow {
            ended_ms: Some(t0 + 9 * MIN),
            reg: Some("EC-MXV".into()),
            type_code: Some("A359".into()),
            category: Some("A5".into()),
            expired: 1,
            ..open_stay(0x342091, 41.290283, 2.070358, true, t0, t0 + MIN)
        };
        let closed = StayRow { callsign: Some("IBE04BH".into()), ..closed };
        assert_eq!(one(&t, Icao(0x342091), &[closed], now).unwrap()["stays"], json!([stored]));
        assert_eq!((row["fix_ms"].as_i64(), row["parked_since_ms"].as_i64()), (Some(t0 + MIN), Some(t0)));
        assert_eq!(body["airlines"][0]["live"], 0);
    }

    #[test]
    #[ignore = "timing: cargo test --release search_cost -- --ignored --nocapture"]
    fn search_cost() {
        // 13,000 live aircraft with airline callsigns and 10,000 parked, as the backend held on
        // 6 December 2026.
        let t0 = 1_800_000_000_000;
        let mut t = Tracker::new();
        let codes = ["RYR", "EZY", "BAW", "IBE", "DAL", "AAL", "UAL", "SWA", "DLH", "AFR"];
        let fixes: Vec<Report> = (0..13_000u32)
            .map(|i| Report {
                fix: Fix {
                    source: SourceId::AdsbFi,
                    icao: Icao(0x100000 + i),
                    at_ms: t0,
                    lat: f64::from(i % 160) - 80.0,
                    lon: f64::from(i % 360) - 180.0,
                    alt_ft: Some(30_000),
                    ground: false,
                    gs_kt: Some(450.0),
                    track_deg: Some(90.0),
                    kind: crate::model::FixKind::Adsb,
                    epu_m: 10.0,
                    tele: crate::model::Telemetry::default(),
                },
                callsign: Some(format!("{}{}", codes[i as usize % codes.len()], i % 9_000).into()),
                reg: Some(format!("N{}AB", i).into()),
                type_code: Some("B738".into()),
                category: Some("A3".into()),
            })
            .collect();
        t.ingest(fixes, t0);
        t.settle(t0);
        let stays: Vec<StayRow> = (0..10_000u32)
            .map(|i| {
                let mut s = open_stay(0x300000 + i, 40.0, f64::from(i % 300) - 150.0, true, t0 - MIN, t0 - MIN);
                s.callsign = Some(format!("{}{}", codes[i as usize % codes.len()], i));
                s
            })
            .collect();
        t.restore_open_stays(stays);
        assert_eq!(t.crafts().count(), 23_000);
        for q in ["FR1234", "RYR1", "N12", "4CA7B5", "123"] {
            let query = Query::parse(q).unwrap();
            let n = 20;
            let started = std::time::Instant::now();
            for _ in 0..n {
                std::hint::black_box(search(&t, &query, 10, false, t0));
            }
            let total = search(&t, &query, 10, false, t0)["total"].clone();
            println!("search {q:>7} over 23,000 aircraft, {total} matches: {:?} per call", started.elapsed() / n);
        }
        // A board looks at every aircraft on the ground, and builds rows only for its own.
        let heathrow = airports::find("EGLL").unwrap();
        let started = std::time::Instant::now();
        for _ in 0..20 {
            std::hint::black_box(board(&t, heathrow, Some(BoardKind::Arrivals), 50, t0));
        }
        println!("board with 10,000 parked aircraft elsewhere: {:?} per call", started.elapsed() / 20);
    }

    /// A fix on the ground at `gs_kt`, or in the air at 3,000 ft when `ground` is false.
    fn low_fix(icao: u32, lat: f64, lon: f64, ground: bool, gs_kt: f32, at_ms: i64) -> Report {
        Report::from(Fix {
            source: SourceId::AdsbFi,
            icao: Icao(icao),
            at_ms,
            lat,
            lon,
            alt_ft: (!ground).then_some(3_000),
            ground,
            gs_kt: Some(gs_kt),
            track_deg: Some(90.0),
            kind: crate::model::FixKind::Adsb,
            epu_m: 10.0,
            tele: Telemetry::default(),
        })
    }

    /// New York: 260 aircraft parked at Kennedy and 30 at Teterboro, silent for an hour, two
    /// taxiing at Kennedy and one overhead, a parked tug, and a stay not heard for 8 days.
    fn new_york() -> (Tracker, i64) {
        let t0 = 1_800_000_000_000;
        let now = t0 + 60 * MIN;
        let mut t = Tracker::new();
        let (jfk, teb) = ((40.6394, -73.7793), (40.8501, -74.0608));
        let apron = |from: u32, n: u32, at: (f64, f64)| {
            (0..n).map(move |i| {
                open_stay(from + i, at.0 + f64::from(i / 20) * 5e-4, at.1 + f64::from(i % 20) * 7e-4, true, t0, t0)
            })
        };
        let mut stays: Vec<StayRow> = apron(0x400000, 260, jfk).chain(apron(0x500000, 30, teb)).collect();
        let mut tug = open_stay(0x600000, jfk.0, jfk.1, true, t0, t0);
        tug.type_code = Some("GND".into());
        stays.push(tug);
        stays.push(open_stay(0x600001, jfk.0, jfk.1, true, now - 35 * DAY_MS, now - 31 * DAY_MS));
        t.restore_open_stays(stays);
        // Heard 100 s ago: too old for a row of a point query, and still on the ground here.
        t.ingest(vec![low_fix(0x700001, jfk.0 - 0.004, jfk.1, true, 9.0, now - 100_000)], now - 100_000);
        t.settle(now - 100_000);
        let live = vec![
            low_fix(0x700000, jfk.0 + 0.004, jfk.1, true, 14.0, now - 5_000),
            low_fix(0x700002, jfk.0, jfk.1, false, 160.0, now - 5_000),
        ];
        t.ingest(live, now);
        t.settle(now);
        (t, now)
    }

    fn ground_of<'a>(body: &'a Value, icao: &str) -> &'a Value {
        body["airports"].as_array().unwrap().iter().find(|a| a["icao"] == icao).unwrap_or(&Value::Null)
    }

    #[test]
    fn an_area_reply_counts_each_airports_ground_over_every_aircraft_and_not_over_the_200_parked_rows() {
        let (t, now) = new_york();
        let kennedy = json!({ "icao": "KJFK", "lat": 40.6394, "lon": -73.7793, "parked": 260, "moving": 2 });
        let teterboro = json!({ "icao": "KTEB", "lat": 40.8501, "lon": -74.0608, "parked": 30, "moving": 0 });
        // The same counts wherever the map is centred, though the parked rows listed differ.
        for (lat, lon, parked_at_teterboro) in [(40.85, -74.06, 30), (40.64, -73.78, 0), (40.72, -73.98, 30)] {
            let body = v2_point(&t, lat, lon, 30.0, false, now);
            let parked: Vec<AppRow> = app_rows(&body).into_iter().filter(|r| r.parked_since > 0).collect();
            assert_eq!(parked.len(), 200, "the parked rows are cut at 200");
            assert_eq!(parked.iter().filter(|r| r.hex.starts_with('5')).count(), parked_at_teterboro, "{lat},{lon}");
            assert_eq!(body["airports"], json!([kennedy, teterboro]), "{lat},{lon}");
        }
        // A box says the same, and the whole world lists no other airport.
        assert_eq!(aircraft(&t, &[[-75.0, 40.0, -73.0, 41.5]], now)["airports"], json!([kennedy, teterboro]));
        assert_eq!(aircraft(&t, &[WORLD], now)["airports"], json!([kennedy, teterboro]));
        // The count is the one the airport's board gives.
        for (code, on_the_ground) in [("KJFK", 262), ("KTEB", 30), ("KLGA", 0)] {
            let counts = &board(&t, airports::find(code).unwrap(), Some(BoardKind::Ground), 1, now)["counts"];
            assert_eq!(counts["ground"], on_the_ground, "{code}");
        }
        // Vehicles are never counted, asked for or not.
        assert_eq!(v2_point(&t, 40.64, -73.78, 30.0, true, now)["airports"], json!([kennedy, teterboro]));
    }

    #[test]
    fn an_area_lists_the_airports_in_it_and_those_an_aircraft_in_it_can_stand_at() {
        let (t, now) = new_york();
        // Kennedy is 12.9 nm from Teterboro's reference point. A circle that ends short of it
        // by more than 7 km leaves it out, and one that ends 3 km short lists it whole.
        let small = v2_point(&t, 40.8501, -74.0608, 8.0, false, now);
        assert_eq!(small["airports"].as_array().unwrap().len(), 1);
        assert_eq!(ground_of(&small, "KTEB")["parked"], 30);
        let nearly = v2_point(&t, 40.8501, -74.0608, 16.6, false, now);
        assert!((16.6..18.5).contains(&range_and_bearing((40.8501, -74.0608), (40.6394, -73.7793)).0));
        assert_eq!(ground_of(&nearly, "KJFK")["parked"], 260);
        // The same for a box: one that ends 0.03 degrees west of Kennedy, and one far from it.
        let nearly = aircraft(&t, &[[-74.2, 40.5, -73.81, 41.0]], now);
        assert_eq!(
            (&ground_of(&nearly, "KJFK")["parked"], &ground_of(&nearly, "KJFK")["moving"]),
            (&json!(260), &json!(2))
        );
        assert_eq!(aircraft(&t, &[[-74.2, 40.5, -73.95, 41.0]], now)["airports"].as_array().unwrap().len(), 1);
        // Nobody on the ground, no line: an empty list, which a client tells from no key at all.
        let away = v2_point(&t, 51.0, 0.0, 30.0, false, now);
        assert_eq!(away["airports"], json!([]));
        assert_eq!(aircraft(&t, &[[0.0, 50.0, 1.0, 51.0]], now)["airports"], json!([]));
        // The lookups by address, callsign and registration are not area replies.
        assert_eq!(v2_hex(&t, &[Icao(0x700000)], now).get("airports"), None);
    }

    #[test]
    fn near_a_box_is_measured_across_the_antimeridian_too() {
        let fiji = parse_bbox(Some("177,-19,-178,-16")).unwrap();
        assert_eq!(fiji.len(), 2);
        // Nadi, in the box, and places 5 km and 50 km outside its edges.
        assert!(within(&fiji, -17.7554, 177.4434, 0.0));
        assert!(within(&fiji, -17.0, 176.96, 7.0) && !within(&fiji, -17.0, 176.96, 3.0));
        assert!(within(&fiji, -17.0, -177.96, 7.0) && !within(&fiji, -17.0, -177.5, 7.0));
        assert!(within(&fiji, -15.95, 179.9, 7.0) && !within(&fiji, -15.5, 179.9, 7.0));
        assert!(within(&fiji, -17.0, 180.0, 0.0) && within(&fiji, -17.0, -180.0, 0.0));
        assert!(within(&[WORLD], 89.9, 12.0, 0.0) && within(&[WORLD], -45.0, -180.0, 0.0));
    }

    #[test]
    #[ignore = "timing: cargo test --release ground_summary_cost -- --ignored --nocapture"]
    fn ground_summary_cost() {
        // 32,000 aircraft, as the live backend tracked on 25 December 2026: 20,000 parked and
        // 2,000 taxiing at airports of the table, more of them the nearer London, and 10,000
        // in the air.
        let t0 = 1_800_000_000_000;
        let now = t0 + 60 * MIN;
        let mut fields: Vec<&Airport> = airports::all().iter().collect();
        fields.sort_by(|a, b| distance_m(51.5, -0.1, a.lat, a.lon).total_cmp(&distance_m(51.5, -0.1, b.lat, b.lon)));
        let field = |i: u32| fields[((f64::from(i % 1_000) / 1_000.0).powi(3) * fields.len() as f64) as usize];
        let spot = |i: u32| (field(i).lat + f64::from(i % 17) * 3e-4, field(i).lon + f64::from(i % 13) * 4e-4);
        let mut t = Tracker::new();
        t.restore_open_stays(
            (0..20_000).map(|i| open_stay(0x300000 + i, spot(i).0, spot(i).1, true, t0, t0)).collect(),
        );
        let mut live: Vec<Report> =
            (0..2_000).map(|i| low_fix(0x400000 + i, spot(i * 7).0, spot(i * 7).1, true, 12.0, now)).collect();
        live.extend(
            (0..10_000u32).map(|i| {
                low_fix(0x500000 + i, f64::from(i % 110) - 45.0, f64::from(i % 360) - 180.0, false, 450.0, now)
            }),
        );
        t.ingest(live, now);
        t.settle(now);
        assert_eq!(t.crafts().count(), 32_000);
        let n = 50;
        let time = |what: &str, run: &dyn Fn() -> usize| {
            let started = std::time::Instant::now();
            for _ in 0..n {
                std::hint::black_box(run());
            }
            println!("{what}: {:?} per call, counted {}", started.elapsed() / n, run());
        };
        let summary = |boxes: &[Bbox]| {
            let mut ground = GroundTally::new(boxes);
            t.crafts().for_each(|c| ground.see(&t, c, now));
            ground.list_near_boxes()
        };
        let london = circle_boxes(51.5, -0.1, 250.0);
        let europe = [[-10.0, 36.0, 30.0, 60.0]];
        // A pass that only looks at each aircraft, to take off the passes below: a reply makes
        // one anyway, and the summary rides on it.
        time("a pass over the aircraft, nothing counted", &|| t.crafts().filter(|c| is_live(c, now)).count());
        time("a pass that counts the ground, 250 nm around London", &|| summary(&london).len());
        time("a pass that counts the ground, Europe", &|| summary(&europe).len());
        time("a pass that counts the ground, the whole world", &|| summary(&[WORLD]).len());
        time("/v2/point 250 nm around London, whole reply", &|| {
            v2_point(&t, 51.5, -0.1, 250.0, false, now)["airports"].as_array().map_or(0, Vec::len)
        });
        time("/v1/aircraft for Europe, rows not written out", &|| aircraft_list(&t, &europe, now).airports.len());
        let world = summary(&[WORLD]);
        assert_eq!(world.iter().map(|a| a.parked).sum::<u32>(), 20_000);
        assert_eq!(world.iter().map(|a| a.moving).sum::<u32>(), 2_000);
    }

    #[test]
    fn a_point_lists_only_the_nearest_200_aircraft_parked_on_the_ground() {
        let t0 = 1_800_000_000_000;
        let mut t = Tracker::new();
        // 205 aircraft 0.6 nm apart going north, the farthest 123 nm out.
        let mut stays: Vec<StayRow> =
            (0..205).map(|i| open_stay(0x400000 + i, 51.0 + f64::from(i) * 0.01, 0.0, true, t0, t0)).collect();
        // A stay in the air, such as a hovering helicopter's, and one 300 nm away.
        stays.push(open_stay(0x500000, 51.0, 0.001, false, t0, t0));
        stays.push(open_stay(0x500001, 56.0, 0.0, true, t0, t0));
        t.restore_open_stays(stays);
        let body = v2_point(&t, 51.0, 0.0, 250.0, false, t0 + 60 * MIN);
        let hexes: Vec<String> = app_rows(&body).into_iter().map(|r| r.hex).collect();
        let nearest: Vec<String> = (0..200).map(|i| Icao(0x400000 + i).to_string()).collect();
        assert_eq!(hexes, nearest);
        assert_eq!(body["total"], 200);
    }

    use crate::flight::tests::{BARCELONA, HEATHROW, ICAO, Sim, T0, TRIP_MIN, fix};
    use crate::tracker::Write;

    /// Heathrow to Barcelona, landed at `down`, then a minute of taxiing.
    pub(super) fn flown() -> (Sim, i64) {
        let mut sim = Sim::new();
        sim.taxi(HEATHROW, T0);
        sim.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 1..TRIP_MIN);
        let down = T0 + TRIP_MIN * MIN;
        sim.feed(fix(down, BARCELONA, None, 120.0));
        sim.taxi(BARCELONA, down + 3 * MIN);
        (sim, down)
    }

    /// A stored segment as the first simplifier would have cut it.
    pub(super) fn first_simplifier(s: &SegmentRow) -> SegmentRow {
        let stored: Vec<Value> = serde_json::from_str(&s.points).unwrap();
        let points: Vec<Point> = stored.iter().map(|p| Point::from_json(p).unwrap()).collect();
        let points = serde_json::to_string(&track::simplify_first(&points)).unwrap();
        SegmentRow { points, simplifier: 0, ..s.clone() }
    }

    pub(super) fn stored_segments(sim: &Sim) -> Vec<SegmentRow> {
        let segment = |w: &Write| match w {
            Write::UpsertSegment { started_ms, ended_ms, points_json, .. } => Some(SegmentRow {
                started_ms: *started_ms,
                ended_ms: *ended_ms,
                points: points_json.clone(),
                simplifier: track::SIMPLIFIER,
            }),
            _ => None,
        };
        sim.writes.iter().filter_map(segment).collect()
    }

    fn ids(list: &Value) -> Vec<&str> {
        list.as_array().unwrap().iter().map(|f| f["id"].as_str().unwrap()).collect()
    }

    #[test]
    fn flight_routes_take_an_id_an_airport_a_callsign_and_a_limit() {
        let now = 1_800_000_000_000;
        let ok = |path: &str, query: &[(&str, &str)]| route("GET", path, &q(query), now).unwrap();
        let err = |path: &str, query: &[(&str, &str)]| route("GET", path, &q(query), now).unwrap_err();
        let icao = Icao(0x4ca6fb);
        assert_eq!(
            ok("/v1/aircraft/4CA6FB/flights", &[]),
            Route::AircraftFlights { icao, limit: 20, archive: false, before_ms: None }
        );
        assert_eq!(
            ok("/v1/aircraft/4ca6fb/flights", &[("limit", "100")]),
            Route::AircraftFlights { icao, limit: 100, archive: false, before_ms: None }
        );
        assert_eq!(
            err("/v1/aircraft/4ca6fb/flights", &[("limit", "101")]).message,
            "limit must be a whole number from 1 to 100"
        );
        assert_eq!(ok("/v1/flights/4ca6fb-1800000000000", &[]), Route::Flight { icao, started_ms: now });
        for id in ["4ca6fb", "4ca6fb-", "4ca6fb-x", "zzzzzz-1", "4ca6fb--5"] {
            let e = err(&format!("/v1/flights/{id}"), &[]);
            assert_eq!((e.status, e.message.as_str()), (400, "a flight id is like 4ca7b5-1800000000000"), "{id}");
        }
        let lebl = airports::find("LEBL").unwrap();
        assert_eq!(ok("/v1/airports/LEBL/board", &[]), Route::Board { airport: lebl, kind: None, limit: 50 });
        assert_eq!(
            ok("/v1/airports/bcn/board", &[("kind", "ground"), ("limit", "200")]),
            Route::Board { airport: lebl, kind: Some(BoardKind::Ground), limit: 200 }
        );
        for (kind, want) in [("arrivals", BoardKind::Arrivals), ("departures", BoardKind::Departures)] {
            assert_eq!(
                ok("/v1/airports/LEBL/board", &[("kind", kind)]),
                Route::Board { airport: lebl, kind: Some(want), limit: 50 }
            );
        }
        assert_eq!(
            err("/v1/airports/LEBL/board", &[("kind", "all")]).message,
            "kind must be arrivals, departures or ground"
        );
        assert_eq!(err("/v1/airports/LEBL/board", &[("limit", "0")]).status, 400);
        let unknown = err("/v1/airports/XXXX/board", &[]);
        assert_eq!(unknown.status, 404);
        assert_eq!(unknown.message, "no airport XXXX: use the ICAO or IATA code of a large or medium airport");
        let callsigns = |list: &[&str]| list.iter().map(|c| c.to_string()).collect::<Vec<_>>();
        assert_eq!(
            ok("/v1/callsign/ryr922/flights", &[("limit", "5")]),
            Route::CallsignFlights { callsigns: callsigns(&["RYR922"]), limit: 5, archive: false, before_ms: None }
        );
        // A flight number is also read as the callsign of each airline with its IATA code.
        assert_eq!(
            ok("/v1/callsign/BA117/flights", &[]),
            Route::CallsignFlights {
                callsigns: callsigns(&["BA117", "BAW117", "SHT117"]),
                limit: 20,
                archive: false,
                before_ms: None
            }
        );
        assert_eq!(err("/v1/callsign/x/flights", &[]).message, "a callsign has 2 to 16 letters and digits");
        assert_eq!(
            ok("/v1/routes/ba117", &[]),
            Route::CallsignRoutes { callsigns: callsigns(&["BA117", "BAW117", "SHT117"]) }
        );
        assert_eq!(err("/v1/routes/x", &[]).message, "a callsign has 2 to 16 letters and digits");
        assert_eq!(ok("/v1/airports/bcn/routes", &[]), Route::AirportRoutes { airport: lebl, limit: 200 });
        assert_eq!(
            ok("/v1/airports/LEBL/routes", &[("limit", "1000")]),
            Route::AirportRoutes { airport: lebl, limit: 1000 }
        );
        assert_eq!(err("/v1/airports/LEBL/routes", &[("limit", "1001")]).status, 400);
        assert_eq!(err("/v1/airports/XXXX/routes", &[]).status, 404);
        assert_eq!(ok("/v1/stats", &[]), Route::Stats);
        assert_eq!(ok("/v1/stats/predictions", &[]), Route::PredictionStats);
        assert_eq!(route("POST", "/v1/stats", &[], now).unwrap_err().status, 405);
    }

    /// The roof of the Royal London Hospital, where London's air ambulance lands.
    pub(super) const ROYAL_LONDON: (f64, f64) = (51.51791, -0.05835);

    /// A helicopter's hop from London Heliport at Battersea to the hospital's roof, on the
    /// ground at both ends, landed 5 minutes after `T0`.
    pub(super) fn hospital_hop() -> Sim {
        let (battersea, royal) = ((51.4699, -0.1795), ROYAL_LONDON);
        let heli = |at_ms: i64, at: (f64, f64), alt_ft: Option<i32>, gs_kt: f32| {
            let mut r = fix(at_ms, at, alt_ft, gs_kt);
            r.callsign = Some("HLE27".into());
            (r.reg, r.type_code, r.category) = (Some("G-LAAB".into()), Some("EC35".into()), Some("A7".into()));
            r
        };
        let mut sim = Sim::new();
        sim.feed(heli(T0, battersea, None, 0.0));
        for i in 1..=4 {
            let part = i as f64 / 5.0;
            let at = (battersea.0 + (royal.0 - battersea.0) * part, battersea.1 + (royal.1 - battersea.1) * part);
            sim.feed(heli(T0 + i * MIN, at, Some(900), 90.0));
        }
        sim.feed(heli(T0 + 5 * MIN, royal, None, 0.0));
        sim
    }

    /// A tracker that holds one aircraft parked on the hospital's roof since `T0`.
    pub(super) fn parked_on_the_roof(type_code: &str, category: &str) -> Tracker {
        let mut stay = super::tests::open_stay(0x407fdd, ROYAL_LONDON.0, ROYAL_LONDON.1, true, T0, T0 + MIN);
        (stay.callsign, stay.reg) = (Some("HLE27".into()), Some("G-LAAB".into()));
        (stay.type_code, stay.category) = (Some(type_code.into()), Some(category.into()));
        let mut t = Tracker::new();
        t.restore_open_stays(vec![stay]);
        t
    }

    #[test]
    fn a_helicopters_leg_and_parked_row_name_the_heliport_and_an_airliners_never_do() {
        let (sim, royal) = (hospital_hop(), ROYAL_LONDON);
        let now = T0 + 6 * MIN;
        let row = sim.flight_rows().last().unwrap().clone();
        assert_eq!((row.status, row.origin.as_deref(), row.dest.as_deref()), (1, Some("EGLW"), Some("GB-0343")));
        let leg = aircraft_flights(&sim.t, ICAO, vec![row.clone()], now)["flights"][0].clone();
        assert_eq!(
            leg["origin"],
            json!({ "icao": "EGLW", "iata": null, "lat": 51.4699, "lon": -0.1795, "name": "London Heliport", "kind": "heliport" })
        );
        assert_eq!(
            leg["destination"],
            json!({ "icao": "GB-0343", "iata": null, "lat": 51.5179, "lon": -0.0583,
                "name": "The Royal London Hospital Helipad", "kind": "heliport" })
        );
        assert_eq!((&leg["landing"], &leg["status"]), (&json!("observed"), &json!("landed")));
        // To everything that works on airports the leg has none: no board lists it, and no route is learned.
        assert_eq!((sim.latest().origin, sim.latest().dest), (None, None));
        assert_eq!(sim.t.flights.routes.all().len(), 0);
        // A leg stored before the heliports were known, or read from the archive, has no
        // destination in its row: a helicopter's is found where it touched down. Nothing
        // says where it began. An airliner's row with the same last fix stays unnamed.
        let old = FlightRow { origin: None, dest: None, ..row.clone() };
        let leg = aircraft_flights(&Tracker::new(), ICAO, vec![old.clone()], now)["flights"][0].clone();
        assert_eq!((&leg["origin"], &leg["destination"]["icao"]), (&json!(null), &json!("GB-0343")));
        let liner = FlightRow { type_code: Some("A320".into()), ..old };
        let leg = aircraft_flights(&Tracker::new(), ICAO, vec![liner], now)["flights"][0].clone();
        assert_eq!((&leg["origin"], &leg["destination"]), (&json!(null), &json!(null)));

        // Parked on the roof: every parked row says where, and an airliner's there says nothing.
        let parked = |type_code: &str, category: &str| {
            let t = parked_on_the_roof(type_code, category);
            let later = T0 + 60 * MIN;
            let query = Query::parse("HLE27").unwrap();
            (
                stationary(&t, &[super::tests::WORLD], false, later)["stays"][0]["place"].clone(),
                v2_point(&t, royal.0, royal.1, 5.0, false, later)["ac"][0]["parked_at"].clone(),
                search(&t, &query, 10, false, later)["results"][0]["place"].clone(),
            )
        };
        let pad = json!({ "icao": "GB-0343", "iata": null, "lat": 51.5179, "lon": -0.0583,
            "name": "The Royal London Hospital Helipad", "kind": "heliport" });
        assert_eq!(parked("EC35", "A7"), (pad.clone(), pad.clone(), pad));
        assert_eq!(parked("A320", "A3"), (json!(null), json!(null), json!(null)));

        // A heliport has no board, routes or weather, and the reply says what it is.
        let err = |path: &str, query: &[(&str, &str)]| route("GET", path, &q(query), now).unwrap_err();
        for path in ["board", "routes", "weather"] {
            let e = err(&format!("/v1/airports/gb-0343/{path}"), &[]);
            assert_eq!(e.status, 404);
            assert_eq!(
                e.message,
                "GB-0343 is The Royal London Hospital Helipad, a heliport: only a large or medium airport has a board, routes and weather"
            );
        }
        assert!(err("/v1/airports/ZZZZ/board", &[]).message.starts_with("no airport ZZZZ"));
    }

    #[test]
    fn a_leg_has_the_documented_fields_and_follows_memory_while_it_flies() {
        let mut sim = Sim::new();
        sim.taxi(HEATHROW, T0);
        sim.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 1..40);
        let now = T0 + 40 * MIN;
        // The row is as old as the take-off. The reply says where the leg has got to.
        let row = sim.flight_rows().next().unwrap().clone();
        assert_eq!((row.last_ms, row.max_alt_ft), (T0 + MIN, Some(2_000)));
        let body = aircraft_flights(&sim.t, ICAO, vec![row.clone()], now);
        assert_eq!((&body["icao"], &body["count"], &body["now_ms"]), (&json!("4ca6fb"), &json!(1), &json!(now)));
        let leg = &body["flights"][0];
        let keys: Vec<&str> = leg.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "id",
                "icao",
                "callsign",
                "reg",
                "type",
                "status",
                "first_seen_ms",
                "takeoff_ms",
                "takeoff_observed",
                "landed_ms",
                "landing_observed",
                "landing",
                "landing_basis",
                "last_seen_ms",
                "origin",
                "destination",
                "predicted",
                "max_alt_ft",
                "distance_km",
                "touch_and_goes",
                "last"
            ]
        );
        assert_eq!(leg["id"], format!("4ca6fb-{T0}"));
        assert_eq!(
            (&leg["status"], &leg["max_alt_ft"], &leg["last_seen_ms"]),
            (&json!("airborne"), &json!(36_000), &json!(now - 10_000))
        );
        assert_eq!((&leg["takeoff_ms"], &leg["takeoff_observed"]), (&json!(T0 + MIN), &json!(true)));
        assert_eq!(
            (&leg["landed_ms"], &leg["landing_observed"], &leg["destination"]),
            (&Value::Null, &json!(false), &Value::Null)
        );
        assert_eq!(leg["origin"], json!({ "icao": "EGLL", "iata": "LHR", "lat": 51.4707, "lon": -0.4599 }));
        assert_eq!(leg["last"]["alt_ft"], 36_000);
        assert!(leg["distance_km"].as_f64().unwrap() > 300.0);

        // A row still marked airborne that memory does not hold was never closed.
        let orphan = FlightRow { started_ms: T0 - 5 * DAY_MS, ..row.clone() };
        let body = callsign_flights(&sim.t, &["FR922".into(), "RYR922".into()], vec![row, orphan], now);
        assert_eq!(
            (&body["callsign"], &body["tried"], &body["count"]),
            (&json!("FR922"), &json!(["FR922", "RYR922"]), &json!(2))
        );
        let status: Vec<&Value> = body["flights"].as_array().unwrap().iter().map(|f| &f["status"]).collect();
        assert_eq!(status, ["airborne", "lost"]);
        // An airport without an IATA code has a null one.
        let mut high = sim.latest().clone();
        high.origin = airports::all().iter().find(|a| a.iata.is_empty()).and_then(|a| airports::find(a.ident));
        assert_eq!(flight_json(&high, T0)["origin"]["iata"], Value::Null);
    }

    #[test]
    fn a_flight_comes_with_its_track_and_history_still_lists_the_segments() {
        let mut sim = Sim::new();
        sim.taxi(HEATHROW, T0);
        sim.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 1..70);
        let row = |sim: &Sim| sim.flight_rows().last().unwrap().clone();
        let times = |body: &Value| -> Vec<i64> {
            body["points"].as_array().unwrap().iter().map(|p| p[0].as_i64().unwrap()).collect()
        };
        // In the air: two stored segments and the open one, joined, every point once.
        let mid = T0 + 70 * MIN;
        let segments = stored_segments(&sim);
        assert_eq!(segments.len(), 2);
        assert_eq!(flight_track_window(&row(&sim), mid), (T0, mid));
        let body = flight(&sim.t, ICAO, T0, Some(row(&sim)), &segments, mid).unwrap();
        let at = times(&body);
        assert!(at.windows(2).all(|w| w[0] < w[1]), "sorted, and the points two segments share come once");
        // It starts on the last fix on the ground, not on the taxiing before it.
        assert_eq!((at[0], at[1], *at.last().unwrap()), (T0, T0 + MIN, mid - 10_000));
        assert_eq!(body["points"][0], json!([T0, 51.4707, -0.4599, 0, 15.0, 160.0]));
        assert_eq!(body["flight"]["status"], "airborne");
        // Memory alone answers for a leg whose row has not been read.
        assert_eq!(times(&flight(&sim.t, ICAO, T0, None, &[], mid).unwrap()).first(), Some(&(T0 + 59 * MIN)));
        assert_eq!(flight(&sim.t, ICAO, T0 + 1, None, &[], mid), None);
        assert_eq!(flight(&sim.t, Icao(1), T0, None, &[], mid), None);

        // Landed: the track ends on the landing, and the taxiing after it is left out.
        sim.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 70..TRIP_MIN);
        let down = T0 + TRIP_MIN * MIN;
        sim.feed(fix(down, BARCELONA, None, 120.0));
        sim.taxi(BARCELONA, down + 3 * MIN);
        let now = down + 4 * MIN;
        assert_eq!(flight_track_window(&row(&sim), now), (T0, down));
        let segments = stored_segments(&sim);
        let body = flight(&sim.t, ICAO, T0, Some(row(&sim)), &segments, now).unwrap();
        let at = times(&body);
        assert_eq!((at[0], *at.last().unwrap()), (T0, down));
        assert_eq!(body["points"].as_array().unwrap().last().unwrap()[3], 0);
        let highest = body["points"].as_array().unwrap().iter().map(|p| p[3].as_i64().unwrap()).max();
        assert_eq!((highest, &body["flight"]["max_alt_ft"]), (Some(36_000), &json!(36_000)));
        assert_eq!((&body["flight"]["status"], &body["now_ms"]), (&json!("landed"), &json!(now)));

        // `/v1/aircraft/{icao}/history` is as it was: the same segments, whole, and the open one.
        let h = history(&sim.t, ICAO, T0 - MIN, now, &[], &segments);
        let keys: Vec<&str> = h.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["icao", "from_ms", "to_ms", "stays", "segments"]);
        let listed = h["segments"].as_array().unwrap();
        assert_eq!(listed.len(), segments.len() + 1);
        assert_eq!((&listed[0]["open"], &listed.last().unwrap()["open"]), (&json!(false), &json!(true)));
        let in_history: Vec<i64> =
            listed.iter().flat_map(|s| s["points"].as_array().unwrap()).map(|p| p[0].as_i64().unwrap()).collect();
        assert!(at.iter().all(|t| in_history.contains(t)));
        assert!(in_history.iter().any(|t| *t < T0) && in_history.iter().any(|t| *t > down));
    }

    #[test]
    fn a_board_counts_its_landings_by_what_each_row_says_of_its_own() {
        // Gran Canaria on 28 December 2026: "18 of the 75 landings were not heard" above 75
        // rows that each said "landing not heard". 57 were found on the ground there after a
        // touchdown nobody heard, and the count held only the 18 never heard on the ground.
        let mut sim = Sim::new();
        sim.taxi(HEATHROW, T0);
        sim.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 1..TRIP_MIN - 14);
        // Silent for 15 minutes, then heard at the stand.
        let down = T0 + (TRIP_MIN + 1) * MIN;
        sim.feed(fix(down, BARCELONA, None, 6.0));
        let at_lebl = board(&sim.t, airports::find("LEBL").unwrap(), None, 50, down + MIN);
        let leg = &at_lebl["arrivals"][0];
        assert_eq!(
            (&leg["landing"], &leg["landing_observed"], &leg["landed_ms"]),
            (&json!("found"), &json!(false), &Value::Null)
        );
        let counts = &at_lebl["counts"];
        assert_eq!(
            (&counts["arrivals"], &counts["arrivals_found"], &counts["arrivals_inferred"]),
            (&json!(1), &json!(1), &json!(0))
        );
        // Whatever the board holds, the two counts are the rows that say so.
        for body in [at_lebl, board(&flown().0.t, airports::find("LEBL").unwrap(), None, 50, flown().1 + MIN), {
            let (heli, at, then) = crate::flight::tests::helicopter_unheard();
            board(&heli.t, at, None, 50, then)
        }] {
            let said = |how: &str| body["arrivals"].as_array().unwrap().iter().filter(|f| f["landing"] == how).count();
            assert_eq!(body["counts"]["arrivals_found"], said("found"));
            assert_eq!(body["counts"]["arrivals_inferred"], said("inferred"));
            assert_eq!(body["counts"]["arrivals"], said("found") + said("inferred") + said("observed"));
        }
    }

    #[test]
    fn a_board_lists_arrivals_departures_and_who_is_on_the_ground() {
        let (mut sim, down) = flown();
        let now = down + 4 * MIN;
        let (egll, lebl) = (airports::find("EGLL").unwrap(), airports::find("LEBL").unwrap());
        let id = format!("4ca6fb-{T0}");
        let at_lebl = board(&sim.t, lebl, None, 50, now);
        let keys: Vec<&str> = at_lebl.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "now_ms",
                "airport",
                "window_ms",
                "counts",
                "arrivals",
                "inbound",
                "departures",
                "ground",
                "ground_inferred",
                "usual"
            ]
        );
        assert_eq!(at_lebl["airport"], json!({ "icao": "LEBL", "iata": "BCN", "lat": 41.2971, "lon": 2.0785 }));
        assert_eq!(
            at_lebl["counts"],
            json!({ "arrivals": 1, "arrivals_found": 0, "arrivals_inferred": 0, "inbound": 0, "departures": 0, "ground": 1, "ground_inferred": 0 })
        );
        assert_eq!(at_lebl["inbound"], json!([]));
        assert_eq!((ids(&at_lebl["arrivals"]), ids(&at_lebl["departures"])), (vec![id.as_str()], vec![]));
        // It is still taxiing in, and the row says which leg brought it.
        let on_ground = &at_lebl["ground"][0];
        let keys: Vec<&str> = on_ground.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            ["icao", "callsign", "reg", "type", "category", "state", "lat", "lon", "last_seen_ms", "gs_kt", "flight"]
        );
        assert_eq!((&on_ground["state"], &on_ground["flight"]["id"]), (&json!("active"), &json!(id)));
        let at_egll = board(&sim.t, egll, Some(BoardKind::Departures), 50, now);
        assert_eq!(
            at_egll["counts"],
            json!({ "arrivals": 0, "arrivals_found": 0, "arrivals_inferred": 0, "inbound": 0, "departures": 1, "ground": 0, "ground_inferred": 0 })
        );
        assert_eq!(ids(&at_egll["departures"]), [id.as_str()]);
        assert!(
            at_egll.get("arrivals").is_none() && at_egll.get("ground").is_none() && at_egll.get("inbound").is_none()
        );

        // Parked after 3 minutes of silence at the stand, and off again an hour later: the next
        // leg joins the departures, and the arrival stays on the board.
        sim.feed(fix(now, BARCELONA, None, 0.0));
        sim.silence(now, now + 5 * MIN);
        let parked = board(&sim.t, lebl, Some(BoardKind::Ground), 50, now + 5 * MIN);
        let row = &parked["ground"][0];
        let keys: Vec<&str> = row.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "icao",
                "callsign",
                "reg",
                "type",
                "category",
                "state",
                "lat",
                "lon",
                "since_ms",
                "last_seen_ms",
                "flight"
            ]
        );
        assert_eq!((&row["state"], &row["last_seen_ms"]), (&json!("parked"), &json!(now)));
        let off = down + 60 * MIN;
        sim.taxi(BARCELONA, off);
        sim.fly(BARCELONA, HEATHROW, off, TRIP_MIN, 1..5);
        let later = board(&sim.t, lebl, None, 50, off + 5 * MIN);
        assert_eq!(
            later["counts"],
            json!({ "arrivals": 1, "arrivals_found": 0, "arrivals_inferred": 0, "inbound": 0, "departures": 1, "ground": 0, "ground_inferred": 0 })
        );
        assert_eq!(ids(&later["departures"]), [format!("4ca6fb-{off}")]);
        assert_eq!(later["departures"][0]["status"], "airborne");
        // After 12 hours the arrival has left the board.
        sim.t.sweep(down + RECENT_MS + 1);
        assert_eq!(board(&sim.t, lebl, None, 50, down + RECENT_MS + 1)["counts"]["arrivals"], 0);
    }

    /// `DISABLED_FEEDS` and `PERMITTED_FEEDS` are how an operator keeps to a feed's terms, and
    /// those cover what the feed gave before, not only the calls to come.
    #[test]
    fn what_a_feed_gave_is_not_served_once_it_is_switched_off_and_is_served_again_when_it_is_back() {
        // adsb.fi alone heard the flight to Barcelona and the aircraft park there.
        let (mut sim, down) = flown();
        let parked_at = down + 4 * MIN;
        sim.feed(fix(parked_at, BARCELONA, None, 0.0));
        sim.silence(parked_at, parked_at + 5 * MIN);
        let now = parked_at + 5 * MIN;
        let lebl = airports::find("LEBL").unwrap();
        let segments = stored_segments(&sim);
        let row = sim.flight_rows().last().unwrap().clone();
        let stay = open_stay(ICAO.0, BARCELONA.0, BARCELONA.1, true, down + 3 * MIN, parked_at);
        let query = Query::parse("4ca6fb").unwrap();
        // What each route that serves a position, a track or a leg lists.
        let served = |t: &Tracker, now: i64| -> Vec<usize> {
            let len = |v: &Value| v.as_array().map_or(0, Vec::len);
            let one = one(t, ICAO, std::slice::from_ref(&stay), now).unwrap();
            let history = history(t, ICAO, T0, now, std::slice::from_ref(&stay), &segments);
            let board = board(t, lebl, None, 50, now);
            vec![
                len(&v2_point(t, BARCELONA.0, BARCELONA.1, 50.0, false, now)["ac"]),
                len(&stationary(t, &[WORLD], false, now)["stays"]),
                len(&search(t, &query, 10, false, now)["results"]),
                len(&one["stays"]) + usize::from(!one["motion"].is_null()) + len(&one["sources"]),
                len(&history["stays"]) + len(&history["segments"]),
                len(&aircraft_flights(t, ICAO, vec![row.clone()], now)["flights"]),
                flight(t, ICAO, T0, Some(row.clone()), &segments, now).map_or(0, |f| len(&f["points"])),
                usize::from(flight(t, ICAO, T0, None, &[], now).is_some()),
                len(&board["arrivals"]) + len(&board["ground"]),
                stats(t, now)["parked"].as_u64().unwrap() as usize,
            ]
        };
        let before = served(&sim.t, now);
        assert!(before.iter().all(|n| *n > 0), "{before:?}");
        assert!(!sim.t.withholds(T0));

        // The default: adsb.fi and OpenSky are not permitted. Nothing of the flight is served.
        sim.t.bar(feeds::switches(None, None).off);
        assert_eq!(served(&sim.t, now), vec![0; before.len()]);
        assert!(sim.t.withholds(T0) && sim.t.withholds(parked_at + 61_000) && !sim.t.withholds(parked_at + 61_001));
        assert_eq!(aircraft(&sim.t, &[WORLD], now)["count"], 0);

        // adsb.lol hears the aircraft fly back an hour later. That leg is served, the old one
        // still is not, and the aircraft is live from adsb.lol's fix.
        let off = down + 60 * MIN;
        for i in 1..5 {
            let mut f = fix(off + i * MIN, (BARCELONA.0 + i as f64 * 0.1, BARCELONA.1), Some(i as i32 * 2_000), 300.0);
            f.fix.source = SourceId::AdsbLol;
            sim.feed(f);
        }
        let later = off + 5 * MIN;
        let live = aircraft(&sim.t, &[WORLD], later);
        assert_eq!((&live["count"], &live["aircraft"][0]["src"]), (&json!(1), &json!("adsb.lol")));
        let rows: Vec<FlightRow> = sim.flight_rows().cloned().collect();
        let listed = aircraft_flights(&sim.t, ICAO, rows.clone(), later);
        let firsts: Vec<i64> =
            listed["flights"].as_array().unwrap().iter().map(|f| f["first_seen_ms"].as_i64().unwrap()).collect();
        assert!(!firsts.is_empty() && firsts.iter().all(|at| *at > parked_at + 61_000), "{firsts:?}");
        assert_eq!(board(&sim.t, lebl, None, 50, later)["counts"]["arrivals"], 0);

        // A fix of a switched-off feed that still arrives is not served either.
        sim.feed(fix(later, BARCELONA, Some(9_000), 300.0));
        assert_eq!(aircraft(&sim.t, &[WORLD], later + 1_000)["aircraft"][0]["src"], "adsb.lol");

        // Permitted again: nothing was deleted, so the first leg and its track are back.
        sim.t.bar(feeds::switches(None, Some("adsb.fi,opensky")).off);
        let back = aircraft_flights(&sim.t, ICAO, rows, later + 2_000);
        assert!(ids(&back["flights"]).contains(&format!("4ca6fb-{T0}").as_str()));
        assert!(flight(&sim.t, ICAO, T0, Some(row.clone()), &segments, later + 2_000).is_some());

        // After a restart the tracker knows a feed's last hour, not its last fix: what began
        // up to the end of that hour and the minute its last fix could be fused is withheld,
        // and nothing that began after the start, when memory was empty.
        let hour = parked_at - parked_at.rem_euclid(3_600_000);
        let mut t = Tracker::new();
        t.restore_feed_last(&[crate::tracker::FeedLastRow::of_hour(SourceId::AdsbFi, hour)], later);
        t.bar(feeds::switches(None, None).off);
        assert!(t.withholds(parked_at) && t.withholds(hour + 3_600_000) && !t.withholds(hour + 3_661_000));
        let mut t = Tracker::new();
        t.restore_feed_last(&[crate::tracker::FeedLastRow::of_hour(SourceId::AdsbFi, hour)], hour + 60_000);
        t.bar(feeds::switches(None, None).off);
        assert!(t.withholds(hour + 60_000) && !t.withholds(hour + 60_001));
        // A feed that never gave a fix withholds nothing.
        let mut t = Tracker::new();
        t.bar([true; SourceId::COUNT]);
        assert!(!t.withholds(0));
    }

    /// What `tests/fixtures/jfk-after-switch-off.json` recorded of the live backend: when it
    /// started with OpenSky off, the hour OpenSky last gave a fix in, and each aircraft as
    /// `(icao, airport it landed at, its fixes with when the backend had each)`.
    struct Recorded {
        start_ms: i64,
        opensky_hour_ms: i64,
        aircraft: Vec<(Icao, AirportId, Heard)>,
    }

    /// Fixes, each with when the backend had it.
    type Heard = Vec<(i64, Report)>;

    fn recorded() -> Recorded {
        let path = format!("{}/tests/fixtures/jfk-after-switch-off.json", env!("CARGO_MANIFEST_DIR"));
        let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let text = |v: &Value| v.as_str().map(crate::model::Text::new);
        let aircraft = v["aircraft"].as_array().unwrap().iter().map(|a| {
            let icao = Icao(u32::from_str_radix(a["icao"].as_str().unwrap(), 16).unwrap());
            let fixes = a["fixes"].as_array().unwrap().iter().map(|f| {
                let tele = crate::model::Telemetry {
                    baro_rate_fpm: f["vert_rate_fpm"].as_i64().map(|r| r as i16),
                    ..Default::default()
                };
                let fix = Fix {
                    source: SourceId::from_name(f["src"].as_str().unwrap()).unwrap(),
                    icao,
                    at_ms: f["at_ms"].as_i64().unwrap(),
                    lat: f["lat"].as_f64().unwrap(),
                    lon: f["lon"].as_f64().unwrap(),
                    alt_ft: f["alt_ft"].as_i64().map(|a| a as i32),
                    ground: f["ground"].as_bool().unwrap(),
                    gs_kt: f["gs_kt"].as_f64().map(|g| g as f32),
                    track_deg: f["track"].as_f64().map(|t| t as f32),
                    kind: crate::model::FixKind::Adsb,
                    epu_m: 30.0,
                    tele,
                };
                let report = Report {
                    fix,
                    callsign: text(&a["callsign"]),
                    reg: text(&a["reg"]),
                    type_code: text(&a["type"]),
                    category: None,
                };
                (f["heard_ms"].as_i64().unwrap(), report)
            });
            (icao, airports::find(a["lands"].as_str().unwrap()).unwrap(), fixes.collect())
        });
        Recorded {
            start_ms: v["start_ms"].as_i64().unwrap(),
            opensky_hour_ms: v["opensky_last_hour_ms"].as_i64().unwrap(),
            aircraft: aircraft.collect(),
        }
    }

    /// A tracker started as the live backend was: OpenSky, which ran in the hour of the start,
    /// is off, and adsb.fi is permitted.
    fn started_with_opensky_off(r: &Recorded) -> Tracker {
        let mut t = Tracker::new();
        t.restore_feed_last(&[crate::tracker::FeedLastRow::of_hour(SourceId::OpenSky, r.opensky_hour_ms)], r.start_ms);
        t.bar(feeds::switches(None, Some("adsb.fi")).off);
        t
    }

    /// Feeds `fixes` in the order the backend had them, with a sweep a minute between them as
    /// the ticks make. Returns the writes.
    fn replay(t: &mut Tracker, mut fixes: Vec<(i64, Report)>) -> Vec<Write> {
        fixes.sort_by_key(|(heard_ms, _)| *heard_ms);
        let mut writes = Vec::new();
        let mut swept = fixes.first().map_or(0, |(heard_ms, _)| *heard_ms);
        for (heard_ms, report) in fixes {
            while swept + MIN <= heard_ms {
                swept += MIN;
                writes.extend(t.sweep(swept));
            }
            t.ingest(vec![report], heard_ms);
            writes.extend(t.settle(heard_ms));
        }
        writes
    }

    fn flight_rows_of(writes: &[Write], icao: Icao) -> Vec<FlightRow> {
        let mut rows: Vec<FlightRow> = Vec::new();
        for w in writes {
            if let Write::UpsertFlight { row, .. } = w
                && row.icao == i64::from(icao.0)
            {
                rows.retain(|r| r.started_ms != row.started_ms);
                rows.push((**row).clone());
            }
        }
        rows
    }

    /// 26 December 2026: the backend started at 00:15:00 UTC with OpenSky switched off for the
    /// first time. For 45 minutes JFK's board listed no landing and LaGuardia's none, while
    /// O'Hare's listed 59: `/v1/aircraft/461f08/flights` was empty though FIN15 had been heard
    /// flying since 3 s after the start, and landed at JFK. Every leg that began in the first
    /// minute was withheld as if OpenSky could have been in it.
    #[test]
    fn a_leg_that_began_after_a_start_with_a_feed_switched_off_is_served_and_lands_on_the_board() {
        let r = recorded();
        let mut t = started_with_opensky_off(&r);
        // What the instance before stored is withheld up to the start, and nothing after it.
        assert_eq!(t.withheld_to_ms(), Some(r.start_ms));
        assert!(t.withholds(r.start_ms) && !t.withholds(r.start_ms + 1));

        let fixes: Vec<(i64, Report)> = r.aircraft.iter().flat_map(|(_, _, fixes)| fixes.clone()).collect();
        let now = fixes.iter().map(|(heard_ms, _)| *heard_ms).max().unwrap() + 1_000;
        let writes = replay(&mut t, fixes);
        for (icao, airport, fixes) in &r.aircraft {
            let first = fixes[0].1.fix.at_ms;
            let listed = aircraft_flights(&t, *icao, flight_rows_of(&writes, *icao), now);
            assert_eq!(listed["count"], 1, "{icao}");
            let leg = &listed["flights"][0];
            assert_eq!((&leg["first_seen_ms"], &leg["status"]), (&json!(first), &json!("landed")), "{icao}");
            assert_eq!(leg["destination"]["icao"], airport.get().ident, "{icao}");
            // First heard in the air, so no origin is claimed, and nothing is predicted once down.
            assert_eq!((&leg["origin"], &leg["predicted"]), (&Value::Null, &Value::Null), "{icao}");
            let arrivals = board(&t, *airport, Some(BoardKind::Arrivals), 50, now);
            let landed: Vec<&str> =
                arrivals["arrivals"].as_array().unwrap().iter().map(|l| l["icao"].as_str().unwrap()).collect();
            assert!(landed.contains(&icao.to_string().as_str()), "{icao} {landed:?}");
        }
        // FIN15, 3 s after the start: the leg the live backend withheld for its whole flight.
        let (fin, kjfk, _) = &r.aircraft[0];
        assert_eq!(t.leg(*fin).unwrap().started_ms, r.start_ms + 2_882);
        // Its landing was not heard here, 22 minutes after its last fix in the air: observed
        // and unobserved stay apart. JBU348's and DAL434's were heard to the fix.
        let observed = |icao: Icao| t.leg(icao).unwrap().landed_ms;
        assert_eq!(observed(*fin), None);
        assert_eq!(observed(r.aircraft[1].0), Some(1_798_247_807_170));
        assert_eq!(observed(r.aircraft[2].0), Some(1_798_248_275_797));
        assert_eq!(board(&t, *kjfk, None, 50, now)["counts"]["arrivals"], 2);
        assert_eq!(board(&t, airports::find("KLGA").unwrap(), None, 50, now)["counts"]["arrivals"], 1);
    }

    /// A fix can be measured before the start and fetched after it. It would begin a leg at a
    /// time that is withheld, so it begins none, and the next fix does.
    #[test]
    fn a_fix_measured_before_the_switch_begins_nothing_and_what_was_stored_before_stays_withheld() {
        let r = recorded();
        let mut t = started_with_opensky_off(&r);
        let (icao, _, fixes) = &r.aircraft[0];
        let mut stale = fixes[0].1.clone();
        stale.fix.at_ms = r.start_ms - 4_000;
        assert_eq!(t.ingest(vec![stale.clone()], r.start_ms + 3_000), 0);
        assert!(t.settle(r.start_ms + 3_000).is_empty() && t.craft(*icao).is_none());
        assert_eq!(t.ingest(vec![fixes[0].1.clone()], fixes[0].0), 1);
        let writes = t.settle(fixes[0].0);
        assert_eq!(t.leg(*icao).map(|f| f.started_ms), Some(fixes[0].1.fix.at_ms));

        // A leg the instance before stored, in the air since before the start, may hold
        // OpenSky's positions: it stays withheld, and so does its row.
        let mut before = flight_rows_of(&writes, *icao).remove(0);
        before.started_ms = r.start_ms - 20 * MIN;
        assert_eq!(aircraft_flights(&t, *icao, vec![before], fixes[0].0)["count"], 0);

        // OpenSky last heard in an hour long over: withheld to the end of that hour and the
        // minute its last fix could still be fused, as before.
        let mut t = Tracker::new();
        t.restore_feed_last(
            &[crate::tracker::FeedLastRow::of_hour(SourceId::OpenSky, r.opensky_hour_ms)],
            r.start_ms + 5 * 3_600_000,
        );
        t.bar(feeds::switches(None, Some("adsb.fi")).off);
        assert_eq!(t.withheld_to_ms(), Some(r.opensky_hour_ms + 3_660_000));
    }

    /// The fix makes legs visible. It must not make landings: JBU348's approach to JFK as it
    /// was heard, down to 125 kt at the threshold, but flown as a go-around, is no arrival.
    #[test]
    fn an_approach_that_goes_around_is_not_a_landing() {
        let r = recorded();
        let mut t = started_with_opensky_off(&r);
        let (icao, kjfk, fixes) = &r.aircraft[1];
        let mut approach: Vec<(i64, Report)> = fixes.iter().filter(|(_, f)| !f.fix.ground).cloned().collect();
        let (heard_ms, low) = approach.last().unwrap().clone();
        assert_eq!((low.fix.alt_ft, low.fix.gs_kt), (Some(-200), Some(125.5)));
        // Not recorded: it climbs straight out along the runway, 25 s a fix.
        for i in 1..=6 {
            let mut up = low.clone();
            up.fix.at_ms += i * 25_000;
            up.fix.lat += i as f64 * 0.0078;
            up.fix.lon -= i as f64 * 0.0172;
            up.fix.alt_ft = Some(-200 + i as i32 * 600);
            up.fix.gs_kt = Some(150.0);
            up.fix.tele.baro_rate_fpm = Some(1_800);
            approach.push((heard_ms + i * 25_000, up));
        }
        let end = approach.last().unwrap().0;
        let mut writes = replay(&mut t, approach);
        let leg = t.leg(*icao).unwrap();
        assert_eq!((leg.status.name(), leg.dest, leg.landed_ms), ("airborne", None, None));
        assert_eq!(board(&t, *kjfk, None, 50, end + 1_000)["counts"]["arrivals"], 0);
        // Never heard again: lost while climbing, not landed at the airport it flew over.
        let mut at = end;
        while at <= end + 31 * MIN {
            at += MIN;
            writes.extend(t.sweep(at));
        }
        let listed = aircraft_flights(&t, *icao, flight_rows_of(&writes, *icao), at);
        assert_eq!(
            (&listed["flights"][0]["status"], &listed["flights"][0]["destination"]),
            (&json!("lost"), &Value::Null)
        );
        assert_eq!(board(&t, *kjfk, None, 50, at)["counts"]["arrivals"], 0);
    }

    const JFK: (f64, f64) = (40.6394, -73.7793);
    const JFK_MIN: i64 = 460;

    /// BAW117 flew from Heathrow to New York on two days, and is 200 minutes into the third.
    pub(super) fn predicted() -> (Sim, i64) {
        let mut sim = Sim::named("BAW117");
        sim.hop(T0, HEATHROW, JFK, JFK_MIN);
        sim.hop(T0 + DAY_MS, HEATHROW, JFK, JFK_MIN);
        let third = T0 + 2 * DAY_MS;
        sim.taxi(HEATHROW, third);
        sim.fly(HEATHROW, JFK, third, JFK_MIN, 1..200);
        (sim, third + 200 * MIN)
    }

    /// Flights heard on skytrace.skylog.lat on 2026-12-26, each with the airport it was seen
    /// to leave and the route VRS standing data lists for its number. The origin observed
    /// decides what the published route is worth: nothing when the route does not leave
    /// there, and the leg that starts there when it has stops.
    #[test]
    fn a_published_route_is_believed_only_from_the_airport_the_flight_was_seen_to_leave() {
        let at = |code: &str| airports::find(code).map(|a| (a.get().lat, a.get().lon)).unwrap();
        // The callsign, where it left, the listed route, how long the last listed airport is
        // away, and where it is expected.
        type Heard = (&'static str, &'static str, &'static [&'static str], i64, Option<&'static str>);
        let heard: [Heard; 6] = [
            // Left Los Angeles; the phone had San Jose to San Diego for it, this table Santa Ana to Boise.
            ("ASA523", "KLAX", &["KSNA", "KBOI"], 85, None),
            ("ASA1408", "KATL", &["KSEA", "KBUR"], 240, None),
            ("DAL1065", "KATL", &["KSEA", "KJFK"], 95, None),
            // The route ends where this flight began: it is the flight in, not this one.
            ("DAL279", "KATL", &["LIRN", "KATL"], 600, None),
            // A route with stops: the leg that starts at the origin, from the middle or the start.
            ("UAL1398", "KORD", &["KCOS", "KORD", "KATL"], 80, Some("KATL")),
            ("UAL1170", "KLAX", &["KLAX", "PHNL", "KSFO"], 45, Some("PHNL")),
        ];
        for (callsign, from, listed, minutes, want) in heard {
            let mut steps: Vec<(&str, &str)> =
                standing::steps(callsign).iter().map(|(a, b)| (a.get().ident, b.get().ident)).collect();
            let mut pairs: Vec<(&str, &str)> = listed.windows(2).map(|w| (w[0], w[1])).collect();
            steps.sort_unstable();
            pairs.sort_unstable();
            assert_eq!(steps, pairs, "{callsign}: the route as published");
            // Out of where it was seen to leave, towards the far end of the published route:
            // nothing but the origin says the route is not this flight's.
            let (origin, far) = (at(from), at(listed[listed.len() - 1]));
            let far = if far == origin { at(listed[0]) } else { far };
            let mut sim = Sim::named(callsign);
            sim.taxi(origin, T0);
            sim.fly(origin, far, T0, minutes, 1..20);
            let now = T0 + 20 * MIN;
            let leg = flight_json(sim.latest(), now);
            assert_eq!(leg["origin"]["icao"], from, "{callsign}");
            let said = &leg["predicted"];
            assert_eq!(said["destination"]["icao"].as_str(), want, "{callsign}");
            assert_eq!(aircraft(&sim.t, &[WORLD], now)["aircraft"][0].get("predicted").unwrap_or(&Value::Null), said);
            // No airport of the route expects it, but the one the leg from its origin goes to.
            for stop in listed {
                let inbound = board(&sim.t, airports::find(stop).unwrap(), None, 20, now)["counts"]["inbound"].clone();
                assert_eq!(inbound, u64::from(want == Some(*stop)), "{callsign} at {stop}");
            }
            if want.is_some() {
                assert_eq!((&said["source"], &said["confidence"]), (&json!("standing"), &Value::Null), "{callsign}");
                assert_eq!(said["few_observations"], false, "{callsign}");
            }
        }
    }

    #[test]
    fn a_prediction_shows_on_the_leg_the_aircraft_row_and_the_boards_apart_from_what_was_observed() {
        let (sim, now) = predicted();
        let (egll, kjfk) = (airports::find("EGLL").unwrap(), airports::find("KJFK").unwrap());
        let row = sim.flight_rows().last().unwrap().clone();
        let leg = aircraft_flights(&sim.t, ICAO, vec![row], now)["flights"][0].clone();
        // Where it landed is not known. Where it is expected to is a field of its own.
        assert_eq!((&leg["status"], &leg["destination"]), (&json!("airborne"), &Value::Null));
        let p = &leg["predicted"];
        let keys: Vec<&str> = p.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "destination",
                "source",
                "confidence",
                "observations",
                "few_observations",
                "distance_remaining_km",
                "eta_ms"
            ]
        );
        assert_eq!(p["destination"], json!({ "icao": "KJFK", "iata": "JFK", "lat": 40.6394, "lon": -73.7793 }));
        // Two flights to the same place are not certainty: (2 + 1) / (2 + 2), and marked as few.
        assert_eq!((&p["source"], &p["confidence"], &p["observations"]), (&json!("learned"), &json!(0.75), &json!(2)));
        assert_eq!(p["few_observations"], true);
        let left = p["distance_remaining_km"].as_f64().unwrap();
        assert!((3_300.0..3_400.0).contains(&left), "{left} km to go of 5,540");
        // 260 minutes of flight are left, and 9 are allowed for the descent. The scripted
        // speed is that of a straight line on the map, a little slower than the great circle needs.
        let eta_min = (p["eta_ms"].as_i64().unwrap() - now) / MIN;
        assert!((260..=280).contains(&eta_min), "the ETA is {eta_min} minutes away");

        let live = aircraft(&sim.t, &[WORLD], now);
        assert_eq!(live["aircraft"][0]["predicted"], *p);
        assert_eq!(live["aircraft"][0].as_object().unwrap().keys().next_back().map(String::as_str), Some("predicted"));
        assert_eq!(one(&sim.t, ICAO, &[], now).unwrap()["live"]["predicted"], *p);

        // New York lists it as inbound, never as an arrival.
        let at_jfk = board(&sim.t, kjfk, None, 50, now);
        assert_eq!((&at_jfk["counts"]["arrivals"], &at_jfk["counts"]["inbound"]), (&json!(0), &json!(1)));
        assert_eq!((ids(&at_jfk["inbound"]), ids(&at_jfk["arrivals"])), (vec![leg["id"].as_str().unwrap()], vec![]));
        assert_eq!(at_jfk["inbound"][0], leg);
        let arrivals = board(&sim.t, kjfk, Some(BoardKind::Arrivals), 50, now);
        let keys: Vec<&str> = arrivals.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["now_ms", "airport", "window_ms", "counts", "arrivals", "inbound", "usual"]);
        // Heathrow's departures say where it is expected.
        let at_egll = board(&sim.t, egll, Some(BoardKind::Departures), 50, now);
        assert_eq!(at_egll["departures"][0]["predicted"]["destination"]["icao"], "KJFK");

        let s = stats(&sim.t, now);
        let mut predictions = s["predictions"].clone();
        let accuracy = predictions.as_object_mut().unwrap().remove("accuracy").unwrap();
        assert_eq!(
            predictions,
            json!({
                "routes": 1,
                "airborne": { "learned": 1, "standing": 0, "none": 0 },
                // On the first day only the published route said New York. On the second
                // the first day's flight did. Both were right.
                "since_start": {
                    "learned": { "right": 1, "wrong": 0, "dropped": 0 },
                    "standing": { "right": 1, "wrong": 0, "dropped": 0 },
                },
            })
        );
        // Both were heard to land in New York, as their first prediction said and as the one
        // of half an hour before did. The published arrival times came once the climb was over.
        let keys: Vec<&str> = accuracy.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["from_ms", "flights", "unpredicted", "predicted_share", "first", "half_hour"]);
        assert_eq!(
            (&accuracy["from_ms"], &accuracy["unpredicted"]),
            (&json!(now - now % DAY_MS - 6 * DAY_MS), &json!(0))
        );
        // Both were given a prediction, so "right" is said of every flight heard to land.
        assert_eq!((&accuracy["flights"], &accuracy["predicted_share"]), (&json!(2), &json!(1.0)));
        for checkpoint in ["first", "half_hour"] {
            let t = &accuracy[checkpoint];
            assert_eq!((&t["flights"], &t["right"], &t["share"]), (&json!(2), &json!(2), &json!(1.0)), "{checkpoint}");
            assert_eq!(t["eta"]["flights"], 2, "{checkpoint}");
        }
        let keys: Vec<&str> = accuracy["first"]["eta"].as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "flights",
                "within_5_min",
                "within_10_min",
                "within_20_min",
                "within_10_min_share",
                "mean_abs_error_s",
                "mean_error_s"
            ]
        );
        assert_eq!(accuracy["half_hour"]["eta"]["within_20_min"], 2);

        let body = prediction_stats(&sim.t, now);
        let keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["now_ms", "retain_ms", "half_hour_ms", "today", "week", "all", "days", "misses"]);
        assert_eq!(body["today"]["first"]["flights"], 0, "the third flight is in the air");
        assert_eq!(body["week"]["first"], accuracy["first"]);
        let week = body["week"]["sources"].as_array().unwrap();
        assert_eq!(week.iter().map(|s| s["source"].as_str().unwrap()).collect::<Vec<_>>(), ["learned", "standing"]);
        // The first flight's route was only published. The second had been flown once.
        let buckets = |source: &Value| -> Vec<(String, u64)> {
            let rows = source["buckets"].as_array().unwrap().iter();
            rows.map(|b| (b["bucket"].as_str().unwrap().to_string(), b["first"]["right"].as_u64().unwrap())).collect()
        };
        assert_eq!(buckets(&week[0]), [("once".to_string(), 1)]);
        assert_eq!(buckets(&week[1]), [("unseen".to_string(), 1)]);
        let days = body["days"].as_array().unwrap();
        assert_eq!(days.len(), 3);
        assert_eq!(
            days.iter().map(|d| d["first"]["flights"].as_u64().unwrap()).collect::<Vec<_>>(),
            [0, 1, 1],
            "newest first"
        );
        assert_eq!(days[1]["sources"][0]["half_hour"]["right"], 1, "the second day: learned");
        assert_eq!(body["misses"], json!([]));

        // A row without a prediction has no such key, and a landed leg's is null.
        let (flown, down) = flown();
        assert!(aircraft(&flown.t, &[WORLD], down)["aircraft"][0].get("predicted").is_none());
        assert_eq!(flight_json(flown.latest(), down)["predicted"], Value::Null);
    }

    #[test]
    fn the_routes_of_a_flight_number_and_of_an_airport_are_what_was_flown() {
        let (sim, now) = predicted();
        let tried = ["BA117".to_string(), "BAW117".to_string(), "SHT117".to_string()];
        let body = callsign_routes(&sim.t, &tried, now);
        let keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "callsign",
                "tried",
                "now_ms",
                "window_ms",
                "count",
                "routes",
                "standing_as_of",
                "standing",
                "standing_routes"
            ]
        );
        assert_eq!(
            (&body["callsign"], &body["count"], &body["window_ms"]),
            (&json!("BA117"), &json!(1), &json!(30 * DAY_MS))
        );
        let egll = json!({ "icao": "EGLL", "iata": "LHR", "lat": 51.4707, "lon": -0.4599 });
        let kjfk = json!({ "icao": "KJFK", "iata": "JFK", "lat": 40.6394, "lon": -73.7793 });
        assert_eq!(
            body["routes"],
            json!([{
                "callsign": "BAW117",
                "origin": egll,
                "destination": kjfk,
                "observations": 2,
                "last_seen_ms": T0 + DAY_MS + MIN,
                "share": 1.0,
                "predicts": true,
                // 08:01 UTC, a Friday and a Saturday, 7 h 39 min from take-off to landing.
                "typical_duration_s": 27_540,
                "typical_departure_utc_min": 481,
                "days_utc": [5, 6],
                "distance_km": 5_539.8,
            }])
        );
        // What VRS publishes for the same number, apart.
        assert_eq!(
            body["standing"],
            json!([{ "callsign": "BAW117", "origin": egll, "destination": kjfk, "distance_km": 5_539.8 }])
        );
        assert_eq!(body["standing_routes"], json!([{ "callsign": "BAW117", "stops": [egll, kjfk] }]));
        assert_eq!(body["standing_as_of"].as_str().map(str::len), Some(10));
        let none = callsign_routes(&sim.t, &["GABCD".to_string()], now);
        assert_eq!((&none["count"], &none["routes"], &none["standing"]), (&json!(0), &json!([]), &json!([])));
        assert_eq!(none["standing_routes"], json!([]));

        // Out and back, Dallas to Atlanta to Dallas: three stops in the order flown, and the
        // two steps in that order too. Sorted by airport they read Atlanta, Dallas, Atlanta.
        let there = callsign_routes(&sim.t, &["AAL1008".to_string()], now);
        let icaos = |v: &Value, key: &str| -> Vec<String> {
            v.as_array().unwrap().iter().map(|a| a[key]["icao"].as_str().unwrap_or_default().to_string()).collect()
        };
        let stops: Vec<&str> = there["standing_routes"][0]["stops"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["icao"].as_str().unwrap())
            .collect();
        assert_eq!(stops, ["KDFW", "KATL", "KDFW"]);
        assert_eq!(icaos(&there["standing"], "origin"), ["KDFW", "KATL"]);
        assert_eq!(icaos(&there["standing"], "destination"), ["KATL", "KDFW"]);

        let map = airport_routes(&sim.t, airports::find("LHR").unwrap(), 200, now);
        let keys: Vec<&str> = map.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["now_ms", "airport", "window_ms", "count", "observations", "routes"]);
        assert_eq!((&map["airport"], &map["count"], &map["observations"]), (&egll, &json!(1), &json!(2)));
        assert_eq!(
            map["routes"],
            json!([{ "destination": kjfk, "observations": 2, "callsigns": 1, "last_seen_ms": T0 + DAY_MS + MIN, "distance_km": 5_539.8 }])
        );
        // Nothing was seen to leave New York, and 31 days on nothing is left of Heathrow's.
        assert_eq!(airport_routes(&sim.t, airports::find("JFK").unwrap(), 200, now)["count"], 0);
        assert_eq!(airport_routes(&sim.t, airports::find("LHR").unwrap(), 200, now + 31 * DAY_MS)["count"], 0);
        assert_eq!(callsign_routes(&sim.t, &tried, now + 31 * DAY_MS)["count"], 0);
    }

    #[test]
    fn an_airports_routes_are_ordered_by_the_flights_of_late_not_by_the_count_since_they_were_learned() {
        use crate::routes::{Callsign, Observation};
        let mut t = Tracker::new();
        let airport = |code: &str| airports::find(code).unwrap();
        let mut learn = |callsign: &str, to: &str, left_ms: i64| {
            let callsign = Callsign::parse(callsign).unwrap();
            let o = Observation { callsign, origin: airport("EGLL"), dest: airport(to), left_ms, duration_s: None };
            t.flights.routes.learn(&o);
        };
        // One flight a day to New York for 100 days, and 10 a day to Barcelona for the last week.
        (0..100).for_each(|day| learn("BAW117", "KJFK", T0 + day * DAY_MS));
        for day in 93..100 {
            (0..10).for_each(|n| learn(&format!("VLG{}", 100 + n), "LEBL", T0 + day * DAY_MS + n * MIN));
        }
        let map = airport_routes(&t, airport("EGLL"), 200, T0 + 100 * DAY_MS);
        let rows: Vec<(&str, u64)> = map["routes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["destination"]["iata"].as_str().unwrap(), r["observations"].as_u64().unwrap()))
            .collect();
        assert_eq!(rows, [("BCN", 70), ("JFK", 100)]);
    }

    #[test]
    fn a_board_lists_the_aircraft_on_the_ground_at_heathrow_without_the_vehicles() {
        let (t, now) = london();
        let heathrow = airports::find("LHR").unwrap();
        let all = board(&t, heathrow, Some(BoardKind::Ground), 50, now);
        let listed: Vec<&str> = all["ground"].as_array().unwrap().iter().map(|r| r["icao"].as_str().unwrap()).collect();
        // Newest fix first. The fixture also has two vehicles and two tower transmitters there.
        assert_eq!(listed, ["407994", "40649f", "4081bc"]);
        assert_eq!(all["counts"]["ground"], 3);
        let near_heathrow =
            |c: &&Craft| c.served().is_some_and(|f| f.ground && distance_m(f.lat, f.lon, 51.4707, -0.4599) <= 7_000.0);
        assert_eq!(t.crafts().filter(near_heathrow).count(), 7);
        assert_eq!(t.crafts().filter(near_heathrow).filter(|c| c.class() != Class::Aircraft).count(), 4);
        // `limit` cuts the list and not the count.
        let one = board(&t, heathrow, Some(BoardKind::Ground), 1, now);
        assert_eq!((one["ground"].as_array().unwrap().len(), &one["counts"]["ground"]), (1, &json!(3)));
        // Gatwick's two are not Heathrow's.
        let gatwick = board(&t, airports::find("EGKK").unwrap(), None, 50, now);
        let there: Vec<&str> =
            gatwick["ground"].as_array().unwrap().iter().map(|r| r["icao"].as_str().unwrap()).collect();
        assert_eq!(there.len(), 2);
        assert!(there.iter().all(|icao| !listed.contains(icao)));
    }

    /// Heathrow at 10:00 UTC on a Tuesday, after eight days of departures: BAW283 usually
    /// leaves at 09:10 and was not heard, BAW117 left 14 minutes after its usual time, RYR922
    /// is due to leave, TOM9CB goes on Tuesdays, and BAW2773 is due to arrive.
    pub(super) fn with_habits() -> (Tracker, i64) {
        // Sunday 17 January 2027, 00:00 UTC.
        let sunday = 20_835 * DAY_MS;
        let mut t = Tracker::new();
        let flights = [
            ("BAW283", "EGLL", "KJFK", 9 * 60 + 10, 1),
            ("BAW117", "EGLL", "LEBL", 9 * 60 + 25, 1),
            ("RYR922", "EGLL", "LEBL", 11 * 60 + 5, 1),
            ("TOM9CB", "EGLL", "LEGE", 13 * 60, 7),
            ("BAW2773", "LEBL", "EGLL", 10 * 60 + 40, 1),
        ];
        for (callsign, origin, dest, minute, every) in flights {
            for day in (0..8).filter(|d| (8 - d) % every == 0) {
                let left_ms = sunday + (day + 1) * DAY_MS + (minute + day % 3) * MIN;
                let find = |code| airports::find(code).unwrap();
                t.flights.routes.learn(&routes::Observation {
                    callsign: Callsign::parse(callsign).unwrap(),
                    origin: find(origin),
                    dest: find(dest),
                    left_ms,
                    duration_s: Some(7_200),
                });
            }
        }
        // The Tuesday flight went the week before too.
        let tuesday = sunday + 9 * DAY_MS;
        t.flights.routes.learn(&routes::Observation {
            callsign: Callsign::parse("TOM9CB").unwrap(),
            origin: airports::find("EGLL").unwrap(),
            dest: airports::find("LEGE").unwrap(),
            left_ms: tuesday - 14 * DAY_MS + 13 * 60 * MIN,
            duration_s: Some(7_200),
        });
        let now = tuesday + 10 * 60 * MIN;
        let left_ms = tuesday + (9 * 60 + 39) * MIN;
        let row = FlightRow {
            icao: i64::from(ICAO.0),
            started_ms: left_ms - 20_000,
            callsign: Some("BAW117".into()),
            reg: Some("G-EUYK".into()),
            type_code: Some("A320".into()),
            takeoff_ms: Some(left_ms),
            landed_ms: None,
            status: 0,
            origin: Some("EGLL".into()),
            dest: None,
            max_alt_ft: Some(31_000),
            dist_km: 210.4,
            last_ms: now - 5_000,
            last_lat: 49.9,
            last_lon: 0.4,
            last_alt_ft: Some(31_000),
            touch_and_goes: 0,
        };
        t.flights.restore(vec![row], 1, now);
        t.flights.watch.restore(vec![habits::HabitRow {
            day_ms: tuesday - DAY_MS,
            listed: 40,
            in_window: 33,
            outside: 4,
            unheard: 3,
        }]);
        (t, now)
    }

    #[test]
    fn a_board_says_what_usually_leaves_and_arrives_apart_from_what_was_heard() {
        let (t, now) = with_habits();
        let egll = airports::find("EGLL").unwrap();
        let body = board(&t, egll, None, 50, now);
        let usual = &body["usual"];
        let keys: Vec<&str> = usual.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            ["basis", "ahead_ms", "counts", "departures_heard", "arrivals_heard", "departures", "arrivals"]
        );
        assert_eq!(usual["counts"], json!({ "departures": 3, "arrivals": 1 }));
        let said = |k: &str| -> Vec<(String, String, i64)> {
            let rows = usual[k].as_array().unwrap().iter();
            rows.map(|r| {
                let text = |k: &str| r[k].as_str().unwrap().to_string();
                (text("callsign"), text("state"), (r["usual_ms"].as_i64().unwrap() - now) / MIN)
            })
            .collect()
        };
        let row = |callsign: &str, state: &str, min: i64| (callsign.to_string(), state.to_string(), min);
        assert_eq!(
            said("departures"),
            [row("BAW283", "late", -50), row("RYR922", "due", 65), row("TOM9CB", "due", 180)]
        );
        assert_eq!(said("arrivals"), [row("BAW2773", "due", 160)]);
        let last = now - now.rem_euclid(DAY_MS) - DAY_MS + (11 * 60 + 5 + 1) * MIN;
        assert_eq!(
            usual["departures"][1],
            json!({
                "callsign": "RYR922", "origin": airport_json(egll),
                "destination": airport_json(airports::find("LEBL").unwrap()),
                "usual_ms": now + 65 * MIN, "window_min": 25, "basis": "habit", "state": "due",
                "seen": 7, "of": 7, "weekday": null, "days_utc": [1, 2, 3, 4, 5, 6, 7], "last_left_ms": last,
            })
        );
        assert_eq!(usual["departures"][2]["weekday"], json!({ "seen": 2, "of": 2 }));
        let arrival = &usual["arrivals"][0];
        assert_eq!(arrival["usual_departure_ms"], now + 40 * MIN);
        assert_eq!((&arrival["origin"]["icao"], &arrival["destination"]["icao"]), (&json!("LEBL"), &json!("EGLL")));
        // The flight that was heard is among the departures alone, with how far it left from
        // its habit, which its other lists do not say.
        assert_eq!(
            body["departures"][0]["habit"],
            json!({ "usual_ms": now - 35 * MIN, "off_min": 14, "window_min": 25 })
        );
        // One list and its count alone, cut to the limit.
        let one = board(&t, egll, Some(BoardKind::Departures), 1, now);
        assert_eq!((one["usual"]["departures"].as_array().unwrap().len(), one["usual"].get("arrivals")), (1, None));
        assert_eq!(one["usual"]["counts"]["departures"], 3);
        assert!(board(&t, egll, Some(BoardKind::Ground), 50, now).get("usual").is_none());
        // An airport nothing was learned of has empty lists, not an absent key.
        let none = board(&t, airports::find("VHHH").unwrap(), None, 50, now);
        assert_eq!((&none["usual"]["departures"], &none["usual"]["arrivals"]), (&json!([]), &json!([])));
        assert_eq!(
            stats(&t, now)["habits"],
            json!({ "from_ms": week_start(now), "listed": 40, "in_window": 33, "outside": 4, "unheard": 3, "share": 0.825 })
        );
    }

    #[test]
    fn stats_count_aircraft_legs_feeds_and_the_busiest_airports() {
        let (t, now) = london();
        let s = stats(&t, now);
        let keys: Vec<&str> = s.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "now_ms",
                "tracked",
                "live",
                "airborne",
                "on_ground",
                "parked",
                "estimated",
                "flights",
                "predictions",
                "habits",
                "feeds",
                "busiest_window_ms",
                "busiest_airports"
            ]
        );
        assert_eq!(
            (&s["tracked"], &s["live"], &s["airborne"], &s["on_ground"], &s["parked"]),
            (&json!(25), &json!(25), &json!(11), &json!(14), &json!(0))
        );
        // Every aircraft first heard in the air opened a leg. The day began at 00:00 UTC.
        assert_eq!(s["flights"], json!({ "today": 11, "day_start_ms": 1_795_824_000_000_i64, "airborne": 11 }));
        let feeds = s["feeds"].as_array().unwrap();
        assert_eq!(
            feeds.iter().map(|f| f["src"].as_str().unwrap()).collect::<Vec<_>>(),
            ["opensky", "adsb.fi", "adsb.lol", "flyitaly"]
        );
        let keys: Vec<&str> = feeds[1].as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            ["src", "ok", "last_ok_ms", "failures", "last_error", "last_error_ms", "next_due_ms", "live", "hour"]
        );
        assert_eq!(
            (&feeds[1]["live"], &feeds[1]["hour"]["fixes"], &feeds[0]["live"]),
            (&json!(25), &json!(25), &json!(0))
        );

        // A feed is ok after a good poll and not after a failed one.
        let (mut sim, down) = flown();
        let now = down + 4 * MIN;
        for (source, outcome) in [
            (SourceId::AdsbFi, crate::feeds::PollOutcome::Ok { fixes: 1 }),
            (SourceId::AdsbLol, crate::feeds::PollOutcome::Failed { error: "HTTP 429".into(), retry_after_ms: None }),
        ] {
            let call = sim.t.aim(source, now);
            sim.t.note_poll(&call, now, &outcome);
        }
        let s = stats(&sim.t, now);
        let ok: Vec<(&Value, &Value)> =
            s["feeds"].as_array().unwrap().iter().map(|f| (&f["ok"], &f["last_error"])).collect();
        assert_eq!(ok[1], (&json!(true), &Value::Null));
        assert_eq!(ok[2], (&json!(false), &json!("HTTP 429")));
        assert_eq!(ok[0], (&json!(false), &Value::Null));
        // One landing at Barcelona in the last hour. The take-off from Heathrow was over two hours ago.
        assert_eq!(
            s["busiest_airports"],
            json!([{ "icao": "LEBL", "iata": "BCN", "lat": 41.2971, "lon": 2.0785, "departures": 0, "arrivals": 1, "movements": 1 }])
        );
        assert_eq!(
            (&s["flights"]["today"], &s["flights"]["airborne"], &s["on_ground"]),
            (&json!(1), &json!(0), &json!(1))
        );
        // Off again: both of Barcelona's movements count, and Heathrow's old one does not.
        sim.taxi(BARCELONA, now + 30 * MIN);
        sim.fly(BARCELONA, HEATHROW, now + 30 * MIN, TRIP_MIN, 1..3);
        let s = stats(&sim.t, now + 33 * MIN);
        assert_eq!(s["busiest_airports"][0]["movements"], 2);
        assert_eq!((s["busiest_airports"].as_array().unwrap().len(), &s["flights"]["airborne"]), (1, &json!(1)));
    }
}

#[cfg(test)]
mod estimated {
    use super::tests::MIN;
    use super::*;
    use crate::flight::tests::{BAW176A, heard};

    /// BAW176A from Kennedy to Heathrow as the deployed backend heard it on 26 December 2026,
    /// last over the Gulf of Saint Lawrence. An estimate is a row of `estimated` and nothing
    /// else: not an aircraft, not live, not on a board.
    #[test]
    fn a_silent_flight_is_listed_as_estimated_and_never_as_an_aircraft() {
        let (mut sim, last) = heard(&BAW176A);
        let icao = Icao(BAW176A.0);
        let world = |sim: &crate::flight::tests::Sim, now: i64| aircraft(&sim.t, &[WORLD], now);
        // Heard a moment ago: an aircraft, and no estimate.
        let body = world(&sim, last + MIN);
        assert_eq!((body["count"].as_u64(), body["estimated"].as_array().map(Vec::len)), (Some(1), Some(0)));
        // Silent for 9 minutes: neither. The estimate starts at 10.
        sim.silence(last + MIN, last + 9 * MIN);
        let body = world(&sim, last + 9 * MIN);
        assert_eq!((body["count"].as_u64(), body["estimated"].as_array().map(Vec::len)), (Some(0), Some(0)));
        sim.silence(last + 10 * MIN, last + 72 * MIN);
        let now = last + 72 * MIN;
        assert!(sim.t.craft(icao).is_none(), "dropped after 30 minutes");
        let body = world(&sim, now);
        assert_eq!((body["count"].as_u64(), body["aircraft"].as_array().map(Vec::len)), (Some(0), Some(0)));
        let rows = body["estimated"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(
            (row["icao"].as_str(), row["callsign"].as_str(), row["type"].as_str(), row["estimated"].as_bool()),
            (Some("400773"), Some("BAW176A"), Some("B772"), Some(true))
        );
        // The last fix is said as it was heard, and the place is somewhere else: 1,392 km on.
        assert_eq!(row["last"], json!({ "fix_ms": last, "lat": 48.38846, "lon": -65.72472 }));
        assert_eq!((row["alt_ft"].as_i64(), row["gs_kt"].as_f64()), (Some(38_000), Some(626.1)));
        let (lat, lon) = (row["lat"].as_f64().unwrap(), row["lon"].as_f64().unwrap());
        let on = great_circle_m(48.38846, -65.72472, lat, lon) / 1000.0;
        assert!((on - 1_391.5).abs() < 1.0 && lon > -48.0 && lon < -46.0, "{on} km on, at {lat} {lon}");
        assert_eq!((row["err_m"].as_f64(), row["destination"]["icao"].as_str()), (Some(460_290.0), Some("EGLL")));
        assert!((row["distance_remaining_km"].as_f64().unwrap() + on - 4_527.2).abs() < 1.0);
        // A row has no source, no fix time of its own and no state: nothing a measured row has.
        for key in ["src", "fix_ms", "kind", "sources", "state", "ground"] {
            assert!(row.get(key).is_none(), "{key}");
        }

        // Listed where the estimate is, not where the aircraft was heard.
        let at = |boxes: &str| {
            aircraft(&sim.t, &parse_bbox(Some(boxes)).unwrap(), now)["estimated"].as_array().unwrap().len()
        };
        assert_eq!((at("-50,50,-44,56"), at("-70,45,-60,50")), (1, 0));
        let point = v2_point(&sim.t, lat, lon, 100.0, false, now);
        assert_eq!((point["total"].as_u64(), point["ac"].as_array().map(Vec::len)), (Some(0), Some(0)));
        assert_eq!(point["estimated"], json!([row]));
        assert_eq!(v2_point(&sim.t, 48.39, -65.72, 250.0, false, now)["estimated"], json!([]));
        // The lookups by address, callsign and registration answer for aircraft that are heard.
        // The one by address lists the estimate apart, as the area replies do.
        let hex = v2_hex(&sim.t, &[icao, Icao(0x4ca6fb)], now);
        assert_eq!((hex["total"].as_u64(), &hex["ac"], &hex["estimated"]), (Some(0), &json!([]), &json!([row])));
        assert_eq!(v2_callsign(&sim.t, "BAW176A", now)["total"], 0);
        // Search finds it by callsign, flight number and address, apart from what is heard.
        let find = |q: &str| search(&sim.t, &Query::parse(q).unwrap(), 8, false, now);
        for (q, how, field, via) in [
            ("baw176a", "exact", "callsign", None),
            ("BAW17", "prefix", "callsign", None),
            ("ba 176a", "exact", "callsign", Some("BA")),
            ("400773", "exact", "icao", None),
        ] {
            let body = find(q);
            assert_eq!((body["total"].as_u64(), &body["results"]), (Some(0), &json!([])), "{q}");
            let hits = body["estimated"].as_array().unwrap();
            assert_eq!(hits.len(), 1, "{q}");
            let hit = hits[0].as_object().unwrap();
            assert_eq!(
                (hit["match"].as_str(), hit["field"].as_str(), hit.get("via").and_then(Value::as_str)),
                (Some(how), Some(field), via),
                "{q}"
            );
            // But for how it matched, the row is the one every other route gives.
            let mut plain = hit.clone();
            plain.retain(|k, _| !["match", "field", "via"].contains(&k.as_str()));
            assert_eq!(&Value::Object(plain), row, "{q}");
        }
        assert_eq!(find("RYR922")["estimated"], json!([]));
        assert_eq!(search(&sim.t, &Query::parse("BAW176A").unwrap(), 0, false, now)["estimated"], json!([]));
        let one = one(&sim.t, icao, &[], now).unwrap();
        assert_eq!((&one["live"], &one["last"], &one["estimated"]), (&Value::Null, &Value::Null, row));

        // Counted apart from the live aircraft, and on no board: it has not arrived.
        let stats = stats(&sim.t, now);
        assert_eq!(
            (stats["live"].as_u64(), stats["airborne"].as_u64(), stats["estimated"].as_u64()),
            (Some(0), Some(0), Some(1))
        );
        assert_eq!(stats["flights"]["airborne"], 0, "the leg is lost, as before");
        let board = board(&sim.t, airports::find("EGLL").unwrap(), None, 20, now + 200 * MIN);
        assert_eq!(board["counts"]["arrivals"], 0);
        assert_eq!(emergencies(&sim.t, now)["count"], 0);

        // A leg that began under a feed that is switched off since is not estimated either.
        let mut barred = [false; SourceId::COUNT];
        barred[SourceId::AdsbFi.index()] = true;
        sim.t.bar(barred);
        assert_eq!(world(&sim, now)["estimated"], json!([]));
    }
}

/// Writes one real reply of every route the Android and web apps call to
/// `contract/fixtures/`, where the apps' own tests parse them. A reply that changes fails
/// here until the files are written again, and then the apps' tests read the new shape:
/// `SKYTRACE_WRITE_FIXTURES=1 cargo test contract`.
#[cfg(test)]
mod contract {
    use super::tests::{
        MIN, ROYAL_LONDON, first_simplifier, flown, hospital_hop, london, open_stay, parked_on_the_roof,
        stored_segments,
    };
    use super::*;
    use crate::feeds::{PollOutcome, parse_adsbfi};
    use crate::flight::tests::{BARCELONA, ICAO, T0, fix};
    use serde_json::json;

    pub(super) fn fixture(name: &str, body: &Value) {
        let path = format!("{}/../contract/fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"));
        if std::env::var_os("SKYTRACE_WRITE_FIXTURES").is_some() {
            std::fs::write(&path, serde_json::to_string_pretty(body).unwrap() + "\n").unwrap();
            return;
        }
        let on_disk = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let stored: Value = serde_json::from_str(&on_disk).unwrap();
        // Compared as text too, so a key that moves or a number that changes its form shows.
        assert!(
            stored == *body && on_disk.trim_end() == serde_json::to_string_pretty(body).unwrap(),
            "{name}.json is not what the backend answers now: run SKYTRACE_WRITE_FIXTURES=1 cargo test contract, \
             then the Android and web tests"
        );
    }

    #[test]
    fn replies_the_apps_parse_are_the_stored_fixtures() {
        // Live traffic around Heathrow, with three aircraft declaring an emergency.
        let (mut t, now) = london();
        fixture("v2_point", &v2_point(&t, 51.47, -0.4543, 10.0, false, now));
        fixture("v2_hex", &v2_hex(&t, &[Icao(0x4ca6fb)], now));
        fixture("health", &health(&t, true, &Value::Null, now));
        let later = now + 5_000;
        let declared = json!({ "now": later, "ac": [
            { "hex": "4ca001", "flight": "EIN1AB", "r": "EI-DVM", "t": "A320", "lat": 53.0, "lon": -6.0, "seen_pos": 1.0,
              "alt_baro": 9000, "gs": 250.0, "track": 95.0, "squawk": "7700", "emergency": "none", "baro_rate": -2500 },
            { "hex": "4ca002", "lat": 53.1, "lon": -6.0, "seen_pos": 1.0, "type": "mlat", "squawk": "7600" },
            { "hex": "4ca003", "lat": 53.2, "lon": -6.0, "seen_pos": 1.0, "squawk": "1000", "emergency": "lifeguard" },
        ]});
        t.ingest(parse_adsbfi(&declared.to_string()).unwrap(), later);
        t.settle(later);
        fixture("v1_emergencies", &emergencies(&t, later));
        fixture("v1_aircraft", &aircraft(&t, &parse_bbox(Some("-7,52,-5,54")).unwrap(), later));

        // Four minutes of silence park those that stood still. One callsign is then heard
        // again on another airframe, so a search lists a live aircraft and a parked one.
        let (mut t, now) = london();
        let later = now + 4 * MIN;
        t.sweep(later);
        fixture("v2_point_parked", &v2_point(&t, 51.47, -0.4543, 5.0, false, later));
        let twin = json!({ "now": later, "ac": [
            { "hex": "4ca000", "flight": "BAW5GU", "lat": 53.0, "lon": -6.0, "seen_pos": 0.0, "alt_baro": 30000,
              "gs": 450.0, "track": 90.0 },
        ]});
        t.ingest(parse_adsbfi(&twin.to_string()).unwrap(), later);
        t.settle(later);
        fixture("v1_search", &search(&t, &Query::parse("baw5gu").unwrap(), 8, false, later));

        // One flight, Heathrow to Barcelona, still taxiing in.
        let (mut sim, down) = flown();
        let now = down + 4 * MIN;
        let lebl = airports::find("LEBL").unwrap();
        let rows: Vec<FlightRow> = sim.flight_rows().cloned().collect();
        let row = rows.last().unwrap().clone();
        let segments = stored_segments(&sim);
        fixture("v1_flights", &aircraft_flights(&sim.t, ICAO, vec![row.clone()], now));
        let tried = ["FR922".to_string(), "RYR922".to_string()];
        fixture("v1_callsign_flights", &callsign_flights(&sim.t, &tried, vec![row.clone()], now));
        fixture("v1_flight", &flight(&sim.t, ICAO, T0, Some(row.clone()), &segments, now).unwrap());
        let before =
            StayRow { ended_ms: Some(T0 - MIN), ..open_stay(ICAO.0, 51.4707, -0.4599, true, T0 - 300 * MIN, T0 - MIN) };
        fixture(
            "v1_history",
            &history(&sim.t, ICAO, T0 - 24 * 60 * MIN, now, std::slice::from_ref(&before), &segments),
        );
        // The same flight as the code deployed before this one stored it: its simplifier kept
        // the cruise as two points half an hour apart, which `bridged` tells from a silence.
        let first: Vec<SegmentRow> = segments.iter().map(first_simplifier).collect();
        let bridged = flight(&sim.t, ICAO, T0, Some(row), &first, now).unwrap();
        assert!(!bridged["bridged"].as_array().unwrap().is_empty());
        fixture("v1_flight_bridged", &bridged);
        fixture("v1_history_bridged", &history(&sim.t, ICAO, T0 - 24 * 60 * MIN, now, &[before], &first));
        fixture("v1_board", &board(&sim.t, lebl, None, 20, now));
        for (source, outcome) in [
            (SourceId::AdsbFi, PollOutcome::Ok { fixes: 1 }),
            (SourceId::AdsbLol, PollOutcome::Failed { error: "HTTP 429".into(), retry_after_ms: None }),
        ] {
            let call = sim.t.aim(source, now);
            sim.t.note_poll(&call, now, &outcome);
        }
        fixture("v1_stats", &stats(&sim.t, now));
        // A flight number flown twice and in the air a third time: what is predicted for it.
        let (ahead, at) = super::tests::predicted();
        let row = ahead.flight_rows().last().unwrap().clone();
        fixture("v1_flights_predicted", &aircraft_flights(&ahead.t, ICAO, vec![row], at));
        fixture("v1_aircraft_predicted", &aircraft(&ahead.t, &[WORLD], at));
        fixture("v1_board_inbound", &board(&ahead.t, airports::find("KJFK").unwrap(), None, 20, at));
        let (kept, tuesday) = super::tests::with_habits();
        fixture("v1_board_usual", &board(&kept, airports::find("EGLL").unwrap(), None, 20, tuesday));
        let tried = ["BA117".to_string(), "BAW117".to_string(), "SHT117".to_string()];
        fixture("v1_routes", &callsign_routes(&ahead.t, &tried, at));
        fixture("v1_routes_stops", &callsign_routes(&ahead.t, &["AAL1008".to_string()], at));
        fixture("v1_airport_routes", &airport_routes(&ahead.t, airports::find("EGLL").unwrap(), 200, at));
        // The same backend's statistics, with two landings scored, and the whole of the scores.
        fixture("v1_stats_predicted", &stats(&ahead.t, at));
        fixture("v1_stats_predictions", &prediction_stats(&ahead.t, at));
        // The weather of Heathrow, from the source's reply of 27 December 2026, asked 10 minutes after it was observed.
        let mut weather = crate::weather::Cache::default();
        let (egll, seen) = (airports::find("EGLL").unwrap(), 1_798_380_000_000);
        assert_eq!(weather.plan(egll, seen), crate::weather::Plan::Fetch("EGLL"));
        match weather.fetched(egll, crate::weather::tests::EGLL, seen) {
            crate::weather::Plan::Answer(200, body) => fixture("v1_airport_weather", &body),
            other => panic!("{other:?}"),
        }
        // BAW176A as it was heard on 26 December 2026, then silent for 1 h 12 min: where it is
        // estimated to be, 250 nm around that place and in the whole world.
        let (mut over, last) = crate::flight::tests::heard(&crate::flight::tests::BAW176A);
        over.silence(last + MIN, last + 72 * MIN);
        fixture("v2_point_estimated", &v2_point(&over.t, 54.0, -43.5, 250.0, false, last + 72 * MIN));
        fixture("v1_aircraft_estimated", &aircraft(&over.t, &[WORLD], last + 72 * MIN));
        // The same aircraft looked up by its address, and searched for by its flight number.
        fixture("v2_hex_estimated", &v2_hex(&over.t, &[Icao(crate::flight::tests::BAW176A.0)], last + 72 * MIN));
        let ba176a = Query::parse("ba 176a").unwrap();
        fixture("v1_search_estimated", &search(&over.t, &ba176a, 8, false, last + 72 * MIN));
        // A helicopter last heard on its approach, 400 ft up and 1 km out, then not heard for
        // 45 minutes: taken to stand at that airport, and never among the measured rows.
        let (heli, at, then) = crate::flight::tests::helicopter_unheard();
        let field = at.get();
        fixture("v1_board_inferred", &board(&heli.t, at, None, 20, then));
        fixture("v2_point_inferred", &v2_point(&heli.t, field.lat, field.lon, 10.0, false, then));
        fixture("v1_aircraft_inferred", &aircraft(&heli.t, &[WORLD], then));
        // The same helicopter looked up by its address and searched for by its registration:
        // the tracker no longer holds it, and both find it in `inferred`.
        let stand = heli.t.inferred(then).next().expect("it stands there");
        fixture("v2_hex_inferred", &v2_hex(&heli.t, &[stand.icao], then));
        let by_reg = Query::parse(stand.reg.as_deref().expect("a registration")).unwrap();
        fixture("v1_search_inferred", &search(&heli.t, &by_reg, 8, false, then));
        let row = heli.flight_rows().last().unwrap().clone();
        fixture("v1_flights_inferred", &aircraft_flights(&heli.t, ICAO, vec![row], then));
        // A helicopter's hop from a heliport to a hospital's roof, and the helicopter parked
        // there an hour on: both ends of the leg and the parked row carry the place's name.
        let hop = hospital_hop();
        let row = hop.flight_rows().last().unwrap().clone();
        fixture("v1_flights_heliport", &aircraft_flights(&hop.t, ICAO, vec![row], T0 + 6 * MIN));
        let roof = parked_on_the_roof("EC35", "A7");
        fixture("v2_point_heliport", &v2_point(&roof, ROYAL_LONDON.0, ROYAL_LONDON.1, 5.0, false, T0 + 60 * MIN));
        fixture("v1_search_heliport", &search(&roof, &Query::parse("hle27").unwrap(), 8, false, T0 + 60 * MIN));
        // Parked at the stand after 3 minutes of silence.
        sim.feed(fix(now, BARCELONA, None, 0.0));
        sim.silence(now, now + 5 * MIN);
        fixture("v1_board_parked", &board(&sim.t, lebl, None, 20, now + 5 * MIN));
    }

    /// `path?key=value` as the Worker hands it to `route`, with `+` and `%XX` decoded.
    fn split(url: &str) -> (&str, Vec<(String, String)>) {
        let decode = |s: &str| {
            let bytes = s.replace('+', " ").into_bytes();
            let mut out = Vec::new();
            let mut i = 0;
            while i < bytes.len() {
                let hex = bytes.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok());
                match (bytes[i], hex.and_then(|h| u8::from_str_radix(h, 16).ok())) {
                    (b'%', Some(byte)) => {
                        out.push(byte);
                        i += 3;
                    }
                    (byte, _) => {
                        out.push(byte);
                        i += 1;
                    }
                }
            }
            String::from_utf8(out).unwrap()
        };
        let (path, query) = url.split_once('?').unwrap_or((url, ""));
        let pairs = query.split('&').filter(|p| !p.is_empty()).map(|p| p.split_once('=').unwrap_or((p, "")));
        (path, pairs.map(|(k, v)| (decode(k), decode(v))).collect())
    }

    #[test]
    fn every_request_the_apps_make_routes() {
        let listed = std::fs::read_to_string(format!("{}/../contract/urls.json", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let listed: Value = serde_json::from_str(&listed).unwrap();
        let now = 1_800_007_740_000;
        let mut seen = 0;
        for app in ["android", "web"] {
            for url in listed[app].as_array().unwrap() {
                let (path, query) = split(url.as_str().unwrap());
                let routed = route("GET", path, &query, now);
                assert!(routed.is_ok(), "{app} asks for {url}: {routed:?}");
                seen += 1;
            }
        }
        assert_eq!(seen, 36);
        // The decoded query is what the route holds.
        let (path, query) = split("/v1/search?q=fr+922&limit=8");
        let expected = Route::Search { query: Query::parse("fr 922").unwrap(), limit: 8, vehicles: false };
        assert_eq!(route("GET", path, &query, now), Ok(expected));
    }
}

/// The archive routes, on the two days of one aircraft in `tests/fixtures/archive`.
#[cfg(test)]
mod archived {
    use super::contract::fixture;
    use super::*;
    use crate::archive::tests::{CROSSING_MS, DAY_26, two_days};
    use crate::archive::{Leg, encode, to_hex};

    const VJT: Icao = Icao(0x4d20f6);
    const NOW: i64 = DAY_26 + 3 * DAY_MS;

    /// The aircraft's two legs as the archive tables hand them back: newest first.
    fn stored() -> (Vec<FlightRow>, Leg) {
        let (first, second) = two_days();
        (vec![second[0].row.clone(), first[0].row.clone()], second[0].clone())
    }

    /// A leg this backend heard itself, from `from_ms` for an hour.
    fn heard(icao: Icao, from_ms: i64) -> FlightRow {
        let (crossing, _) = stored();
        FlightRow {
            icao: i64::from(icao.0),
            started_ms: from_ms,
            takeoff_ms: None,
            landed_ms: None,
            last_ms: from_ms + 3_600_000,
            ..crossing[0].clone()
        }
    }

    /// The list of an aircraft as the shell makes it: a page cut from both tables, and the
    /// legs heard as those that may be the same flights.
    fn of_aircraft(t: &Tracker, heard: Vec<FlightRow>, archive: Vec<FlightRow>, limit: usize) -> Value {
        aircraft_flights_with_archive(t, VJT, Page::cut(heard.clone(), archive, limit), heard, NOW)
    }

    fn of_callsign(t: &Tracker, heard: Vec<FlightRow>, archive: Vec<FlightRow>, limit: usize) -> Value {
        let tried = ["VJT861".to_string()];
        callsign_flights_with_archive(t, &tried, Page::cut(heard.clone(), archive, limit), heard, NOW)
    }

    fn ids(body: &Value) -> Vec<(&str, Option<&str>)> {
        let legs = body["flights"].as_array().unwrap();
        legs.iter().map(|l| (l["id"].as_str().unwrap(), l["source"].as_str())).collect()
    }

    #[test]
    fn the_routes_take_the_archive_flag() {
        let query =
            |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>();
        let get = |path: &str, pairs: &[(&str, &str)]| route("GET", path, &query(pairs), NOW);
        assert_eq!(
            get("/v1/aircraft/4d20f6/flights", &[("archive", "1")]),
            Ok(Route::AircraftFlights { icao: VJT, limit: 20, archive: true, before_ms: None })
        );
        assert_eq!(
            get("/v1/aircraft/4d20f6/flights", &[("archive", "0"), ("limit", "3")]),
            Ok(Route::AircraftFlights { icao: VJT, limit: 3, archive: false, before_ms: None })
        );
        assert_eq!(
            get("/v1/callsign/vjt861/flights", &[("archive", "1")]),
            Ok(Route::CallsignFlights { callsigns: vec!["VJT861".into()], limit: 20, archive: true, before_ms: None })
        );
        assert_eq!(get("/v1/archive", &[]), Ok(Route::Archive));
        assert_eq!(get("/v1/playback", &[]), Ok(Route::Playback));
        let step = |boxes: Vec<Bbox>, one_in| Ok(Route::PlaybackStep { from_ms: 1_797_519_600_000, boxes, one_in });
        let at = "/v1/playback/1797519600000";
        assert_eq!(get(at, &[]), step(vec![WORLD], 1));
        assert_eq!(get(at, &[("bbox", "0,45,10,55"), ("one_in", "4")]), step(vec![[0.0, 45.0, 10.0, 55.0]], 4));
        // Nobody's playback moves what the feeds are asked for.
        assert_eq!(get(at, &[]).unwrap().view(), None);
        let message = |path: &str, pairs: &[(&str, &str)]| get(path, pairs).unwrap_err().message;
        assert_eq!(message("/v1/playback/1797519600001", &[]), "a step begins at a multiple of 900000 ms");
        assert_eq!(message("/v1/playback/noon", &[]), "the start of a step must be a unix time in milliseconds");
        for thin in ["0", "3", "32", "all"] {
            assert_eq!(message(at, &[("one_in", thin)]), "one_in must be 1, 2, 4, 8 or 16");
        }
        let refused = get("/v1/aircraft/4d20f6/flights", &[("archive", "yes")]).unwrap_err();
        assert_eq!((refused.status, refused.message.as_str()), (400, "archive must be 0 or 1"));
        // The import is not a route of the API: the shell answers it before this, by its key.
        assert_eq!(route("POST", "/v1/archive", &[], NOW).unwrap_err().status, 405);
    }

    #[test]
    fn archive_legs_are_listed_with_their_source_and_the_notice() {
        let t = Tracker::new();
        let (rows, _) = stored();
        let body = of_aircraft(&t, Vec::new(), rows.clone(), 20);
        assert_eq!(body["next_before_ms"], Value::Null);
        let crossing = format!("4d20f6-{CROSSING_MS}");
        assert_eq!(body["count"], 2);
        assert_eq!(ids(&body)[0], (crossing.as_str(), Some("adsb.lol archive")));
        assert!(ids(&body).iter().all(|(_, source)| *source == Some("adsb.lol archive")));
        let leg = &body["flights"][0];
        assert_eq!(
            (&leg["status"], &leg["origin"]["icao"], &leg["destination"]["iata"]),
            (&json!("landed"), &json!("KVNY"), &json!("APA"))
        );
        assert_eq!(
            (&leg["takeoff_observed"], &leg["landing_observed"], &leg["predicted"]),
            (&json!(true), &json!(true), &Value::Null)
        );
        assert_eq!((&leg["callsign"], &leg["reg"], &leg["type"]), (&json!("VJT861"), &json!("9H-VJN"), &json!("GLEX")));
        let notice = &body["archive"];
        assert_eq!(
            (&notice["count"], &notice["source"], &notice["licence"]),
            (&json!(2), &json!("adsb.lol archive"), &json!("ODbL-1.0"))
        );
        assert_eq!(notice["licence_url"], "https://opendatacommons.org/licenses/odbl/1-0/");
        assert!(notice["notice"].as_str().unwrap().contains("Open Database License"));
        // Without the flag nothing of the archive is in the reply, as before it existed.
        let plain = aircraft_flights(&t, VJT, Vec::new(), NOW);
        assert_eq!((&plain["count"], plain.get("archive")), (&json!(0), None));
        // By flight number, the same legs.
        let by_callsign = of_callsign(&t, Vec::new(), rows, 1);
        assert_eq!(by_callsign["next_before_ms"], json!(CROSSING_MS));
        assert_eq!(
            (ids(&by_callsign), &by_callsign["archive"]["count"]),
            (vec![(crossing.as_str(), Some("adsb.lol archive"))], &json!(1))
        );
    }

    #[test]
    fn a_leg_this_backend_heard_wins_over_the_same_flight_in_the_archive() {
        let t = Tracker::new();
        let (rows, _) = stored();
        // Heard by this backend during the flight across midnight, and a day later.
        let (same, later) = (heard(VJT, CROSSING_MS + 600_000), heard(VJT, CROSSING_MS + DAY_MS));
        let body = of_aircraft(&t, vec![later.clone(), same.clone()], rows.clone(), 20);
        let listed = ids(&body);
        let (later_id, same_id) = (format!("4d20f6-{}", later.started_ms), format!("4d20f6-{}", same.started_ms));
        // Newest first: the two heard, then the archive's leg of the morning before.
        assert_eq!(listed.len(), 3, "{listed:?}");
        assert_eq!((listed[0], listed[1]), ((later_id.as_str(), None), (same_id.as_str(), None)));
        assert_eq!(listed[2].1, Some("adsb.lol archive"));
        assert_eq!(body["archive"]["count"], 1);
        // Another aircraft's leg at the same time hides nothing.
        let other = of_callsign(&t, vec![heard(Icao(0x4ca6fb), CROSSING_MS)], rows.clone(), 20);
        assert_eq!((&other["count"], &other["archive"]["count"]), (&json!(3), &json!(2)));
        // The limit cuts the merged list, and the notice counts what is left in it.
        let cut = of_aircraft(&t, vec![later.clone(), same.clone()], rows.clone(), 2);
        assert_eq!((&cut["count"], &cut["archive"]["count"]), (&json!(2), &json!(0)));
        assert_eq!(cut["next_before_ms"], json!(same.started_ms));
        // The page after it holds no leg this backend heard. The archive's leg across midnight
        // is still the flight heard on the page before, and only the older leg is listed.
        let page = Page::cut(Vec::new(), rows.clone(), 2);
        assert_eq!(page.archive_span(), Some((rows[1].started_ms, rows[0].last_ms)));
        let second = aircraft_flights_with_archive(&t, VJT, page, vec![same], NOW);
        let older = format!("4d20f6-{}", rows[1].started_ms);
        assert_eq!(ids(&second), [(older.as_str(), Some("adsb.lol archive"))]);
        assert_eq!(second["next_before_ms"], Value::Null);
    }

    /// The reviewer's case: an aircraft with more legs heard than a page holds, and older ones
    /// in the archive. Each page begins where the last ended, and the archive's legs come.
    #[test]
    fn pages_go_back_through_the_legs_heard_and_then_the_archive() {
        let t = Tracker::new();
        let (archive, _) = stored();
        // Twelve legs heard, a day apart, all after the archive's two.
        let heard: Vec<FlightRow> = (1..=12).rev().map(|n| heard(VJT, CROSSING_MS + n * DAY_MS)).collect();
        let limit = 8;
        // What the two tables hand back for a page: one more than the limit, before the cursor.
        let read = |rows: &[FlightRow], before: i64| -> Vec<FlightRow> {
            rows.iter().filter(|r| r.started_ms < before).take(limit + 1).cloned().collect()
        };
        let (mut before, mut seen, mut pages) = (i64::MAX, Vec::new(), Vec::new());
        loop {
            let page = Page::cut(read(&heard, before), read(&archive, before), limit);
            let body = aircraft_flights_with_archive(&t, VJT, page, heard.clone(), NOW);
            seen.extend(ids(&body).into_iter().map(|(id, source)| (id.to_string(), source.is_some())));
            pages.push((body["count"].as_u64().unwrap(), body["archive"]["count"].as_u64().unwrap()));
            match body["next_before_ms"].as_i64() {
                Some(next) => before = next,
                None => break,
            }
        }
        assert_eq!(pages, [(8, 0), (6, 2)]);
        let mut expected: Vec<(String, bool)> =
            heard.iter().map(|r| (format!("4d20f6-{}", r.started_ms), false)).collect();
        expected.extend(archive.iter().map(|r| (format!("4d20f6-{}", r.started_ms), true)));
        assert_eq!(seen, expected, "every leg once, newest first");
        // A list that ends exactly at the limit has no next page.
        let exact = Page::cut(read(&heard, i64::MAX)[..8].to_vec(), Vec::new(), 8);
        assert_eq!((exact.heard.len(), exact.next_before_ms), (8, None));
        // Two legs that began in the same millisecond are never split by a page.
        let twin = FlightRow { icao: 0x4ca6fb, ..heard[1].clone() };
        let tied = Page::cut(vec![heard[0].clone(), heard[1].clone(), twin, heard[2].clone()], Vec::new(), 2);
        assert_eq!((tied.heard.len(), tied.next_before_ms), (3, Some(heard[1].started_ms)));
        // Without the archive the cursor is the same.
        let plain = with_next(aircraft_flights(&t, VJT, Vec::new(), NOW), Some(5));
        assert_eq!((&plain["next_before_ms"], plain.get("archive")), (&json!(5), None));
    }

    #[test]
    fn before_ms_is_a_time_or_refused() {
        let get = |path: &str, q: &[(&str, &str)]| {
            let query: Vec<(String, String)> = q.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            route("GET", path, &query, NOW)
        };
        assert_eq!(
            get("/v1/aircraft/4d20f6/flights", &[("archive", "1"), ("before_ms", "1798242037000")]),
            Ok(Route::AircraftFlights { icao: VJT, limit: 20, archive: true, before_ms: Some(CROSSING_MS) })
        );
        assert_eq!(
            get("/v1/callsign/vjt861/flights", &[("before_ms", "7")]),
            Ok(Route::CallsignFlights {
                callsigns: vec!["VJT861".into()],
                limit: 20,
                archive: false,
                before_ms: Some(7)
            })
        );
        let refused = get("/v1/aircraft/4d20f6/flights", &[("before_ms", "yesterday")]).unwrap_err();
        assert_eq!((refused.status, refused.message.as_str()), (400, "before_ms must be a unix time in milliseconds"));
    }

    #[test]
    fn an_archive_leg_is_served_with_its_track_through_midnight() {
        let (rows, leg) = stored();
        let track = to_hex(&encode(&leg.points));
        let body = archive_flight(rows[0].clone(), Some(&track), NOW).unwrap();
        assert_eq!(
            (&body["flight"]["id"], &body["flight"]["source"]),
            (&json!(format!("4d20f6-{CROSSING_MS}")), &json!("adsb.lol archive"))
        );
        let points = body["points"].as_array().unwrap();
        assert_eq!(points.len(), leg.points.len());
        assert_eq!(points[0], json!([CROSSING_MS, 34.21451, -118.49085, 0, 99.0, 174.4]));
        let times: Vec<i64> = points.iter().map(|p| p[0].as_i64().unwrap()).collect();
        assert!(times.windows(2).all(|w| w[0] < w[1] && w[1] - w[0] <= flight::GAP_MS));
        assert!(times[0] < DAY_26 && *times.last().unwrap() > DAY_26);
        assert_eq!((&body["bridged"], &body["archive"]["licence"]), (&json!([]), &json!("ODbL-1.0")));
        assert_eq!(body["archive"].get("count"), None);
        // A leg whose track was not stored, or does not unpack, is still a leg.
        for track in [None, Some("zz"), Some("09")] {
            assert_eq!(archive_flight(rows[0].clone(), track, NOW).unwrap()["points"], json!([]));
        }
        // The importer hands on no leg in the air, and none is served as one.
        assert_eq!(archive_flight(FlightRow { status: 0, ..rows[0].clone() }, Some(&track), NOW), None);
    }

    #[test]
    fn the_days_imported_are_listed_with_the_notice() {
        let day = |day: i64, flights: i64| ArchiveDayRow {
            day,
            release: format!("v{}-planes-readsb-prod-0", archive::day_name(day).replace('-', ".")),
            aircraft: 49_877,
            flights,
            points: 5_943_552,
            track_bytes: 65_912_021,
            imported_ms: NOW - 60_000,
        };
        let body = archive_days(&[day(20_812, 98_000), day(20_813, 142_080)], NOW);
        assert_eq!(
            (&body["from"], &body["to"], &body["count"], &body["flights"]),
            (&json!("2026-12-25"), &json!("2026-12-26"), &json!(2), &json!(240_080))
        );
        assert_eq!(body["days"][1]["release"], "v2026.12.26-planes-readsb-prod-0");
        assert_eq!(body["archive"]["source"], "adsb.lol archive");
        let none = archive_days(&[], NOW);
        assert_eq!(
            (&none["from"], &none["to"], &none["count"], &none["days"]),
            (&Value::Null, &Value::Null, &json!(0), &json!([]))
        );
        assert!(none["archive"]["notice"].is_string());
    }

    #[test]
    fn archive_replies_are_the_stored_contract_fixtures() {
        let t = Tracker::new();
        let (rows, leg) = stored();
        fixture("v1_flights_archive", &of_aircraft(&t, Vec::new(), rows.clone(), 20));
        // A first page with another after it: the older leg comes with before_ms.
        fixture("v1_flights_archive_page", &of_aircraft(&t, Vec::new(), rows.clone(), 1));
        let tried = ["VJT861".to_string()];
        fixture(
            "v1_callsign_flights_archive",
            &callsign_flights_with_archive(&t, &tried, Page::cut(Vec::new(), rows.clone(), 20), Vec::new(), NOW),
        );
        let track = to_hex(&encode(&leg.points));
        fixture("v1_flight_archive", &archive_flight(rows[0].clone(), Some(&track), NOW).unwrap());
        let day = ArchiveDayRow {
            day: 20_813,
            release: "v2026.12.26-planes-readsb-prod-0".into(),
            aircraft: 1,
            flights: 1,
            points: leg.points.len() as i64,
            track_bytes: encode(&leg.points).len() as i64,
            imported_ms: NOW - 60_000,
        };
        fixture("v1_archive", &archive_days(&[day], NOW));
    }

    /// The same leg played back beside one this backend heard.
    #[test]
    fn playback_replies_are_the_stored_contract_fixtures() {
        let (period, step) = crate::playback::tests::beside_the_archive();
        fixture("v1_playback", &period);
        fixture("v1_playback_step", &step);
    }
}
