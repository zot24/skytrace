//! Flight legs. A pure reducer over served fixes and silence, like `motion`, that says
//! which `flights` rows to write.
//!
//! A leg opens when an aircraft leaves the ground or is first heard in the air, and closes
//! when it is heard on the ground again or goes silent. The rules are those the Android
//! app used on the phone (`FlightTrace.kt`): a fix on the ground ends a flight, and so does
//! a silence that the aircraft could not have spent flying.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::airports::{self, AirportId};
use crate::habits::Watch;
use crate::model::{
    EARTH_RADIUS_M, Fix, Icao, MPS_PER_KT, SourceId, Text, along_great_circle, bearing_deg, distance_m, great_circle_m,
};
use crate::places::{self, Lands, PlaceId, Reach, Stop};
use crate::routes::{Callsign, Observation, Routes, Undone};
use crate::score::{self, Landing, Marks, Scores, Snap};
use crate::standing;
use crate::tracker::Write;

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 24 * HOUR_MS;
/// A take-off or landing was observed when the fixes either side of it are at most this far
/// apart. The app draws a longer silence dashed (`TRACE_GAP_MS`).
pub const GAP_MS: i64 = 10 * 60_000;
/// Over a silence longer than `GAP_MS`, an aircraft that kept flying covers about its own
/// speed. Below this share of it, it stopped somewhere unheard, so the leg ends and the next
/// begins (`STOP_SPEED_SHARE` in the app).
const STOP_SPEED_SHARE: f64 = 0.5;
/// An airborne leg with no fix for this long is closed: the same 30 minutes after which the
/// tracker drops an aircraft.
pub const LOST_MS: i64 = 30 * 60_000;
/// Back in the air this soon after touching down is a touch-and-go, and the leg goes on.
/// The quickest airline turnaround takes ten times as long.
pub const TOUCH_AND_GO_MS: i64 = 2 * 60_000;
/// A fix on the ground sooner than this after an observed take-off is ignored. Feeds
/// disagree about the air/ground bit for some seconds around a take-off.
const MIN_AIR_MS: i64 = 60_000;
/// A fix marked on the ground but faster than any landing roll is a bad air/ground bit.
pub const GROUND_MAX_KT: f32 = 200.0;
/// A leg opens only at flying speed. Some aircraft without a weight-on-wheels switch report
/// themselves airborne while they taxi.
const OPEN_MIN_KT: f32 = 30.0;
/// An airport is where a fix on the ground was when its reference point is this near. The
/// far runway ends of the largest airports lie 6 km from it.
pub const GROUND_AIRPORT_KM: f64 = 7.0;
/// Where a fix on the ground is: the airport, or for an aircraft that can land at one the
/// small airfield or the heliport, that is nearest and this near. A heliport is a pad, and
/// a small airfield's strip ends within 2 km of its reference point. On 28 December 2026,
/// of 2,050 legs of 72 helicopters that ended on the ground, in this backend's own legs and
/// 30 days of adsb.lol's archive, 621 ended within 3 km of an airport of the table, 976
/// within 500 m of a heliport, 208 within 2 km of a small airfield and 205 nowhere near any.
pub const GROUND_REACH: Reach = Reach { airport_km: GROUND_AIRPORT_KM, airfield_km: 2.0, heliport_km: 0.5 };
/// When the take-off or landing was not heard, the first or last fix in the air names the
/// airport if it is this near and at or below `LOW_FT`, and the aircraft was climbing (for
/// an origin) or descending (for a destination) by at least `LEVEL_FPM`. An aircraft that
/// passes an airport low and level is going somewhere else.
const LOW_AIRPORT_KM: f64 = 15.0;
/// Barometric feet. The table has no airport elevations, so an airport above about
/// 4,000 ft is not matched this way.
const LOW_FT: i32 = 5_000;
const LEVEL_FPM: i32 = 300;
/// A leg last heard on an approach is closed as landed once it has been silent this long and
/// the feed that heard it has looked there since and not returned it. Without such a call it
/// waits `LOST_MS`. On 26 December 2026, in adsb.lol's archive of the whole world, an aircraft
/// last heard as `Flight::approach` asks and then silent for 4 to 10 minutes was next heard
/// flying nearby 482 times of 880: circuits, touch-and-goes and go-arounds. Silent for 10
/// minutes or more it was on the ground there, or left from there later, 18,532 times of
/// 18,622, and most of the other 90 had landed and were next heard at cruise hours later.
pub const APPROACH_SILENT_MS: i64 = GAP_MS;
/// The call that missed the aircraft must have held the airport this far inside its circle.
const APPROACH_MARGIN_M: f64 = 20_000.0;
/// No approach is flown faster than this over the ground.
const APPROACH_MAX_KT: f32 = 250.0;
/// Farther than this from the airport, an aircraft on an approach does not point away from
/// it. Nearer, a circuit or a turn onto the runway can point anywhere.
const ALIGNED_BEYOND_KM: f64 = 5.0;
/// A helicopter's approach: this near the airport, at most this fast, and descending by at
/// least this. They fly lower and slower, and land at places that are not in the table, so
/// the airport must be closer. The same day: 532 of 532 right, where the thresholds of an
/// aeroplane gave 664 of 671.
const ROTOR_AIRPORT_KM: f64 = 5.0;
const ROTOR_MAX_KT: f32 = 110.0;
const ROTOR_FPM: i32 = 100;
/// How near a heliport or a small airfield is to the last fix of an approach to it, or to
/// the first fix of a climb away from it. On the archive day above, of the helicopters
/// last heard so by a heliport and next heard at all, 997 of 1,045 were next heard there,
/// and by a small airfield 250 of 266. Of the light aircraft last heard so by a small
/// airfield, 1,229 of 1,325. Most of the others had landed and were next heard elsewhere
/// hours later.
const AIR_HELIPORT_KM: f64 = 1.0;
const ROTOR_AIRFIELD_KM: f64 = 3.0;
const LIGHT_AIRFIELD_KM: f64 = 2.0;
/// A leg silent for `LOST_MS` that was descending at or below this, at most `DESCENT_KM` from
/// the airport it was predicted to, counts as landed there. Tenerife South hears nobody below
/// about 5,000 ft: of 36 legs towards it on 27 December 2026 the last fix was at 4,600 to
/// 25,100 ft and 20 to 106 km out. On the archive day, 1,073 such legs were next heard at the
/// airport their published route named and 43 at another, half of those the other airport of
/// the same city.
const DESCENT_MAX_FT: i32 = 25_000;
const DESCENT_KM: f64 = 150.0;
/// A leg that ended with no destination, last heard descending or at or below this within
/// `DESCENT_KM` of the airport its aircraft next leaves, landed there.
const DEPARTED_MAX_FT: i32 = 10_000;
/// A place the aircraft was last known on the ground counts as where it took off from when
/// the first fix in the air is this near, however long ago it was heard there.
const NEAR_GROUND_KM: f64 = 50.0;
/// Closed legs stay in memory this long, for the airport boards and so that a leg lost
/// over an ocean is taken up again when the aircraft is heard on the other side.
pub const RECENT_MS: i64 = 12 * HOUR_MS;
/// A leg writes a change of callsign at most this often after its first. Two feeds that
/// name one aircraft differently would otherwise rename it at every poll.
pub const RENAME_EVERY_MS: i64 = 10 * 60_000;
/// Distance is summed in steps of at least this, so position noise does not add up.
const STEP_M: f64 = 500.0;
/// A step faster than this, about Mach 3, is a bad position and adds no distance.
const MAX_STEP_M_PER_S: f64 = 1_000.0;
/// Altitudes above this are bad data and do not count as the highest.
const MAX_ALT_FT: i32 = 65_000;
/// A predicted destination is dropped once the aircraft is this much farther from it than
/// it has been. A departure the other way, a hold and a long downwind all stay within it:
/// the widest of them, a downwind at a busy airport, takes an aircraft some 60 km back out.
pub const RECEDE_M: f64 = 80_000.0;
/// No arrival time is worked out below this ground speed: the aircraft is not on its way.
const ETA_MIN_KT: f32 = 80.0;
/// Below this altitude an aircraft that climbs is still gathering speed, and the time its
/// present ground speed gives is far too long: 220 kt at 5,000 ft is half the cruise. It was
/// 18,000 ft until 27 December 2026: see `ETA_APPROACH_S`. Above it a climb is a step
/// between cruise levels, and the arrival time stays.
const ETA_CLIMB_FT: i32 = 30_000;
/// A leg first heard in the air this far from a published destination, or nearer and
/// climbing, is not on its way there when it points away from it. Nearer and not climbing
/// it may be on a downwind or in a hold.
const LEAVING_M: f64 = 100_000.0;
/// What an arrival takes beyond the remaining distance at the present ground speed: the
/// approach, and a minute for each `ETA_FT_PER_MIN` of altitude, since the descent is flown
/// slower than the cruise. From 36,000 ft that is 12.5 minutes.
///
/// Fitted to 150 legs heard to land on the deployed backend on 27 December 2026, by their
/// stored tracks. They were 2 minutes and 5,000 ft before, and the arrival times were 5
/// minutes early at the median, 30 to 60 minutes before the landing. These were fitted on
/// half of the legs and checked on the other 74: within 10 minutes of the landing for 93%
/// where it had been 78%, and over all 144 with a fix in that half hour for 89% where it
/// had been 75%, within 5 minutes for 69% where it had been 49%. With `ETA_CLIMB_FT` at
/// 30,000 ft the first arrival time a leg is given was within 10 minutes for 59% of 147
/// where it had been 49%. One evening's flights, so `score` goes on measuring.
const ETA_APPROACH_S: f64 = 480.0;
const ETA_FT_PER_MIN: f64 = 8_000.0;

/// An estimate begins once a leg at cruise has been silent this long. Fixes of one aircraft
/// came 3 to 5 minutes apart inside coverage on 26 December 2026, and up to 13, so a shorter
/// silence is the polling and not the edge of coverage. It is the silence the apps draw as a
/// gap in a track.
pub const COAST_AFTER_MS: i64 = GAP_MS;
/// No estimate is older than this. The North Atlantic is 3 to 4 hours without a receiver,
/// the way to Hawaii 4 to 5.
pub const COAST_MAX_MS: i64 = 8 * HOUR_MS;
/// Cruise: at or above this, at this speed or more, and not descending by `LEVEL_FPM`.
pub const COAST_MIN_ALT_FT: i32 = 25_000;
pub const COAST_MIN_KT: f32 = 300.0;
/// The last track may differ this much from the bearing to the destination. Of 7 flights
/// with a destination that went silent at cruise on 26 December 2026, five were 2° to 20°
/// off, one 28°, and one 94°: a flight from Tokyo to London that left eastwards.
pub const COAST_MAX_OFF_DEG: f64 = 20.0;
/// The destination must be at least this far from the last fix.
pub const COAST_MIN_M: f64 = 800_000.0;
/// The estimate ends this far before the destination: receivers near an airport hear an
/// aircraft from farther out than this, so one still silent here is not where it is estimated.
pub const COAST_HANDOVER_M: f64 = 400_000.0;
/// The error radius grows by this share of the way estimated, for a ground speed that does
/// not hold, on top of the share its track was off the great circle by.
pub const COAST_SPEED_SHARE: f64 = 0.1;
/// A feed that hears an aircraft returns a position at most 60 s old, so a reply that covers
/// where an aircraft would be and holds no fix of it newer than this has missed it. The
/// other 10 s cover clock skew. It is the time `aim` takes a feed to have missed one after.
pub const COAST_MISSED_MS: i64 = 70_000;
/// No feed hears an aircraft this far from every airport of the table. Of 2,730 aircraft
/// heard at cruise on 26 December 2026 the farthest from one was 413 km out, over the Coral
/// Sea, and receivers in Ireland heard the flights of `ocean-adsblol.json` up to 470 km out.
pub const COAST_UNHEARD_M: f64 = 500_000.0;

/// Where a predicted destination comes from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Basis {
    /// The legs this backend saw the callsign fly from the same airport. See `routes`.
    Learned,
    /// The published route of the callsign. See `standing`.
    Standing,
}

impl Basis {
    pub const ALL: [Basis; 2] = [Basis::Learned, Basis::Standing];

    pub fn name(self) -> &'static str {
        match self {
            Basis::Learned => "learned",
            Basis::Standing => "standing",
        }
    }
}

/// Where a leg in the air is expected to land, as held with the leg.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Predicted {
    dest: AirportId,
    basis: Basis,
    /// `routes::confidence` of the route. `None` for a published route: nothing here says
    /// how often those are right.
    confidence: Option<f32>,
    /// How many legs this backend saw fly the route.
    observations: u16,
    /// The nearest the leg has been to `dest`.
    closest_m: f32,
    /// The route's length over its typical time from take-off to landing, in metres a
    /// second, when this backend saw both: the speed the whole flight averages.
    usual_mps: Option<f32>,
}

/// The airport a leg was last predicted to, kept when the prediction goes.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Past {
    dest: AirportId,
    /// The nearest the leg had been to it.
    closest_m: f32,
    /// The leg flew away from it. It is not predicted there again.
    dropped: bool,
}

/// A leg's predicted destination as it stands now. Never an observation: the leg's own
/// `dest` is set only once it has landed.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Prediction {
    pub dest: AirportId,
    pub basis: Basis,
    pub confidence: Option<f32>,
    pub observations: u16,
    /// The great-circle distance from the last fix to `dest`.
    pub remaining_km: f64,
    /// When it would land, to the minute: the remaining distance at the last ground speed, or
    /// at the speed the route usually averages when that is faster, and an allowance for the
    /// descent and the approach. While it climbs low, the remaining distance at the route's
    /// usual speed alone. `None` when the aircraft is slow or has no speed, when it is still
    /// climbing low on a route with no usual time, or when that time has passed.
    pub eta_ms: Option<i64>,
}

/// How the predictions of the legs that landed since the start turned out, for one basis.
/// Where a leg that went silent at cruise is estimated to be. It is never a measurement:
/// nothing heard the aircraft there. See `Flight::coast`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Coast {
    /// On the great circle from the last fix to `dest`, as far along as the last ground
    /// speed carries in the silence.
    pub lat: f64,
    pub lon: f64,
    /// The bearing of that great circle at the estimate.
    pub track_deg: f64,
    /// The ground speed of the last fix.
    pub gs_kt: f32,
    /// The altitude of the last fix.
    pub alt_ft: i32,
    /// How far the aircraft may be from the estimate, in metres. It grows with the silence.
    pub err_m: f64,
    /// The last fix: when and where the aircraft was last heard.
    pub last_ms: i64,
    pub last_lat: f64,
    pub last_lon: f64,
    pub dest: AirportId,
    /// From the estimate to `dest`.
    pub remaining_km: f64,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, Serialize)]
pub struct Score {
    /// Landed at the predicted airport.
    pub right: u32,
    /// Landed at another airport of the table.
    pub wrong: u32,
    /// Dropped in flight, because the aircraft flew away from the predicted airport.
    pub dropped: u32,
}

/// How a landing that nobody heard was worked out. The leg is `landed` with a destination,
/// and no fix on the ground stands behind either.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Inferred {
    /// Last heard on an approach to the airport, then not heard. See `Flight::approach`.
    Approach,
    /// Last heard descending towards the airport it was predicted to, too far out or too
    /// high for an approach, then not heard for `LOST_MS`.
    Descent,
    /// Its aircraft was next heard leaving the airport.
    Departure,
}

impl Inferred {
    pub fn name(self) -> &'static str {
        match self {
            Inferred::Approach => "approach",
            Inferred::Descent => "descent",
            Inferred::Departure => "departure",
        }
    }

    /// The `status` of a stored row. A build from before these codes reads such a row as
    /// one it does not know and leaves it out, so a rollback serves no inferred landing.
    fn code(self) -> i64 {
        match self {
            Inferred::Approach => 3,
            Inferred::Descent => 4,
            Inferred::Departure => 5,
        }
    }

    pub fn from_code(code: i64) -> Option<Inferred> {
        [Inferred::Approach, Inferred::Descent, Inferred::Departure].into_iter().find(|i| i.code() == code)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Airborne,
    /// On the ground again: heard there, or last heard low by an airport, or it stopped
    /// during a silence.
    Landed,
    /// Not heard for `LOST_MS` and not near an airport, such as over an ocean.
    Lost,
}

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Status::Airborne => "airborne",
            Status::Landed => "landed",
            Status::Lost => "lost",
        }
    }

    fn code(self) -> i64 {
        match self {
            Status::Airborne => 0,
            Status::Landed => 1,
            Status::Lost => 2,
        }
    }

    /// The status and how the landing was inferred, of a stored row's `status`.
    pub fn from_code(code: i64) -> Option<(Status, Option<Inferred>)> {
        if let Some(how) = Inferred::from_code(code) {
            return Some((Status::Landed, Some(how)));
        }
        [Status::Airborne, Status::Landed, Status::Lost].into_iter().find(|s| s.code() == code).map(|s| (s, None))
    }
}

/// A `flights` row, as written and as read back from storage.
#[derive(Clone, PartialEq, Debug, Deserialize, Serialize)]
pub struct FlightRow {
    pub icao: i64,
    pub started_ms: i64,
    pub callsign: Option<String>,
    pub reg: Option<String>,
    pub type_code: Option<String>,
    pub takeoff_ms: Option<i64>,
    pub landed_ms: Option<i64>,
    /// 0 airborne, 1 landed, 2 lost. Then landed with the landing inferred: 3 from an
    /// approach, 4 from a descent towards the predicted airport, 5 from where the aircraft
    /// next left. See `Inferred`.
    pub status: i64,
    /// Airport idents, as in `airports`.
    pub origin: Option<String>,
    pub dest: Option<String>,
    pub max_alt_ft: Option<i64>,
    pub dist_km: f64,
    pub last_ms: i64,
    pub last_lat: f64,
    pub last_lon: f64,
    pub last_alt_ft: Option<i64>,
    pub touch_and_goes: i64,
}

/// A row of `store::LAST_HEARD`: the last stored point of the track of a leg whose row
/// says it is in the air, when that point is newer than the row.
#[derive(Clone, PartialEq, Debug, Deserialize, Serialize)]
pub struct LastHeardRow {
    pub icao: i64,
    pub at_ms: i64,
    pub lat: f64,
    pub lon: f64,
    /// Feet, 0 for a point on the ground. A number as SQLite reads it out of the JSON.
    pub alt_ft: Option<f64>,
}

/// A row of `store::LOST_THEN_LEFT`: a leg that ended `lost`, low, with no destination, and
/// the airport its aircraft's next leg left from.
#[derive(Clone, PartialEq, Debug, Deserialize, Serialize)]
pub struct LostRow {
    pub icao: i64,
    pub started_ms: i64,
    pub last_lat: f64,
    pub last_lon: f64,
    pub left_from: String,
}

/// The legs of `rows` that landed where their aircraft next left: the airport is at most
/// `DESCENT_KM` from the leg's last fix. A start runs this over the legs stored as `lost`,
/// which the rule in `Flights::on_air_fix` reaches only while the leg is the aircraft's
/// latest in memory: a leg lost under a build from before that rule, or dropped from memory
/// at a restart, stayed `lost` for good. A stored leg has no vertical rate, so only one last
/// heard at or below `DEPARTED_MAX_FT` is asked for. Each is `(icao, started_ms, airport)`
/// for `store::LAND_WHERE_LEFT`.
pub fn landed_where_left(rows: &[LostRow]) -> Vec<(i64, i64, &'static str)> {
    let near = |r: &LostRow| {
        let to = airports::find(&r.left_from)?.get();
        (great_circle_m(r.last_lat, r.last_lon, to.lat, to.lon) <= DESCENT_KM * 1000.0).then_some(to.ident)
    };
    rows.iter().filter_map(|r| Some((r.icao, r.started_ms, near(r)?))).collect()
}

/// The altitude bound of `store::LOST_THEN_LEFT`.
pub const LOST_THEN_LEFT_MAX_FT: i64 = DEPARTED_MAX_FT as i64;

/// What names an aircraft now.
#[derive(Clone, Copy, Default, Debug)]
pub struct Who<'a> {
    pub callsign: Option<&'a str>,
    pub reg: Option<&'a str>,
    pub type_code: Option<&'a str>,
    /// The ADS-B emitter category, which tells a helicopter whose type is not known.
    pub category: Option<&'a str>,
}

/// Where and when an aircraft was last known on the ground: its last fix there, or where
/// it stands parked.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct GroundRef {
    pub at_ms: i64,
    pub lat: f64,
    pub lon: f64,
    /// A feed heard it there. False for the airport of a landing that was inferred: it
    /// names an origin and never dates a take-off.
    pub heard: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Flight {
    pub icao: Icao,
    /// The first fix of the leg: the last one on the ground when the take-off was
    /// observed, or else the first one in the air.
    pub started_ms: i64,
    pub callsign: Option<Text>,
    pub reg: Option<Text>,
    pub type_code: Option<Text>,
    /// The first fix in the air, set only when the take-off was observed: the aircraft was
    /// heard on the ground at most `GAP_MS` before.
    pub takeoff_ms: Option<i64>,
    /// The first fix on the ground, set only when the landing was observed: the aircraft
    /// was heard in the air at most `GAP_MS` before.
    pub landed_ms: Option<i64>,
    pub status: Status,
    pub origin: Option<AirportId>,
    pub dest: Option<AirportId>,
    /// The heliport or small airfield the leg began or ended at, when it was nearer than
    /// any airport. Never set together with `origin` or `dest`: everything that works on
    /// airports, the boards, the routes and the predictions, sees such a leg as one with no
    /// airport. See `places`.
    pub origin_place: Option<PlaceId>,
    pub dest_place: Option<PlaceId>,
    /// How `dest` was worked out when nobody heard the aircraft on the ground there. `None`
    /// for a landing that was heard, and for a leg found on the ground later.
    pub inferred: Option<Inferred>,
    pub max_alt_ft: Option<i32>,
    /// The last fix of the leg: the landing when it was observed, or else the last fix in
    /// the air.
    pub last_ms: i64,
    pub last_lat: f64,
    pub last_lon: f64,
    /// 0 on the ground.
    pub last_alt_ft: Option<i32>,
    pub touch_and_goes: u16,
    /// Metres flown up to `mark`.
    dist_m: f64,
    /// Where distance was last summed.
    mark: (f64, f64),
    last_gs_kt: Option<f32>,
    /// Feet per minute at the last fix: the reported rate, or else the change since the fix
    /// before.
    vert_fpm: Option<i32>,
    /// When the leg was last heard, or put back after a restart. Silence counts from here.
    heard_ms: i64,
    /// The leg was closed for silence, so it goes on if the aircraft is heard flying again
    /// and could have flown the silence.
    resumable: bool,
    /// The callsign changed since the row was written.
    renamed: bool,
    /// When a change of callsign was last written.
    renamed_ms: Option<i64>,
    /// Put back after a restart and not heard since. Its last fix is the one of its row,
    /// from when the leg was last written, which is usually the take-off.
    unheard: bool,
    /// Where it is expected to land, while it is in the air.
    predicted: Option<Predicted>,
    /// Where it was last expected to land, when that is over or was taken away.
    past: Option<Past>,
    /// The ground speed in knots and the track in degrees of the last fix that had both, when
    /// that fix is the last one or at most `GAP_MS` before it.
    course: Option<(f32, f32)>,
    /// Where the leg was expected to land when it was closed as `lost`. Only an estimate of
    /// where it is now reads this: a lost leg has no prediction.
    lost_to: Option<AirportId>,
    /// The feed of the last fix. `None` for a leg put back after a restart.
    last_source: Option<SourceId>,
    /// Since its last fix the leg left what the feeds hear: the feed of that fix looked
    /// where it would be and did not return it, or it was estimated where no feed hears.
    /// See `Flight::coast`.
    left: bool,
    /// What it predicted at the moments its landing is scored at, once it predicted
    /// anything. See `score`.
    marks: Option<Box<Marks>>,
    /// Put back after a restart: what it predicted before is not known.
    late: bool,
    /// Its landing was heard and is not scored yet: it may still be a touch-and-go.
    pending: bool,
    /// What it can land at: a helicopter anywhere, a light aircraft at small airfields too.
    lands: Lands,
}

impl Flight {
    /// `{icao}-{started_ms}`, the key of the row.
    pub fn id(&self) -> String {
        format!("{}-{}", self.icao, self.started_ms)
    }

    pub fn distance_km(&self) -> f64 {
        let tail = distance_m(self.mark.0, self.mark.1, self.last_lat, self.last_lon);
        ((self.dist_m + tail) / 100.0).round() / 10.0
    }

    /// Where the leg began: its airport, or else its heliport or small airfield.
    pub fn origin_stop(&self) -> Option<Stop> {
        Stop::of(self.origin, self.origin_place)
    }

    /// Where the leg ended, as `origin_stop`.
    pub fn dest_stop(&self) -> Option<Stop> {
        Stop::of(self.dest, self.dest_place)
    }

    fn set_dest(&mut self, stop: Option<Stop>) {
        (self.dest, self.dest_place) = (stop.and_then(Stop::airport), stop.and_then(Stop::place));
    }

    /// What the leg's aircraft can land at.
    pub fn lands(&self) -> Lands {
        self.lands
    }

    pub fn row(&self) -> FlightRow {
        let ident = |stop: Option<Stop>| stop.map(|s| s.ident().to_string());
        FlightRow {
            icao: i64::from(self.icao.0),
            started_ms: self.started_ms,
            callsign: self.callsign.as_deref().map(str::to_string),
            reg: self.reg.as_deref().map(str::to_string),
            type_code: self.type_code.as_deref().map(str::to_string),
            takeoff_ms: self.takeoff_ms,
            landed_ms: self.landed_ms,
            status: self.inferred.filter(|_| self.status == Status::Landed).map_or(self.status.code(), Inferred::code),
            origin: ident(self.origin_stop()),
            dest: ident(self.dest_stop()),
            max_alt_ft: self.max_alt_ft.map(i64::from),
            dist_km: self.distance_km(),
            last_ms: self.last_ms,
            last_lat: self.last_lat,
            last_lon: self.last_lon,
            last_alt_ft: self.last_alt_ft.map(i64::from),
            touch_and_goes: i64::from(self.touch_and_goes),
        }
    }

    /// `None` for a row with an address or status this code does not know. An airport or
    /// place that is no longer in its table reads as unknown. A row has no emitter
    /// category, so only the type says what the aircraft can land at.
    pub fn from_row(r: FlightRow, now_ms: i64) -> Option<Flight> {
        let (status, inferred) = Status::from_code(r.status)?;
        let alt = |v: Option<i64>| v.and_then(|v| i32::try_from(v).ok());
        let lands = Lands::of(r.type_code.as_deref(), None);
        let stop = |ident: &str| {
            airports::find(ident).map(Stop::Airport).or_else(|| places::find_ident(ident).map(Stop::Place))
        };
        let (origin, dest) = (r.origin.as_deref().and_then(stop), r.dest.as_deref().and_then(stop));
        Some(Flight {
            icao: Icao(u32::try_from(r.icao).ok()?),
            started_ms: r.started_ms,
            callsign: r.callsign.map(Text::from),
            reg: r.reg.map(Text::from),
            type_code: r.type_code.map(Text::from),
            takeoff_ms: r.takeoff_ms,
            landed_ms: r.landed_ms,
            status,
            origin: origin.and_then(Stop::airport),
            dest: dest.and_then(Stop::airport),
            origin_place: origin.and_then(Stop::place),
            dest_place: dest.and_then(Stop::place),
            inferred,
            max_alt_ft: alt(r.max_alt_ft),
            last_ms: r.last_ms,
            last_lat: r.last_lat,
            last_lon: r.last_lon,
            last_alt_ft: alt(r.last_alt_ft),
            touch_and_goes: u16::try_from(r.touch_and_goes).unwrap_or(0),
            dist_m: r.dist_km * 1000.0,
            mark: (r.last_lat, r.last_lon),
            last_gs_kt: None,
            vert_fpm: None,
            heard_ms: now_ms.max(r.last_ms),
            resumable: status == Status::Lost,
            renamed: false,
            renamed_ms: None,
            unheard: true,
            last_source: None,
            left: false,
            predicted: None,
            past: None,
            course: None,
            lost_to: None,
            marks: None,
            late: true,
            pending: false,
            lands,
        })
    }

    /// Where the leg is expected to land. `None` once it has ended, when nothing predicts
    /// it, and for a leg put back after a restart until it is heard again: its last fix is
    /// then as old as its row.
    pub fn prediction(&self, now_ms: i64) -> Option<Prediction> {
        let p = self.predicted.filter(|_| self.status == Status::Airborne && !self.unheard)?;
        let to = p.dest.get();
        let remaining_m = great_circle_m(self.last_lat, self.last_lon, to.lat, to.lon);
        let eta_ms = self.last_gs_kt.filter(|gs| *gs >= ETA_MIN_KT).and_then(|gs| {
            let now_mps = f64::from(gs) * MPS_PER_KT;
            // In the climb, and in a hold, the present speed is not the speed of the way left.
            let climbing_low =
                self.vert_fpm.is_some_and(|v| v >= LEVEL_FPM) && self.last_alt_ft.is_none_or(|a| a < ETA_CLIMB_FT);
            let mps = match p.usual_mps {
                Some(usual) => now_mps.max(f64::from(usual)),
                None if climbing_low => return None,
                None => now_mps,
            };
            let alt_ft = f64::from(self.last_alt_ft.unwrap_or(0).clamp(0, MAX_ALT_FT));
            // The usual speed is the whole flight's, its descent and approach included, so
            // in the climb, where it is the faster one, nothing is added to it.
            let allowance_s = if climbing_low { 0.0 } else { ETA_APPROACH_S + alt_ft / ETA_FT_PER_MIN * 60.0 };
            let s = remaining_m / mps + allowance_s;
            let at = self.last_ms + (s / 60.0).round() as i64 * 60_000;
            Some(at - at.rem_euclid(60_000)).filter(|at| *at >= now_ms)
        });
        Some(Prediction {
            dest: p.dest,
            basis: p.basis,
            confidence: p.confidence,
            observations: p.observations,
            remaining_km: (remaining_m / 100.0).round() / 10.0,
            eta_ms,
        })
    }

    /// Where the leg is estimated to be now, when it went silent at cruise on its way to a
    /// destination and left what the feeds hear. `None` unless all of this holds:
    ///
    /// - the leg is in the air, or was closed as `lost` and may still go on, and its last fix
    ///   is from `COAST_AFTER_MS` to `COAST_MAX_MS` old;
    /// - since that fix the leg left what the feeds hear, which silence alone does not say:
    ///   a feed is asked for one circle at a time, so an aircraft inside coverage goes
    ///   unheard for as long as no call covers it. Either the feed of the last fix looked
    ///   for it and did not find it, see `Flight::missed`, or the estimate is
    ///   `COAST_UNHEARD_M` or more from every airport, where no feed hears. A leg that was
    ///   estimated stays so until it is heard: `Flights::sweep` keeps that with the leg;
    /// - that fix was at `COAST_MIN_ALT_FT` or above, at `COAST_MIN_KT` or more, and not
    ///   descending by `LEVEL_FPM` or more;
    /// - the leg had a predicted destination, at least `COAST_MIN_M` from that fix, and its
    ///   track was within `COAST_MAX_OFF_DEG` of the bearing there;
    /// - the estimate is still more than `COAST_HANDOVER_M` from the destination.
    ///
    /// A leg put back after a restart has no speed, track or prediction, so no estimate,
    /// until it is heard again.
    ///
    /// The error radius is how far the estimate is from where the aircraft would be had it
    /// kept its last track instead of turning onto the great circle, plus `COAST_SPEED_SHARE`
    /// of the way for the speed. For AAL5 on 26 December 2026, silent for 12.8 minutes over
    /// Mexico with its track 29° off the bearing to Honolulu, the great circle was 71 km from
    /// where it was heard again after 167 km, and this radius would have been 100 km.
    ///
    /// The place is worked out when asked. All that is kept is that the leg left coverage.
    pub fn coast(&self, now_ms: i64) -> Option<Coast> {
        if now_ms - self.last_ms < COAST_AFTER_MS {
            return None;
        }
        let c = self.projected(now_ms)?;
        (self.left || !airports::within(c.lat, c.lon, COAST_UNHEARD_M / 1000.0)).then_some(c)
    }

    /// A successful call of `source` at `now_ms` returned the aircraft within `radius_m` of
    /// `centre`, and the fixes of its reply are taken in. The leg left coverage when the call
    /// missed it: `source` gave the leg's last fix, so it heard the aircraft, that fix is
    /// older than `COAST_MISSED_MS`, and the circle holds every place the aircraft may be,
    /// which is the estimate and its error radius. The call of another feed says nothing:
    /// feeds do not hear the same aircraft.
    fn missed(&mut self, source: SourceId, centre: (f64, f64), radius_m: f64, now_ms: i64) {
        let silent_ms = now_ms - self.last_ms;
        if self.left || self.last_source != Some(source) || silent_ms <= COAST_MISSED_MS {
            return;
        }
        // Most legs are far to the north or south of the circle: no estimate is worked out.
        let reach_m =
            radius_m + self.course.map_or(0.0, |(gs, _)| f64::from(gs) * MPS_PER_KT * silent_ms as f64 / 1000.0);
        if (self.last_lat - centre.0).abs() > (reach_m / EARTH_RADIUS_M).to_degrees() {
            return;
        }
        self.left = self
            .projected(now_ms)
            .is_some_and(|c| great_circle_m(c.lat, c.lon, centre.0, centre.1) + c.err_m <= radius_m);
    }

    /// Where the leg would be now had it flown on from its last fix: the estimate of `coast`,
    /// however short the silence, and whether or not the leg left coverage.
    fn projected(&self, now_ms: i64) -> Option<Coast> {
        let silent_ms = now_ms - self.last_ms;
        if !(0..=COAST_MAX_MS).contains(&silent_ms) || self.unheard {
            return None;
        }
        let dest = match self.status {
            Status::Airborne => self.predicted.map(|p| p.dest),
            Status::Lost if self.resumable => self.lost_to,
            _ => None,
        }?;
        let alt_ft = self.last_alt_ft.filter(|a| *a >= COAST_MIN_ALT_FT)?;
        let (gs_kt, track) = self.course.filter(|(gs, _)| *gs >= COAST_MIN_KT)?;
        if self.vert_fpm.is_some_and(|v| v <= -LEVEL_FPM) {
            return None;
        }
        let to = dest.get();
        let (lat, lon) = (self.last_lat, self.last_lon);
        let whole_m = great_circle_m(lat, lon, to.lat, to.lon);
        if whole_m < COAST_MIN_M {
            return None;
        }
        let off = (f64::from(track) - bearing_deg(lat, lon, to.lat, to.lon) + 180.0).rem_euclid(360.0) - 180.0;
        if off.abs() > COAST_MAX_OFF_DEG {
            return None;
        }
        let flown_m = f64::from(gs_kt) * MPS_PER_KT * silent_ms as f64 / 1000.0;
        if whole_m - flown_m <= COAST_HANDOVER_M {
            return None;
        }
        let (est_lat, est_lon) = along_great_circle(lat, lon, to.lat, to.lon, flown_m / whole_m);
        let err_m = flown_m * (2.0 * (off.abs().to_radians() / 2.0).sin() + COAST_SPEED_SHARE);
        Some(Coast {
            lat: est_lat,
            lon: est_lon,
            track_deg: bearing_deg(est_lat, est_lon, to.lat, to.lon),
            gs_kt,
            alt_ft,
            err_m,
            last_ms: self.last_ms,
            last_lat: lat,
            last_lon: lon,
            dest,
            remaining_km: ((whole_m - flown_m) / 100.0).round() / 10.0,
        })
    }

    /// The leg as an observation of its route: it has an airline's callsign and both
    /// airports, and they differ.
    fn observation(&self) -> Option<Observation> {
        let (origin, dest) = (self.origin?, self.dest?);
        let callsign = Callsign::parse(self.callsign.as_deref()?)?;
        let duration_s = match (self.takeoff_ms, self.landed_ms) {
            (Some(off), Some(on)) if on > off => u32::try_from((on - off) / 1000).ok(),
            _ => None,
        };
        let left_ms = self.takeoff_ms.unwrap_or(self.started_ms);
        (origin != dest).then_some(Observation { callsign, origin, dest, left_ms, duration_s })
    }

    /// Works out where the leg is expected to land, from where it is now. `track` is where
    /// the aircraft points, when the fix says.
    ///
    /// With an origin: the learned route when `Routes::predict` names one. Otherwise the
    /// published route's next stop from there, unless the callsign's latest leg from there
    /// went somewhere else. Without an origin: the far end of a published direct route, when
    /// the aircraft is no farther from it than the route is long and is not leaving it.
    ///
    /// An airport the leg already flew away from is not predicted again, whatever callsign
    /// the leg has now, and one it was predicted to before keeps how near the leg has been.
    /// Returns the basis of a prediction that is dropped here for that: the leg is `RECEDE_M`
    /// farther from the airport than it had been when it was last predicted there.
    fn predict(&mut self, routes: &Routes, track: Option<f32>, now_ms: i64) -> Option<Basis> {
        let past = self.predicted.take().map(|p| Past { dest: p.dest, closest_m: p.closest_m, dropped: false });
        self.past = past.or(self.past);
        let text = self.callsign.as_deref().filter(|_| self.status == Status::Airborne)?;
        let callsign = Callsign::parse(text)?;
        let here = (self.last_lat, self.last_lon);
        let away = |to: AirportId| great_circle_m(here.0, here.1, to.get().lat, to.get().lon);
        let between = |a: AirportId, b: AirportId| great_circle_m(a.get().lat, a.get().lon, b.get().lat, b.get().lon);
        // The speed a route averages, from its typical time between take-off and landing.
        let usual = |from: AirportId, to: AirportId, typical_s: Option<u32>| {
            typical_s.filter(|s| *s > 0).map(|s| (between(from, to) / f64::from(s)) as f32)
        };
        // Pointing away from the airport, and far from it or climbing: it left there.
        let leaving = |to: AirportId| {
            let off =
                |t: f32| (f64::from(t) - bearing_deg(here.0, here.1, to.get().lat, to.get().lon)).rem_euclid(360.0);
            track.is_some_and(|t| (90.0..=270.0).contains(&off(t)))
                && (away(to) > LEAVING_M || self.vert_fpm.is_some_and(|v| v >= LEVEL_FPM))
        };
        let found = match self.origin {
            Some(origin) => {
                match (routes.predict(callsign, origin, now_ms), routes.latest_from(callsign, origin, now_ms)) {
                    (Some(e), _) => {
                        Some((e.dest, Basis::Learned, Some(e.confidence), e.seen, usual(origin, e.dest, e.typical_s)))
                    }
                    (None, latest) => {
                        standing::next_stop(text, origin).filter(|to| latest.is_none_or(|l| l.dest == *to)).map(|to| {
                            let typical_s = latest.and_then(|l| l.typical_duration_s());
                            (to, Basis::Standing, None, latest.map_or(0, |l| l.seen), usual(origin, to, typical_s))
                        })
                    }
                }
            }
            None => standing::direct(text)
                .filter(|(from, to)| away(*to) <= between(*from, *to) + RECEDE_M && !leaving(*to))
                .map(|(_, to)| (to, Basis::Standing, None, 0, None)),
        };
        let known = self.past;
        let (dest, basis, confidence, observations, usual_mps) =
            found.filter(|(to, ..)| self.origin != Some(*to) && !known.is_some_and(|k| k.dropped && k.dest == *to))?;
        let now_m = away(dest) as f32;
        let closest_m = now_m.min(known.filter(|k| k.dest == dest).map_or(f32::MAX, |k| k.closest_m));
        // Predicted there before, under this callsign or another, and far off since.
        if f64::from(now_m) > f64::from(closest_m) + RECEDE_M {
            self.past = Some(Past { dest, closest_m, dropped: true });
            return Some(basis);
        }
        self.predicted = Some(Predicted { dest, basis, confidence, observations, closest_m, usual_mps });
        None
    }

    /// Keeps what the leg predicts now, when this fix is one its landing will be scored at:
    /// the first with a prediction, and the first of every `score::EVERY_MS` after it.
    fn mark(&mut self) {
        if self.status != Status::Airborne {
            return;
        }
        let due = match &self.marks {
            None => self.predicted.is_some(),
            Some(m) => m.due(self.last_ms) || (m.wants_eta() && self.predicted.is_some()),
        };
        if !due {
            return;
        }
        let snap = match self.prediction(self.last_ms) {
            Some(p) => {
                let bucket = score::bucket(p.basis, p.confidence, p.observations, self.origin.is_some());
                Snap::of(self.last_ms, p.dest, p.basis, bucket, p.eta_ms)
            }
            None => Snap::nothing(self.last_ms),
        };
        let first = (!self.late).then_some(snap);
        self.marks.get_or_insert_with(|| Box::new(Marks::new(first))).take(snap);
    }

    /// Scores the landing that was heard, once it can no longer be a touch-and-go.
    fn settle(&mut self, scores: &mut Scores) {
        let Some(landed_ms) = self.landed_ms.filter(|_| std::mem::take(&mut self.pending)) else { return };
        let landing = Landing {
            icao: self.icao.0,
            started_ms: self.started_ms,
            landed_ms,
            callsign: self.callsign.as_deref(),
            origin: self.origin,
            dest: self.dest,
            at: (self.last_lat, self.last_lon),
            airline: self.callsign.as_deref().and_then(Callsign::parse).is_some(),
            late: self.late,
        };
        scores.landed(&landing, self.marks.as_deref());
    }

    /// The write of the leg as it is now.
    fn write(&mut self) -> Write {
        let renamed = std::mem::take(&mut self.renamed);
        Write::UpsertFlight { row: Box::new(self.row()), renamed }
    }

    /// Opens a leg on `fix`, the first in the air.
    fn open(who: &Who, ground: Option<GroundRef>, fix: &Fix) -> Flight {
        let near = ground
            .filter(|g| g.at_ms < fix.at_ms && distance_m(g.lat, g.lon, fix.lat, fix.lon) <= NEAR_GROUND_KM * 1000.0);
        let seen = near.filter(|g| g.heard && fix.at_ms - g.at_ms <= GAP_MS);
        let rate = fix.tele.vert_rate_fpm().map(i32::from);
        let lands = Lands::of(who.type_code, who.category);
        let origin = match near {
            Some(g) => places::stop(g.lat, g.lon, lands, GROUND_REACH),
            None if rate.is_some_and(|v| v >= LEVEL_FPM) => low_stop(fix.lat, fix.lon, fix.alt_ft, lands),
            None => None,
        };
        let origin = origin.map(|(stop, _)| stop);
        let (at_ms, lat, lon) = seen.map_or((fix.at_ms, fix.lat, fix.lon), |g| (g.at_ms, g.lat, g.lon));
        let mut flight = Flight {
            icao: fix.icao,
            started_ms: at_ms,
            callsign: who.callsign.map(Text::new),
            reg: who.reg.map(Text::new),
            type_code: who.type_code.map(Text::new),
            takeoff_ms: seen.map(|_| fix.at_ms),
            landed_ms: None,
            status: Status::Airborne,
            origin: origin.and_then(Stop::airport),
            dest: None,
            origin_place: origin.and_then(Stop::place),
            dest_place: None,
            inferred: None,
            max_alt_ft: None,
            last_ms: at_ms,
            last_lat: lat,
            last_lon: lon,
            last_alt_ft: seen.map(|_| 0),
            touch_and_goes: 0,
            dist_m: 0.0,
            mark: (lat, lon),
            last_gs_kt: None,
            vert_fpm: None,
            heard_ms: at_ms,
            resumable: false,
            renamed: false,
            renamed_ms: None,
            unheard: false,
            predicted: None,
            past: None,
            course: None,
            lost_to: None,
            last_source: None,
            left: false,
            marks: None,
            late: false,
            pending: false,
            lands,
        };
        flight.advance(fix);
        flight
    }

    /// Adds distance up to a place, unless the step is too fast to be real.
    fn add_distance(&mut self, lat: f64, lon: f64, at_ms: i64, whole: bool) {
        let d = distance_m(self.mark.0, self.mark.1, lat, lon);
        let dt_s = (at_ms - self.last_ms).max(1_000) as f64 / 1000.0;
        let step = distance_m(self.last_lat, self.last_lon, lat, lon);
        if (d >= STEP_M || whole) && step / dt_s <= MAX_STEP_M_PER_S {
            self.dist_m += d;
            self.mark = (lat, lon);
        }
    }

    /// Adds the way to a place the aircraft reached unheard: what is left up to the last fix,
    /// then the straight line on. The last fix stays the leg's end, so the distance is
    /// measured up to it and `distance_km` adds nothing after it.
    fn add_unheard_end(&mut self, lat: f64, lon: f64, at_ms: i64) {
        let dt_s = (at_ms - self.last_ms).max(1_000) as f64 / 1000.0;
        let step = distance_m(self.last_lat, self.last_lon, lat, lon);
        if step / dt_s <= MAX_STEP_M_PER_S {
            self.dist_m += distance_m(self.mark.0, self.mark.1, self.last_lat, self.last_lon) + step;
            self.mark = (self.last_lat, self.last_lon);
        }
    }

    /// Takes a newer fix into the leg. Returns the basis of a prediction that the fix
    /// contradicts: the aircraft is `RECEDE_M` farther from the airport than it has been.
    /// The prediction is then gone for the rest of the leg.
    fn advance(&mut self, fix: &Fix) -> Option<Basis> {
        let dt = fix.at_ms - self.last_ms;
        let alt = if fix.ground { Some(0) } else { fix.alt_ft };
        self.vert_fpm = fix.tele.vert_rate_fpm().map(i32::from).or_else(|| {
            let (a, b) = (self.last_alt_ft?, alt?);
            (5_000..=GAP_MS).contains(&dt).then(|| (f64::from(b - a) * 60_000.0 / dt as f64) as i32)
        });
        if let Some(a) = alt.filter(|a| !fix.ground && *a <= MAX_ALT_FT) {
            self.max_alt_ft = Some(self.max_alt_ft.map_or(a, |m| m.max(a)));
        }
        self.add_distance(fix.lat, fix.lon, fix.at_ms, false);
        (self.last_ms, self.last_lat, self.last_lon, self.last_alt_ft) = (fix.at_ms, fix.lat, fix.lon, alt);
        self.last_gs_kt = fix.gs_kt;
        self.course = match (fix.gs_kt, fix.track_deg) {
            (Some(gs), Some(track)) => Some((gs, track)),
            // A fix with a position alone, as the last one before a silence often is.
            _ => self.course.filter(|_| dt <= GAP_MS),
        };
        (self.heard_ms, self.unheard) = (fix.at_ms, false);
        (self.last_source, self.left) = (Some(fix.source), false);
        let p = self.predicted.as_mut()?;
        let to = p.dest.get();
        let away = great_circle_m(fix.lat, fix.lon, to.lat, to.lon);
        if away <= f64::from(p.closest_m) {
            p.closest_m = away as f32;
            return None;
        }
        if away <= f64::from(p.closest_m) + RECEDE_M {
            return None;
        }
        let p = self.predicted.take()?;
        self.past = Some(Past { dest: p.dest, closest_m: p.closest_m, dropped: true });
        Some(p.basis)
    }

    /// Takes the aircraft's names. Returns true when the callsign changed.
    fn name(&mut self, who: &Who) -> bool {
        if self.reg.is_none() {
            self.reg = who.reg.map(Text::new);
        }
        if self.type_code.is_none() {
            self.type_code = who.type_code.map(Text::new);
        }
        self.lands = self.lands.max(Lands::of(who.type_code, who.category));
        let changed = who.callsign.is_some() && who.callsign != self.callsign.as_deref();
        if changed {
            self.callsign = who.callsign.map(Text::new);
            self.renamed = true;
        }
        changed
    }

    /// True when a change of callsign waits to be written and the last one was written
    /// `RENAME_EVERY_MS` ago or more. The first is due at once.
    fn rename_due(&mut self, now_ms: i64) -> bool {
        let due = self.renamed && self.renamed_ms.is_none_or(|at| now_ms - at >= RENAME_EVERY_MS);
        if due {
            self.renamed_ms = Some(now_ms);
        }
        due
    }

    /// When the leg was last known to be flying. For a leg put back after a restart and not
    /// heard since, that is when the instance before was last running, `down_from_ms`: it
    /// held the leg in the air until then, though the row is older.
    fn known_ms(&self, down_from_ms: i64) -> i64 {
        if self.unheard { self.last_ms.max(down_from_ms) } else { self.last_ms }
    }

    /// True when the silence before `fix` was too slow to have been spent flying.
    fn stopped_before(&self, fix: &Fix, down_from_ms: i64) -> bool {
        // Only the time nothing was running counts as silence for a leg put back after a
        // restart. Its row may say it was by its take-off half an hour ago, and a hold or a
        // circuit is still there.
        if fix.at_ms - self.known_ms(down_from_ms) <= GAP_MS {
            return false;
        }
        let gap_ms = fix.at_ms - self.last_ms;
        let speeds: Vec<f64> = [self.last_gs_kt, fix.gs_kt].into_iter().flatten().map(f64::from).collect();
        if speeds.is_empty() {
            return false;
        }
        let usual_kt = speeds.iter().sum::<f64>() / speeds.len() as f64;
        let nm = distance_m(self.last_lat, self.last_lon, fix.lat, fix.lon) / 1_852.0;
        nm / (gap_ms as f64 / HOUR_MS as f64) < STOP_SPEED_SHARE * usual_kt
    }

    /// The airport, or the heliport or small airfield, the leg was on an approach to at its
    /// last fix in the air. All of:
    ///
    /// - at or below `LOW_FT`, and descending by `LEVEL_FPM` or more, by the rate the aircraft
    ///   reports or else by the fix before;
    /// - the nearest airport of the table is at most `LOW_AIRPORT_KM` away;
    /// - no faster than `APPROACH_MAX_KT`, when the fix has a speed;
    /// - farther than `ALIGNED_BEYOND_KM` out, its track is within 90° of the way to the
    ///   airport, when the fix has a track. The table has no runways, so the airport's
    ///   reference point stands for them.
    ///
    /// A helicopter instead: within `ROTOR_AIRPORT_KM`, at most `ROTOR_MAX_KT`, descending by
    /// `ROTOR_FPM` or more, whatever its track.
    ///
    /// A helicopter within `AIR_HELIPORT_KM` of a heliport or `ROTOR_AIRFIELD_KM` of a small
    /// airfield, and a light aircraft within `LIGHT_AIRFIELD_KM` of a small airfield, is on
    /// an approach to that place when it is nearer than the airport. See `places::stop`.
    ///
    /// An approach alone is not a landing: a go-around, a low pass and a touch-and-go all
    /// look the same up to here. The silence after it decides, see `APPROACH_SILENT_MS`.
    /// Never for a fix that is only the one a restart put back.
    pub fn approach(&self) -> Option<Stop> {
        let rotor = self.lands == Lands::Anywhere;
        let (max_km, min_fpm, max_kt) = if rotor {
            (ROTOR_AIRPORT_KM, ROTOR_FPM, ROTOR_MAX_KT)
        } else {
            (LOW_AIRPORT_KM, LEVEL_FPM, APPROACH_MAX_KT)
        };
        if self.unheard
            || self.last_alt_ft.is_none_or(|a| a > LOW_FT)
            || self.vert_fpm.is_none_or(|v| v > -min_fpm)
            || self.last_gs_kt.is_some_and(|gs| gs > max_kt)
        {
            return None;
        }
        let (stop, km) = places::stop(self.last_lat, self.last_lon, self.lands, air_reach(self.lands, max_km))?;
        let to = stop.position();
        let away = |track: f32| {
            let off = (f64::from(track) - bearing_deg(self.last_lat, self.last_lon, to.0, to.1)).rem_euclid(360.0);
            (90.0..=270.0).contains(&off)
        };
        let leaving = !rotor && km > ALIGNED_BEYOND_KM && self.course.is_some_and(|(_, track)| away(track));
        (!leaving).then_some(stop)
    }

    /// The airport a leg that went silent in a descent was on its way to: the one it was
    /// predicted to, when its last fix was at or below `DESCENT_MAX_FT`, descending by
    /// `LEVEL_FPM` or more and at most `DESCENT_KM` from it. The prediction is by the
    /// callsign's earlier flights or its published route, never by this leg's own track, and
    /// one the leg flew away from is gone by now.
    fn descent(&self) -> Option<AirportId> {
        let p = self.predicted.filter(|_| !self.unheard)?;
        let to = p.dest.get();
        let low =
            self.last_alt_ft.is_some_and(|a| a <= DESCENT_MAX_FT) && self.vert_fpm.is_some_and(|v| v <= -LEVEL_FPM);
        (low && great_circle_m(self.last_lat, self.last_lon, to.lat, to.lon) <= DESCENT_KM * 1000.0).then_some(p.dest)
    }

    /// Where a leg that has gone silent in the air came down, and what says so.
    fn unheard_landing(&self) -> Option<(Stop, Inferred)> {
        let descent = || self.descent().map(|a| (Stop::Airport(a), Inferred::Descent));
        self.approach().map(|a| (a, Inferred::Approach)).or_else(descent)
    }

    /// True for a leg that ended with no destination and was last heard coming down
    /// within `DESCENT_KM` of `airport`, which its aircraft is now heard to leave.
    fn came_down_by(&self, airport: AirportId) -> bool {
        let to = airport.get();
        let low =
            self.vert_fpm.is_some_and(|v| v <= -LEVEL_FPM) || self.last_alt_ft.is_some_and(|a| a <= DEPARTED_MAX_FT);
        self.dest_stop().is_none()
            && !self.unheard
            && low
            && great_circle_m(self.last_lat, self.last_lon, to.lat, to.lon) <= DESCENT_KM * 1000.0
    }

    /// Brings a leg put back in the air after a restart up to a point of its stored track
    /// that is newer than its row. The leg is still not heard since the restart.
    fn catch_up(&mut self, at_ms: i64, lat: f64, lon: f64, alt_ft: Option<i32>) {
        if self.status != Status::Airborne || !self.unheard || at_ms <= self.last_ms {
            return;
        }
        if let Some(a) = alt_ft.filter(|a| *a <= MAX_ALT_FT) {
            self.max_alt_ft = Some(self.max_alt_ft.map_or(a, |m| m.max(a)));
        }
        self.add_distance(lat, lon, at_ms, true);
        (self.last_ms, self.last_lat, self.last_lon, self.last_alt_ft) = (at_ms, lat, lon, alt_ft);
    }

    /// Ends the leg as landed at `stop` with nobody having heard it there.
    fn land_unheard(&mut self, stop: Stop, how: Inferred) {
        (self.status, self.inferred) = (Status::Landed, Some(how));
        self.set_dest(Some(stop));
        self.lost_to = None;
    }
}

/// How near each kind of place is to a fix in the air that is low by it, for an aircraft
/// that can land at it: the airport within `airport_km`.
fn air_reach(lands: Lands, airport_km: f64) -> Reach {
    let airfield_km = if lands == Lands::Anywhere { ROTOR_AIRFIELD_KM } else { LIGHT_AIRFIELD_KM };
    Reach { airport_km, airfield_km, heliport_km: AIR_HELIPORT_KM }
}

/// Where a leg first heard low and climbing took off from. A helicopter's airport must be as
/// near as on its approach: it lifts off from places no table has, and one first heard 12 km
/// from an airport did not leave from it.
fn low_stop(lat: f64, lon: f64, alt_ft: Option<i32>, lands: Lands) -> Option<(Stop, f64)> {
    let airport_km = if lands == Lands::Anywhere { ROTOR_AIRPORT_KM } else { LOW_AIRPORT_KM };
    alt_ft.filter(|a| *a <= LOW_FT).and_then(|_| places::stop(lat, lon, lands, air_reach(lands, airport_km)))
}

/// The legs held in memory: every aircraft's latest, and earlier ones that ended in the
/// last `RECENT_MS` and have an airport, for the boards.
#[derive(Clone, Debug, Default)]
pub struct Flights {
    /// Each leg in a block of its own, so the room the table keeps spare is room for
    /// pointers.
    current: HashMap<Icao, Box<Flight>>,
    past: Vec<Flight>,
    /// The UTC day `opened` counts.
    day: i64,
    opened: u32,
    /// When the instance before a restart was last known to run: the newest fix of the rows
    /// put back. Legs open and close every few seconds, so it is close to when it stopped.
    down_from_ms: i64,
    /// What the legs that ended taught: where each callsign flies. See `routes`.
    pub routes: Routes,
    /// How the predictions turned out since the start, by `Basis::ALL`.
    scores: [Score; 2],
    /// How the predictions of the legs heard to land turned out, by day. See `score`.
    pub accuracy: Scores,
    /// How the flights listed as due by their habit turned out. See `habits`.
    pub watch: Watch,
    /// The aircraft whose leg was closed as landed unheard since `take_unheard` was last
    /// called: each is taken to stand at its leg's destination until it is heard again.
    unheard: Vec<Icao>,
}

impl Flights {
    /// The latest leg of an aircraft, if it is airborne or ended in the last `RECENT_MS`.
    pub fn latest(&self, icao: Icao) -> Option<&Flight> {
        self.current.get(&icao).map(|f| &**f)
    }

    /// Every aircraft's latest leg, in no order: the only legs that can be estimated.
    pub fn latest_legs(&self) -> impl Iterator<Item = &Flight> {
        self.current.values().map(|f| &**f)
    }

    /// Every leg held, in no order.
    pub fn all(&self) -> impl Iterator<Item = &Flight> {
        self.current.values().map(|f| &**f).chain(&self.past)
    }

    /// Legs that started in the UTC day of `now_ms`.
    pub fn opened_today(&self, now_ms: i64) -> u32 {
        if now_ms.div_euclid(DAY_MS) == self.day { self.opened } else { 0 }
    }

    /// How the predictions of one basis turned out since the start.
    pub fn score(&self, basis: Basis) -> Score {
        self.scores[basis as usize]
    }

    /// The aircraft whose legs were closed as landed with nobody hearing them on the ground,
    /// since this was last called.
    pub fn take_unheard(&mut self) -> Vec<Icao> {
        std::mem::take(&mut self.unheard)
    }

    /// A leg has ended with a destination: its route is learned, and its prediction scored.
    ///
    /// Not when the destination is the prediction itself, `Inferred::Descent`: it would
    /// count every such prediction as right, and teach the route it was predicted from.
    fn ended(routes: &mut Routes, scores: &mut [Score; 2], f: &mut Flight, out: &mut Vec<Write>) {
        f.pending = f.landed_ms.is_some();
        let predicted = f.predicted.take();
        if f.inferred == Some(Inferred::Descent) {
            return;
        }
        if let (Some(p), Some(dest)) = (predicted, f.dest) {
            let score = &mut scores[p.basis as usize];
            if p.dest == dest { score.right += 1 } else { score.wrong += 1 }
        }
        if let Some(o) = f.observation().filter(|o| !routes.full() || routes.knows(o)) {
            out.push(Write::UpsertRoute { row: Box::new(routes.learn(&o)) });
        }
    }

    /// A leg that had ended flies on: what it taught is taken back.
    fn went_on(routes: &mut Routes, f: &Flight, out: &mut Vec<Write>) {
        if f.inferred == Some(Inferred::Descent) {
            return;
        }
        match f.observation().and_then(|o| routes.unlearn(&o)) {
            Some(Undone::Row(row)) => out.push(Write::UpsertRoute { row: Box::new(row) }),
            Some(Undone::Gone { callsign, origin, dest }) => out.push(Write::DeleteRoute { callsign, origin, dest }),
            None => {}
        }
    }

    fn count_opened(&mut self, started_ms: i64) {
        let day = started_ms.div_euclid(DAY_MS);
        if day > self.day {
            (self.day, self.opened) = (day, 0);
        }
        self.opened += u32::from(day == self.day);
    }

    /// Steps an aircraft's legs with a newly served fix. `ground` is where it was last
    /// known on the ground before this fix.
    pub fn on_fix(&mut self, who: &Who, ground: Option<GroundRef>, fix: &Fix, out: &mut Vec<Write>) {
        if fix.ground {
            self.on_ground_fix(fix, out);
        } else {
            self.on_air_fix(who, ground, fix, out);
        }
    }

    fn on_ground_fix(&mut self, fix: &Fix, out: &mut Vec<Write>) {
        if fix.gs_kt.is_some_and(|gs| gs > GROUND_MAX_KT) {
            return;
        }
        let down_from_ms = self.down_from_ms;
        let Some(f) = self.current.get_mut(&fix.icao) else { return };
        if fix.at_ms <= f.last_ms {
            return;
        }
        match f.status {
            // Heard on the ground after all: it is not flying on.
            Status::Landed if f.inferred.is_none() => f.resumable = false,
            // Its landing was inferred, and here it is on that airport's ground: the leg is
            // one found on the ground now, at the place it stands at, which for a helicopter
            // can be a pad by the airport it was coming down to. Heard on another ground, or
            // half a day later, the aircraft has moved on unheard, and the leg stays as it
            // was worked out.
            Status::Landed => {
                let here = places::stop(fix.lat, fix.lon, f.lands, GROUND_REACH).map(|(stop, _)| stop);
                let airport = airports::nearest(fix.lat, fix.lon, GROUND_AIRPORT_KM).map(|(id, _)| id);
                f.resumable = false;
                let there = here == f.dest_stop() || (f.dest.is_some() && airport == f.dest);
                if there && fix.at_ms - f.last_ms <= RECENT_MS {
                    f.inferred = None;
                    f.set_dest(here);
                    out.push(f.write());
                }
            }
            Status::Airborne if f.takeoff_ms.is_some_and(|off| fix.at_ms - off < MIN_AIR_MS) => {}
            Status::Airborne | Status::Lost => {
                let unheard_ms = fix.at_ms - f.known_ms(down_from_ms);
                if unheard_ms > RECENT_MS {
                    // Not known to fly for so long that it may have landed and left again
                    // anywhere since. This ground is not where that leg came down.
                    if f.status == Status::Airborne {
                        (f.status, f.resumable, f.predicted) = (Status::Lost, false, None);
                        out.push(f.write());
                    }
                    return;
                }
                let seen = f.status == Status::Airborne && unheard_ms <= GAP_MS;
                if seen {
                    f.add_distance(fix.lat, fix.lon, fix.at_ms, true);
                    f.landed_ms = Some(fix.at_ms);
                    (f.last_ms, f.last_lat, f.last_lon, f.last_alt_ft) = (fix.at_ms, fix.lat, fix.lon, Some(0));
                } else {
                    f.add_unheard_end(fix.lat, fix.lon, fix.at_ms);
                }
                f.status = Status::Landed;
                f.set_dest(places::stop(fix.lat, fix.lon, f.lands, GROUND_REACH).map(|(stop, _)| stop));
                f.resumable = false;
                out.push(f.write());
                Self::ended(&mut self.routes, &mut self.scores, f, out);
            }
        }
    }

    fn on_air_fix(&mut self, who: &Who, ground: Option<GroundRef>, fix: &Fix, out: &mut Vec<Write>) {
        enum Act {
            Update,
            /// A touch-and-go, or heard flying again after a silence it could have flown.
            GoOn {
                touch_and_go: bool,
            },
            New,
        }
        let act = match self.current.get(&fix.icao) {
            None => Act::New,
            Some(f) if fix.at_ms <= f.last_ms => return,
            Some(f) => match f.status {
                Status::Airborne if !f.stopped_before(fix, self.down_from_ms) => Act::Update,
                Status::Airborne => Act::New,
                Status::Landed if f.landed_ms.is_some_and(|l| fix.at_ms - l <= TOUCH_AND_GO_MS) => {
                    Act::GoOn { touch_and_go: true }
                }
                _ if f.resumable && !f.stopped_before(fix, self.down_from_ms) => Act::GoOn { touch_and_go: false },
                _ => Act::New,
            },
        };
        let flying = fix.gs_kt.is_none_or(|gs| gs >= OPEN_MIN_KT);
        match act {
            Act::Update => {
                let f = self.current.get_mut(&fix.icao).expect("matched");
                if let Some(basis) = f.advance(fix) {
                    self.scores[basis as usize].dropped += 1;
                }
                if f.name(who)
                    && let Some(basis) = f.predict(&self.routes, fix.track_deg, fix.at_ms)
                {
                    self.scores[basis as usize].dropped += 1;
                }
                f.mark();
                if f.rename_due(fix.at_ms) {
                    out.push(f.write());
                }
            }
            Act::GoOn { touch_and_go } if flying => {
                let f = self.current.get_mut(&fix.icao).expect("matched");
                Self::went_on(&mut self.routes, f, out);
                (f.status, f.landed_ms, f.resumable) = (Status::Airborne, None, false);
                f.set_dest(None);
                (f.lost_to, f.pending, f.inferred) = (None, false, None);
                f.touch_and_goes += u16::from(touch_and_go);
                f.advance(fix);
                f.name(who);
                let _ = f.predict(&self.routes, fix.track_deg, fix.at_ms);
                f.mark();
                out.push(f.write());
            }
            Act::New if flying => {
                let mut flight = Flight::open(who, ground, fix);
                // A leg still open here stopped somewhere during the silence: where its last
                // fix was on an approach to, or else where the aircraft now leaves from.
                if let Some(f) = self.current.get_mut(&fix.icao).filter(|f| f.status == Status::Airborne) {
                    let left =
                        flight.origin.filter(|o| f.came_down_by(*o)).map(|o| (Stop::Airport(o), Inferred::Departure));
                    (f.status, f.resumable) = (Status::Landed, false);
                    if let Some((airport, how)) = f.approach().map(|a| (a, Inferred::Approach)).or(left) {
                        f.land_unheard(airport, how);
                    }
                    out.push(f.write());
                    Self::ended(&mut self.routes, &mut self.scores, f, out);
                }
                // A leg that was lost, coming down by the airport this one leaves: it landed there.
                if let Some(f) = self.current.get_mut(&fix.icao).filter(|f| f.status == Status::Lost)
                    && let Some(airport) = flight.origin.filter(|o| f.came_down_by(*o))
                {
                    f.land_unheard(Stop::Airport(airport), Inferred::Departure);
                    f.resumable = false;
                    out.push(f.write());
                    Self::ended(&mut self.routes, &mut self.scores, f, out);
                }
                // The leg before is over for good: a landing heard on it is scored now.
                if let Some(f) = self.current.get_mut(&fix.icao) {
                    f.settle(&mut self.accuracy);
                }
                let _ = flight.predict(&self.routes, fix.track_deg, fix.at_ms);
                flight.mark();
                out.push(flight.write());
                self.count_opened(flight.started_ms);
                if let Some(old) = self.current.insert(fix.icao, Box::new(flight))
                    && (old.origin.is_some() || old.dest.is_some())
                {
                    self.past.push(*old);
                }
            }
            Act::GoOn { .. } | Act::New => {}
        }
    }

    /// Ends the leg of an aircraft whose first stay on the ground after the leg's last fix
    /// began at `since_ms` at `(lat, lon)`. Nobody heard it land: the leg ends as `landed`,
    /// landing not observed, at the airport it stood at. This is for a start: a leg was in the
    /// air when this code stopped, and other code, which keeps stays and no legs, saw the
    /// aircraft park before this code started again.
    ///
    /// Only when the stay began at most `RECENT_MS` after the leg was last known to fly, as a
    /// `lost` leg is given. After longer the aircraft may have landed unheard and flown on, and
    /// the stay says nothing about this leg.
    pub fn on_parked(&mut self, icao: Icao, since_ms: i64, lat: f64, lon: f64, out: &mut Vec<Write>) {
        let down_from_ms = self.down_from_ms;
        let Some(f) = self.current.get_mut(&icao) else { return };
        if f.status == Status::Landed || since_ms <= f.last_ms || since_ms - f.known_ms(down_from_ms) > RECENT_MS {
            return;
        }
        f.add_unheard_end(lat, lon, since_ms);
        f.status = Status::Landed;
        f.set_dest(places::stop(lat, lon, f.lands, GROUND_REACH).map(|(stop, _)| stop));
        f.resumable = false;
        out.push(f.write());
        Self::ended(&mut self.routes, &mut self.scores, f, out);
    }

    /// `(legs, bytes of the legs with their names, bytes of room for legs not held)`.
    #[cfg(any(test, feature = "replay"))]
    pub(crate) fn memory(&self) -> (usize, usize, usize) {
        let names = |f: &Flight| {
            [&f.callsign, &f.reg, &f.type_code].iter().map(|s| s.as_ref().map_or(0, Text::heap_bytes)).sum::<usize>()
        };
        let entry = size_of::<(Icao, Box<Flight>)>();
        let table = crate::mem::table_bytes(self.current.capacity(), entry);
        let held = self.current.len() * (entry + size_of::<Flight>()) + self.past.len() * size_of::<Flight>();
        let room = table + (self.current.len() + self.past.capacity()) * size_of::<Flight>();
        (self.current.len() + self.past.len(), held + self.all().map(names).sum::<usize>(), room - held)
    }

    /// Closes the legs not heard for `LOST_MS`, and forgets those that ended over
    /// `RECENT_MS` ago. Call once per tick.
    pub fn sweep(&mut self, now_ms: i64, out: &mut Vec<Write>) {
        let silent = |f: &&mut Flight| f.status == Status::Airborne && now_ms - f.heard_ms >= LOST_MS;
        let mut lost: Vec<&mut Flight> = self.current.values_mut().map(|f| &mut **f).filter(silent).collect();
        lost.sort_unstable_by_key(|f| f.icao);
        for f in lost {
            match f.unheard_landing() {
                Some((airport, how)) => {
                    f.land_unheard(airport, how);
                    self.unheard.push(f.icao);
                }
                None => (f.status, f.lost_to) = (Status::Lost, f.predicted.map(|p| p.dest)),
            }
            f.resumable = true;
            out.push(f.write());
            Self::ended(&mut self.routes, &mut self.scores, f, out);
        }
        // A landing is scored once it is too old to be a touch-and-go, in the order of the
        // addresses, so the misses kept do not depend on the order of a hash table.
        let settled = |f: &&mut Flight| f.pending && f.landed_ms.is_none_or(|l| now_ms - l > TOUCH_AND_GO_MS);
        let mut landed: Vec<&mut Flight> = self.current.values_mut().map(|f| &mut **f).filter(settled).collect();
        landed.sort_unstable_by_key(|f| f.icao);
        for f in landed {
            f.settle(&mut self.accuracy);
        }
        let (rows, misses) = self.accuracy.changed();
        out.extend(rows.into_iter().map(|row| Write::UpsertScore { row: Box::new(row) }));
        out.extend(misses.into_iter().map(|row| Write::InsertMiss { row: Box::new(row) }));
        self.current.retain(|_, f| f.status == Status::Airborne || now_ms - f.last_ms <= RECENT_MS);
        self.past.retain(|f| now_ms - f.last_ms <= RECENT_MS);
        if self.watch.due(now_ms) {
            let legs = self.current.values().map(|f| &**f).chain(&self.past);
            let rows = self.watch.step(&self.routes, legs, now_ms);
            out.extend(rows.into_iter().map(|row| Write::UpsertHabitScore { row }));
        }
        // A leg estimated where no feed hears stays estimated when the estimate comes near
        // an airport again: it is still not heard.
        for f in self.current.values_mut().filter(|f| !f.left && now_ms - f.last_ms >= COAST_AFTER_MS) {
            f.left = f.coast(now_ms).is_some();
        }
    }

    /// Takes a successful call of `source` that covered `radius_m` around `centre`, once its
    /// fixes are taken in: the legs it missed left coverage. See `Flight::missed`.
    ///
    /// A leg last heard on an approach `APPROACH_SILENT_MS` ago or longer, by this feed, whose
    /// airport the call held well inside its circle, is closed as landed there: the feed
    /// looked and the aircraft was gone. It goes on as the same leg if it is heard flying
    /// again and could have flown the silence, as a leg closed for silence does.
    pub fn on_call(&mut self, source: SourceId, centre: (f64, f64), radius_m: f64, now_ms: i64, out: &mut Vec<Write>) {
        let gone = |f: &Flight| {
            let silent = f.status == Status::Airborne
                && f.last_source == Some(source)
                && now_ms - f.last_ms >= APPROACH_SILENT_MS;
            let held = |a: Stop| {
                great_circle_m(centre.0, centre.1, a.position().0, a.position().1) + APPROACH_MARGIN_M <= radius_m
            };
            silent.then(|| f.approach()).flatten().filter(|a| held(*a))
        };
        let mut landed: Vec<(&mut Flight, Stop)> =
            self.current.values_mut().filter_map(|f| gone(f).map(|a| (&mut **f, a))).collect();
        landed.sort_unstable_by_key(|(f, _)| f.icao);
        for (f, airport) in landed {
            f.land_unheard(airport, Inferred::Approach);
            f.resumable = true;
            self.unheard.push(f.icao);
            out.push(f.write());
            Self::ended(&mut self.routes, &mut self.scores, f, out);
        }
        self.current.values_mut().for_each(|f| f.missed(source, centre, radius_m, now_ms));
    }

    /// After `restore`: a leg in the air is written when it opens and when it ends, so the
    /// one put back knows nothing after its take-off. Its stored track does: each row is the
    /// last point of it. Without this a leg whose aircraft landed before it was heard in the
    /// air again ended at its first fix, a flight of no minutes.
    pub fn catch_up(&mut self, rows: &[LastHeardRow]) -> usize {
        let mut n = 0;
        for r in rows {
            let Some(f) = u32::try_from(r.icao).ok().and_then(|raw| self.current.get_mut(&Icao(raw))) else { continue };
            // A point on the ground is stored as 0 ft: the leg in the air did not end there.
            let alt = r.alt_ft.map(|a| a as i32);
            if alt == Some(0) || r.at_ms <= f.last_ms {
                continue;
            }
            f.catch_up(r.at_ms, r.lat, r.lon, alt);
            n += 1;
        }
        n
    }

    /// Puts the stored legs back after a restart: those still airborne, and those of the
    /// last `RECENT_MS`. `opened_today` is how many started in the UTC day of `now_ms`.
    /// A leg put back airborne is given `LOST_MS` from now to be heard again.
    pub fn restore(&mut self, rows: Vec<FlightRow>, opened_today: u32, now_ms: i64) {
        (self.day, self.opened) = (now_ms.div_euclid(DAY_MS), opened_today);
        self.down_from_ms = rows.iter().map(|r| r.last_ms).filter(|at| *at <= now_ms).max().unwrap_or(0);
        let mut flights: Vec<Flight> = rows.into_iter().filter_map(|r| Flight::from_row(r, now_ms)).collect();
        flights.sort_unstable_by_key(|f| (f.icao, f.started_ms));
        for f in flights {
            if f.status != Status::Airborne && now_ms - f.last_ms > RECENT_MS {
                continue;
            }
            if let Some(mut old) = self.current.insert(f.icao, Box::new(f)) {
                // Only an aircraft's latest leg can still be in the air.
                if old.status == Status::Airborne {
                    old.status = Status::Lost;
                }
                if old.origin.is_some() || old.dest.is_some() {
                    self.past.push(*old);
                }
            }
        }
        // `routes` was put back first. A leg's prediction shows once it is heard again.
        for f in self.current.values_mut().filter(|f| f.status == Status::Airborne) {
            let _ = f.predict(&self.routes, None, now_ms);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::model::{FixKind, Report, SourceId, Telemetry, Text};
    use crate::score::Checkpoint;
    use crate::store::{self, testing};
    use crate::tracker::{StayRow, Tracker};

    pub(crate) const T0: i64 = 1_800_000_000_000;
    pub(crate) const MIN: i64 = 60_000;
    pub(crate) const ICAO: Icao = Icao(0x4ca6fb);
    pub(crate) const HEATHROW: (f64, f64) = (51.4707, -0.4599);
    pub(crate) const BARCELONA: (f64, f64) = (41.2971, 2.0785);
    /// 2 h 5 min from Heathrow to Barcelona, as flown.
    pub(crate) const TRIP_MIN: i64 = 125;

    /// A fix in the air at `alt_ft`, or on the ground when it is `None`.
    pub(crate) fn fix(at_ms: i64, at: (f64, f64), alt_ft: Option<i32>, gs_kt: f32) -> Report {
        Report {
            fix: Fix {
                source: SourceId::AdsbFi,
                icao: ICAO,
                at_ms,
                lat: at.0,
                lon: at.1,
                alt_ft,
                ground: alt_ft.is_none(),
                gs_kt: Some(gs_kt),
                track_deg: Some(160.0),
                kind: FixKind::Adsb,
                epu_m: 10.0,
                tele: Telemetry::default(),
            },
            callsign: Some("RYR922".into()),
            reg: Some("EI-DYX".into()),
            type_code: Some("B738".into()),
            category: Some("A3".into()),
        }
    }

    /// A written leg: `(started, status, take-off, landed, origin, destination)`.
    type Seen = (i64, i64, Option<i64>, Option<i64>, Option<String>, Option<String>);

    /// A tracker fed one fix at a time, with a sweep after each, and every write it asked for.
    pub(crate) struct Sim {
        pub(crate) t: Tracker,
        pub(crate) writes: Vec<Write>,
        /// The callsign every fix is given, in place of `fix`'s own.
        pub(crate) callsign: Option<&'static str>,
        /// The track every fix is given, in place of `fix`'s own.
        pub(crate) track: Option<f32>,
    }

    impl Sim {
        pub(crate) fn new() -> Sim {
            Sim { t: Tracker::new(), writes: Vec::new(), callsign: None, track: None }
        }

        /// A tracker whose aircraft flies under `callsign`.
        pub(crate) fn named(callsign: &'static str) -> Sim {
            Sim { callsign: Some(callsign), ..Sim::new() }
        }

        pub(crate) fn feed(&mut self, mut f: Report) {
            if let Some(callsign) = self.callsign {
                f.callsign = Some(Text::new(callsign));
            }
            if self.track.is_some() {
                f.fix.track_deg = self.track;
            }
            let now = f.at_ms + 1_000;
            self.t.ingest(vec![f], now);
            self.writes.extend(self.t.settle(now));
            self.writes.extend(self.t.sweep(now));
        }

        /// A successful call of `source` around `centre` that returned no aircraft.
        pub(crate) fn call(&mut self, source: SourceId, centre: (f64, f64), now_ms: i64) {
            let call = crate::feeds::Call { source, url: String::new(), centre: Some(centre) };
            self.t.note_poll(&call, now_ms, &crate::feeds::PollOutcome::Ok { fixes: 0 });
            self.writes.extend(self.t.settle(now_ms));
        }

        /// A sweep a minute with no fix, as the ticks of a silence.
        pub(crate) fn silence(&mut self, from_ms: i64, to_ms: i64) {
            let mut now = from_ms;
            while now <= to_ms {
                self.writes.extend(self.t.sweep(now));
                now += MIN;
            }
        }

        /// The flight rows written so far, as `(started, status, take-off, landed, origin, destination)`
        /// with times in seconds after `T0`.
        fn rows(&self) -> Vec<Seen> {
            let s = |ms: i64| (ms - T0) / 1000;
            self.flight_rows()
                .map(|r| {
                    (
                        s(r.started_ms),
                        r.status,
                        r.takeoff_ms.map(s),
                        r.landed_ms.map(s),
                        r.origin.clone(),
                        r.dest.clone(),
                    )
                })
                .collect()
        }

        pub(crate) fn flight_rows(&self) -> impl Iterator<Item = &FlightRow> {
            self.writes.iter().filter_map(|w| match w {
                Write::UpsertFlight { row, .. } => Some(&**row),
                _ => None,
            })
        }

        pub(crate) fn latest(&self) -> &Flight {
            self.t.flights.latest(ICAO).expect("a leg")
        }

        /// Taxis for a minute at `place`, one fix every 10 s, ending at `until_ms`.
        pub(crate) fn taxi(&mut self, place: (f64, f64), until_ms: i64) {
            for i in (0..=6).rev() {
                self.feed(fix(until_ms - i * 10_000, (place.0 + i as f64 * 0.0005, place.1), None, 15.0));
            }
        }

        /// Flies minutes `part` of a straight trip of `minutes` that left `from` at `start_ms`,
        /// one fix every 10 s: up at 2,000 ft a minute to 36,000 ft, and down again the same way.
        pub(crate) fn fly(
            &mut self,
            from: (f64, f64),
            to: (f64, f64),
            start_ms: i64,
            minutes: i64,
            part: std::ops::Range<i64>,
        ) {
            let gs = (distance_m(from.0, from.1, to.0, to.1) / 1_852.0 / (minutes as f64 / 60.0)) as f32;
            for step in part.start * 6..part.end * 6 {
                let k = step as f64 / (minutes * 6) as f64;
                let at = (from.0 + k * (to.0 - from.0), from.1 + k * (to.1 - from.1));
                let up = step.min(minutes * 6 - step) as i32 * 2_000 / 6;
                self.feed(fix(start_ms + step * 10_000, at, Some(up.clamp(300, 36_000)), gs));
            }
        }
    }

    fn name(s: &str) -> Option<String> {
        Some(s.to_string())
    }

    fn text(s: &str) -> Option<Text> {
        Some(Text::new(s))
    }

    #[test]
    fn a_departure_opens_a_leg_at_the_first_fix_in_the_air_and_writes_it_once() {
        let mut sim = Sim::new();
        sim.taxi(HEATHROW, T0);
        assert_eq!(sim.rows(), []);
        sim.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 1..40);
        // It starts on the last fix on the ground, and took off at the first in the air.
        assert_eq!(sim.rows(), [(0, 0, Some(60), None, name("EGLL"), None)]);
        let row = sim.flight_rows().next().unwrap().clone();
        assert_eq!((row.callsign, row.reg, row.type_code), (name("RYR922"), name("EI-DYX"), name("B738")));
        let f = sim.latest();
        assert_eq!((f.status, f.max_alt_ft, f.id()), (Status::Airborne, Some(36_000), format!("4ca6fb-{T0}")));
        let flown = distance_m(HEATHROW.0, HEATHROW.1, f.last_lat, f.last_lon) / 1000.0;
        assert!((f.distance_km() - flown).abs() < 2.0, "{} against {flown}", f.distance_km());
        assert_eq!(sim.t.flights.opened_today(T0 + 40 * MIN), 1);
        assert_eq!(sim.t.flights.opened_today(T0 + 40 * MIN + DAY_MS), 0);
    }

    #[test]
    fn a_landing_closes_the_leg_at_the_first_fix_on_the_ground() {
        let mut sim = Sim::new();
        sim.taxi(HEATHROW, T0);
        sim.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 1..TRIP_MIN);
        let down = T0 + TRIP_MIN * MIN;
        sim.feed(fix(down, BARCELONA, None, 120.0));
        sim.taxi(BARCELONA, down + 4 * MIN);
        let landed = (0, 1, Some(60), Some(TRIP_MIN * 60), name("EGLL"), name("LEBL"));
        assert_eq!(sim.rows(), [(0, 0, Some(60), None, name("EGLL"), None), landed.clone()]);
        let row = sim.flight_rows().last().unwrap();
        let direct = distance_m(HEATHROW.0, HEATHROW.1, BARCELONA.0, BARCELONA.1) / 1000.0;
        assert!((row.dist_km - direct).abs() < 3.0, "{} against {direct}", row.dist_km);
        assert_eq!(
            (row.max_alt_ft, row.last_ms, row.last_alt_ft, row.touch_and_goes),
            (Some(36_000), down, Some(0), 0)
        );
        // Parked for an hour, then the next leg leaves from where this one ended.
        sim.silence(down + 5 * MIN, down + 60 * MIN);
        sim.taxi(BARCELONA, down + 62 * MIN);
        sim.fly(BARCELONA, HEATHROW, down + 62 * MIN, TRIP_MIN, 1..3);
        let next = (TRIP_MIN + 62) * 60;
        assert_eq!(sim.rows()[2..], [(next, 0, Some(next + 60), None, name("LEBL"), None)]);
        // The leg before it is still held for the boards.
        assert_eq!(sim.t.flights.all().filter(|f| f.dest.is_some()).count(), 1);
        assert_eq!(sim.t.flights.opened_today(down + 70 * MIN), 2);
    }

    #[test]
    fn a_touch_and_go_keeps_the_leg_and_a_full_stop_ends_it() {
        let mut sim = Sim::new();
        let out = (HEATHROW.0, HEATHROW.1 + 0.08);
        sim.taxi(HEATHROW, T0);
        // Two circuits: off at 0:10, down at 6:00, off again at 6:20, down at 12:00.
        let circuit = |sim: &mut Sim, from_s: i64, to_s: i64| {
            for s in (from_s..to_s).step_by(10) {
                let k = ((s - from_s) as f64 / (to_s - from_s) as f64 - 0.5).abs() * 2.0;
                let at = (HEATHROW.0, out.1 + k * (HEATHROW.1 - out.1));
                sim.feed(fix(T0 + s * 1000, at, Some(1_000), 90.0));
            }
        };
        circuit(&mut sim, 10, 360);
        sim.feed(fix(T0 + 360_000, HEATHROW, None, 70.0));
        circuit(&mut sim, 380, 720);
        sim.feed(fix(T0 + 720_000, HEATHROW, None, 70.0));
        let egll = name("EGLL");
        assert_eq!(
            sim.rows(),
            [
                (0, 0, Some(10), None, egll.clone(), None),
                (0, 1, Some(10), Some(360), egll.clone(), egll.clone()),
                (0, 0, Some(10), None, egll.clone(), None),
                (0, 1, Some(10), Some(720), egll.clone(), egll.clone()),
            ]
        );
        assert_eq!(sim.flight_rows().map(|r| r.touch_and_goes).collect::<Vec<_>>(), [0, 0, 1, 1]);
        // On the ground for over two minutes, the next take-off is a new leg.
        sim.taxi(HEATHROW, T0 + 900_000);
        circuit(&mut sim, 910, 1_000);
        assert_eq!(sim.rows()[4..], [(900, 0, Some(910), None, egll.clone(), None)]);
        assert_eq!(sim.flight_rows().last().unwrap().touch_and_goes, 0);
    }

    #[test]
    fn a_ground_fix_right_after_lift_off_or_at_cruise_speed_does_not_end_the_leg() {
        let mut sim = Sim::new();
        sim.taxi(HEATHROW, T0);
        sim.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 1..2);
        // Another feed still has the aircraft on the runway half a minute after lift-off.
        sim.feed(fix(T0 + 2 * MIN - 5_000, (51.4, -0.44), None, 150.0));
        sim.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 2..30);
        // A bad air/ground bit in cruise.
        sim.feed(fix(T0 + 30 * MIN - 5_000, (46.0, 0.9), None, 440.0));
        sim.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 30..32);
        assert_eq!(sim.rows(), [(0, 0, Some(60), None, name("EGLL"), None)]);

        // First heard on short final and down 20 seconds later: that landing counts.
        let mut sim = Sim::new();
        sim.feed(fix(T0, (BARCELONA.0 + 0.01, BARCELONA.1), Some(300), 130.0));
        sim.feed(fix(T0 + 20_000, BARCELONA, None, 120.0));
        assert_eq!(sim.rows()[1..], [(0, 1, None, Some(20), None, name("LEBL"))]);
    }

    #[test]
    fn a_take_off_that_was_not_heard_names_the_airport_only_when_the_first_fix_is_low_by_it() {
        let first = |at: (f64, f64), alt_ft: i32, rate_fpm: Option<i16>| {
            let mut sim = Sim::new();
            let tele = Telemetry { baro_rate_fpm: rate_fpm, ..Telemetry::default() };
            let mut f = fix(T0, at, Some(alt_ft), 180.0);
            f.tele = tele;
            sim.feed(f);
            sim.rows()
        };
        // Climbing through 2,500 ft, 4 km from Heathrow: first seen there, take-off not observed.
        let by_heathrow = (HEATHROW.0 - 0.03, HEATHROW.1 + 0.02);
        assert_eq!(first(by_heathrow, 2_500, Some(1_800)), [(0, 0, None, None, name("EGLL"), None)]);
        // Descending there, it is arriving, and level or with no rate it may be passing. In
        // cruise over it, or low far from any airport, nothing says where it came from.
        assert_eq!(first(by_heathrow, 2_500, Some(-800)), [(0, 0, None, None, None, None)]);
        assert_eq!(first(by_heathrow, 2_500, Some(0)), [(0, 0, None, None, None, None)]);
        assert_eq!(first(by_heathrow, 2_500, None), [(0, 0, None, None, None, None)]);
        assert_eq!(first(by_heathrow, 36_000, None), [(0, 0, None, None, None, None)]);
        assert_eq!(first((45.0, -30.0), 2_500, Some(1_800)), [(0, 0, None, None, None, None)]);
    }

    #[test]
    fn an_aircraft_parked_and_silent_takes_off_from_where_it_stood() {
        let mut sim = Sim::new();
        sim.t.restore_open_stays(vec![StayRow {
            icao: i64::from(ICAO.0),
            started_ms: T0 - 300 * MIN,
            lat: BARCELONA.0,
            lon: BARCELONA.1,
            ground: 1,
            last_seen_ms: T0 - 200 * MIN,
            ended_ms: None,
            callsign: name("RYR921"),
            reg: name("EI-DYX"),
            type_code: name("B738"),
            category: name("A3"),
            expired: 0,
        }]);
        // Its transponder was off at the stand. It is first heard 25 km out at 9,000 ft.
        sim.feed(fix(T0, (BARCELONA.0 + 0.2, BARCELONA.1 + 0.1), Some(9_000), 280.0));
        assert_eq!(sim.rows(), [(0, 0, None, None, name("LEBL"), None)]);
        // Heard at the stand a minute before instead, the take-off counts as observed.
        let mut sim = Sim::new();
        sim.feed(fix(T0 - 9 * MIN, BARCELONA, None, 0.0));
        sim.feed(fix(T0, (BARCELONA.0 + 0.2, BARCELONA.1 + 0.1), Some(9_000), 280.0));
        assert_eq!(sim.rows(), [(-540, 0, Some(0), None, name("LEBL"), None)]);
    }

    #[test]
    fn a_leg_in_the_air_at_a_restart_goes_on_under_the_same_key() {
        let db = testing::open();
        let mut before = Sim::new();
        before.taxi(HEATHROW, T0);
        before.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 1..50);
        testing::apply(&db, &before.writes);

        // The restart, 3 minutes long. A second aircraft's leg in the air is never heard again.
        let mut other = before.flight_rows().next().unwrap().clone();
        other.icao = 0x400001;
        testing::apply(&db, &[Write::UpsertFlight { row: Box::new(other), renamed: false }]);
        let restart = T0 + 53 * MIN;
        let restore = |sim: &mut Sim, now: i64| {
            let rows = testing::flights(&db, store::RESTORE_FLIGHTS, &[&(now - RECENT_MS)]);
            let today: u32 =
                db.query_row(store::COUNT_FLIGHTS_SINCE, [now - now.rem_euclid(DAY_MS)], |r| r.get(0)).unwrap();
            sim.t.flights.restore(rows, today, now);
        };
        let mut after = Sim::new();
        restore(&mut after, restart);
        assert_eq!(after.t.flights.opened_today(restart), 2);
        assert_eq!(after.latest().status, Status::Airborne);
        after.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 53..TRIP_MIN);
        let down = T0 + TRIP_MIN * MIN;
        after.feed(fix(down, BARCELONA, None, 120.0));
        testing::apply(&db, &after.writes);

        let all = format!("SELECT {} FROM flights ORDER BY icao", store::FLIGHT_COLUMNS);
        let stored = testing::flights(&db, &all, &[]);
        // The other leg was given 30 minutes from the restart, not from its last row, and
        // then closed as lost where it was last heard.
        assert_eq!((stored[0].icao, stored[0].status, stored[0].last_ms), (0x400001, 2, T0 + MIN));
        assert!(after.writes.iter().any(|w| matches!(w, Write::UpsertFlight { row, .. } if row.icao == 0x400001)));
        let leg = &stored[1];
        assert_eq!((leg.started_ms, leg.takeoff_ms, leg.landed_ms), (T0, Some(T0 + MIN), Some(down)));
        assert_eq!((leg.status, leg.origin.as_deref(), leg.dest.as_deref()), (1, Some("EGLL"), Some("LEBL")));
        assert_eq!((leg.callsign.as_deref(), leg.max_alt_ft), (Some("RYR922"), Some(36_000)));
        // The part flown before the restart counts as the straight line from the take-off.
        let direct = distance_m(HEATHROW.0, HEATHROW.1, BARCELONA.0, BARCELONA.1) / 1000.0;
        assert!((leg.dist_km - direct).abs() < 3.0, "{} against {direct}", leg.dist_km);
        assert_eq!(after.flight_rows().filter(|r| r.icao == i64::from(ICAO.0)).count(), 1);

        // A second restart an hour later puts the landed leg back for the boards.
        let mut later = Sim::new();
        restore(&mut later, down + 60 * MIN);
        assert_eq!(later.latest().status, Status::Landed);
        assert_eq!(later.latest().row(), *leg);
        // And one a day later holds nothing.
        let mut next_day = Sim::new();
        restore(&mut next_day, down + DAY_MS);
        assert_eq!(next_day.t.flights.all().count(), 0);
    }

    #[test]
    fn a_leg_in_the_air_at_a_restart_goes_on_from_the_last_stored_point_of_its_track() {
        // G-JZHS on 27 December 2026 left Fuerteventura, was heard for 3 h 34 min, and the
        // backend restarted before it was heard on the ground at Leeds: its leg ended at its
        // first fix, a flight of 0 minutes. Here the restart is 53 minutes into the trip, and
        // the aircraft is next heard on the ground at Barcelona.
        let db = testing::open();
        let mut before = Sim::new();
        before.taxi(HEATHROW, T0);
        before.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 1..50);
        testing::apply(&db, &before.writes);
        let restart = T0 + 53 * MIN;
        let mut after = Sim::new();
        after.t.flights.restore(testing::flights(&db, store::RESTORE_FLIGHTS, &[&(restart - RECENT_MS)]), 0, restart);
        // The row of a leg in the air is as old as its take-off.
        assert_eq!(after.latest().last_ms, T0 + MIN);
        let heard = testing::last_heard(&db);
        assert_eq!(heard.len(), 1);
        let stored_to = heard[0].at_ms;
        assert!((T0 + 25 * MIN..T0 + 50 * MIN).contains(&stored_to), "{}", (stored_to - T0) / MIN);
        assert_eq!(after.t.flights.catch_up(&heard), 1);
        let f = after.latest();
        assert_eq!((f.status, f.last_ms, f.max_alt_ft), (Status::Airborne, stored_to, Some(36_000)));
        let so_far = distance_m(HEATHROW.0, HEATHROW.1, f.last_lat, f.last_lon) / 1000.0;
        assert!((f.distance_km() - so_far).abs() < 3.0, "{} against {so_far}", f.distance_km());
        // Asked again, nothing is newer.
        assert_eq!(after.t.flights.catch_up(&heard), 0);
        // Found on the ground at Barcelona without another fix in the air: the leg lasted
        // until its track's last point, and its distance is the whole way.
        let down = T0 + TRIP_MIN * MIN;
        after.feed(fix(down, BARCELONA, None, 12.0));
        let f = after.latest();
        assert_eq!(
            (f.status, f.dest, f.landed_ms, f.last_ms),
            (Status::Landed, airports::find("LEBL"), None, stored_to)
        );
        let direct = distance_m(HEATHROW.0, HEATHROW.1, BARCELONA.0, BARCELONA.1) / 1000.0;
        assert!((f.distance_km() - direct).abs() < 3.0, "{} against {direct}", f.distance_km());
        // A leg that has ended, and a point on the ground, are left alone.
        let ground = LastHeardRow { icao: i64::from(ICAO.0), at_ms: down + MIN, lat: 0.0, lon: 0.0, alt_ft: Some(0.0) };
        assert_eq!((after.t.flights.catch_up(&[ground]), after.latest().last_ms), (0, stored_to));
    }

    #[test]
    fn a_start_lands_a_stored_lost_leg_where_its_aircraft_next_left() {
        // Lost at 8,000 ft, 60 km south of Heathrow, and the next leg left Heathrow 2 hours on.
        let db = testing::open();
        let mut sim = Sim::new();
        sim.taxi(HEATHROW, T0);
        sim.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 1..5);
        let base = sim.flight_rows().next().unwrap().clone();
        let lost_at = T0 + 3 * 60 * MIN;
        let leg = |icao: i64, started_ms: i64, status: i64, origin: Option<&str>, alt: i64| FlightRow {
            icao,
            started_ms,
            status,
            origin: origin.map(str::to_string),
            dest: None,
            takeoff_ms: None,
            last_ms: if status == 2 { lost_at } else { started_ms + MIN },
            last_lat: HEATHROW.0 - 0.54,
            last_lon: HEATHROW.1,
            last_alt_ft: Some(alt),
            ..base.clone()
        };
        let next = lost_at + 2 * 60 * MIN;
        let rows = [
            // The one that landed there.
            leg(1, T0, 2, None, 8_000),
            leg(1, next, 0, Some("EGLL"), 3_000),
            // Its next leg left Barcelona: it did not come down by Heathrow.
            leg(2, T0, 2, None, 8_000),
            leg(2, next, 0, Some("LEBL"), 3_000),
            // Lost at cruise.
            leg(3, T0, 2, None, 36_000),
            leg(3, next, 0, Some("EGLL"), 3_000),
            // The next leg began 13 hours on.
            leg(4, T0, 2, None, 8_000),
            leg(4, lost_at + 13 * 60 * MIN, 0, Some("EGLL"), 3_000),
            // The next leg was first heard nowhere, and the one after it left Heathrow.
            leg(5, T0, 2, None, 8_000),
            leg(5, next, 1, None, 3_000),
            leg(5, next + 60 * MIN, 0, Some("EGLL"), 3_000),
            // No leg after it.
            leg(6, T0, 2, None, 8_000),
        ];
        let writes: Vec<Write> =
            rows.into_iter().map(|row| Write::UpsertFlight { row: Box::new(row), renamed: false }).collect();
        testing::apply(&db, &writes);
        assert_eq!(testing::land_where_left(&db), 1);
        let all = format!("SELECT {} FROM flights WHERE started_ms = {T0} ORDER BY icao", store::FLIGHT_COLUMNS);
        let stored = testing::flights(&db, &all, &[]);
        let said: Vec<(i64, Option<&str>)> = stored.iter().map(|r| (r.status, r.dest.as_deref())).collect();
        assert_eq!(said, [(5, Some("EGLL")), (2, None), (2, None), (2, None), (2, None), (2, None)]);
        // As the rule that runs on the legs in memory leaves one: landed, inferred, never heard to land.
        let f = Flight::from_row(stored[0].clone(), next).unwrap();
        assert_eq!(
            (f.status, f.inferred, f.dest, f.landed_ms, f.last_ms),
            (Status::Landed, Some(Inferred::Departure), airports::find("EGLL"), None, lost_at)
        );
        // A second start finds nothing left to do.
        assert_eq!(testing::land_where_left(&db), 0);
    }

    /// Stores `before`'s legs, and one of another aircraft that opened at `alive_ms`: the
    /// instance before the restart was still running then. Then restarts at `now`.
    fn restarted(before: &Sim, alive_ms: i64, now: i64) -> Sim {
        restarted_on(before, alive_ms, now, &[])
    }

    /// A stay of the aircraft as other code left it: `(since, where, on the ground, ended)`.
    type Stood = (i64, (f64, f64), bool, Option<i64>);

    /// `restarted`, on a database that also holds `stays`, as `Hub::new` starts on it: the
    /// legs go back, and those whose aircraft stood on the ground since are ended. The
    /// writes of that are `writes`.
    fn restarted_on(before: &Sim, alive_ms: i64, now: i64, stays: &[Stood]) -> Sim {
        let db = testing::open();
        for &(since_ms, at, ground, ended_ms) in stays {
            testing::stay(&db, i64::from(ICAO.0), since_ms, at, ground, ended_ms);
        }
        testing::apply(&db, &before.writes);
        let mut other = before.flight_rows().next().unwrap().clone();
        (other.icao, other.started_ms, other.last_ms) = (0x400001, alive_ms, alive_ms);
        testing::apply(&db, &[Write::UpsertFlight { row: Box::new(other), renamed: false }]);
        let rows = testing::flights(&db, store::RESTORE_FLIGHTS, &[&(now - RECENT_MS)]);
        let mut after = Sim::new();
        after.t.flights.restore(rows, 0, now);
        after.writes = after.t.land_parked(&testing::stands(&db, now - RECENT_MS));
        testing::apply(&db, &after.writes);
        assert_eq!(after.t.land_parked(&testing::stands(&db, now - RECENT_MS)), [], "asked again, it writes nothing");
        after
    }

    /// A fix of a hold 35 km north of Heathrow, flown at 250 kt round a circle 5 km across.
    fn holding(at_ms: i64) -> Report {
        let turn = (at_ms - T0) as f64 / 120_000.0 * std::f64::consts::TAU;
        let at = (HEATHROW.0 + 0.315 + 0.0225 * turn.sin(), HEATHROW.1 + 0.036 * turn.cos());
        fix(at_ms, at, Some(7_000), 250.0)
    }

    #[test]
    fn a_leg_holding_at_a_restart_goes_on_though_it_is_still_near_its_take_off() {
        let mut before = Sim::new();
        before.taxi(HEATHROW, T0);
        before.fly(HEATHROW, (HEATHROW.0 + 0.315, HEATHROW.1 + 0.036), T0, 5, 1..5);
        for s in (300..1_900).step_by(10) {
            before.feed(holding(T0 + s * 1000));
        }
        assert_eq!(before.rows().len(), 1);
        // Down for a minute, 32 minutes after the take-off its row was written at.
        let mut after = restarted(&before, T0 + 31 * MIN + 30_000, T0 + 32 * MIN);
        for s in (1_980..2_400).step_by(10) {
            after.feed(holding(T0 + s * 1000));
        }
        assert_eq!(after.rows(), []);
        let f = after.latest();
        assert_eq!((f.started_ms, f.takeoff_ms, f.status), (T0, Some(T0 + MIN), Status::Airborne));
        assert_eq!(f.origin.map(|a| a.get().ident), Some("EGLL"));

        // Down for 20 minutes instead, the hold cannot be told from a stop: as any silence.
        let mut after = restarted(&before, T0 + 31 * MIN + 30_000, T0 + 52 * MIN);
        after.feed(holding(T0 + 52 * MIN));
        assert_eq!(after.rows().len(), 2);
    }

    /// After a rollback and a second upgrade: the code in between keeps stays and no legs.
    #[test]
    fn a_leg_whose_aircraft_parked_under_other_code_ends_where_it_stands() {
        let mut before = Sim::new();
        before.taxi(HEATHROW, T0);
        before.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 1..60);
        let parked = T0 + (TRIP_MIN + 5) * MIN;
        let start = |stays: &[Stood]| restarted_on(&before, T0 + 59 * MIN, parked + 60 * MIN, stays);
        let after = start(&[(parked, BARCELONA, true, None)]);
        let row = after.flight_rows().last().unwrap();
        assert_eq!((row.status, row.dest.as_deref(), row.landed_ms), (1, Some("LEBL"), None));
        assert_eq!((row.started_ms, row.origin.as_deref(), row.last_ms), (T0, Some("EGLL"), T0 + MIN));
        let direct = distance_m(HEATHROW.0, HEATHROW.1, BARCELONA.0, BARCELONA.1) / 1000.0;
        assert!((row.dist_km - direct).abs() < 3.0, "{} against {direct}", row.dist_km);
        assert!(!after.latest().resumable);

        // A stay from before the leg's last fix says nothing about where the leg went, and
        // neither does one in the air.
        assert_eq!(start(&[(T0 - MIN, HEATHROW, true, Some(T0))]).writes, []);
        assert_eq!(start(&[(parked, BARCELONA, false, None)]).writes, []);
        assert_eq!(start(&[(T0 - MIN, HEATHROW, true, Some(T0))]).latest().status, Status::Airborne);
    }

    const KENNEDY: (f64, f64) = (40.6394, -73.7793);

    /// The other code ran for three days. Where the aircraft stands now is not where the leg
    /// it was flying at the rollback came down.
    #[test]
    fn a_leg_ends_at_the_first_place_its_aircraft_stood_and_only_soon_after() {
        let mut before = Sim::new();
        before.taxi(HEATHROW, T0);
        before.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 1..60);
        let (stopped, now) = (T0 + 59 * MIN, T0 + 3 * DAY_MS);
        let at_kennedy = (T0 + 2 * DAY_MS, KENNEDY, true, None);

        // It was seen to park at Barcelona, left, and stands at New York since the second day.
        let barcelona = T0 + (TRIP_MIN + 5) * MIN;
        let after =
            restarted_on(&before, stopped, now, &[(barcelona, BARCELONA, true, Some(barcelona + HOUR_MS)), at_kennedy]);
        let row = after.flight_rows().last().unwrap();
        assert_eq!((row.status, row.origin.as_deref(), row.dest.as_deref()), (1, Some("EGLL"), Some("LEBL")));

        // Nobody saw it at Barcelona. The stand at New York, two days on, ends nothing, and
        // neither does hearing it on the ground there: the leg was not seen to land.
        let mut after = restarted_on(&before, stopped, now, &[at_kennedy]);
        assert_eq!(after.writes, []);
        after.feed(fix(now + MIN, KENNEDY, None, 0.0));
        let rows: Vec<_> = after.flight_rows().map(|r| (r.status, r.dest.clone())).collect();
        assert_eq!(rows, [(2, None)]);
        after.feed(fix(now + 2 * MIN, KENNEDY, None, 0.0));
        assert_eq!(after.flight_rows().count(), 1);
        let routes = |sim: &Sim| sim.writes.iter().filter(|w| matches!(w, Write::UpsertRoute { .. })).count();
        assert_eq!(routes(&after), 0, "no route is learned from it");

        // A stand that began within 12 hours of the stop is where it came down.
        let soon = restarted_on(&before, stopped, now, &[(stopped + RECENT_MS, KENNEDY, true, None)]);
        assert_eq!(soon.flight_rows().last().unwrap().dest.as_deref(), Some("KJFK"));
        let late = restarted_on(&before, stopped, now, &[(stopped + RECENT_MS + MIN, KENNEDY, true, None)]);
        assert_eq!(late.writes, []);
    }

    #[test]
    fn a_leg_that_touches_down_during_a_restart_ends_at_its_first_fix_on_the_ground() {
        let mut before = Sim::new();
        before.taxi(HEATHROW, T0);
        before.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 1..TRIP_MIN - 1);
        let down = T0 + TRIP_MIN * MIN;
        let mut after = restarted(&before, down - 90_000, down - MIN);
        after.feed(fix(down, BARCELONA, None, 120.0));
        let row = after.flight_rows().last().unwrap();
        assert_eq!((row.status, row.dest.as_deref(), row.landed_ms), (1, Some("LEBL"), Some(down)));
        assert_eq!((row.last_ms, row.last_lat, row.last_alt_ft), (down, BARCELONA.0, Some(0)));

        // Not running for the two hours before, nobody heard the landing: the leg keeps
        // the last fix it was heard at.
        let mut after = restarted(&before, T0 + 2 * MIN, down - MIN);
        after.feed(fix(down, BARCELONA, None, 0.0));
        let row = after.flight_rows().last().unwrap();
        assert_eq!((row.status, row.dest.as_deref(), row.landed_ms), (1, Some("LEBL"), None));
        assert_eq!(row.last_ms, T0 + MIN);
    }

    #[test]
    fn feeds_that_disagree_about_a_callsign_rename_the_leg_at_most_every_10_minutes() {
        let mut sim = Sim::new();
        for step in 0..120 {
            let callsign = text(if step % 2 == 0 { "RYR922" } else { "RYR92X" });
            let at = (50.0 - step as f64 * 0.01, 0.0);
            sim.feed(Report { callsign, ..fix(T0 + step * 10_000, at, Some(30_000), 430.0) });
        }
        let renames = sim.writes.iter().filter(|w| matches!(w, Write::UpsertFlight { renamed: true, .. })).count();
        // 20 minutes: the first change at once, and one each 10 minutes after.
        assert_eq!((sim.flight_rows().count(), renames), (3, 2));

        // A correction soon after a first rename is still written, when its turn comes.
        let mut sim = Sim::new();
        let named = |s: i64, callsign: &str| Report {
            callsign: text(callsign),
            ..fix(T0 + s * 1000, (50.0 - s as f64 * 0.001, 0.0), Some(30_000), 430.0)
        };
        sim.feed(named(0, "RYR922"));
        sim.feed(named(10, "RYR92X"));
        for s in (20..=620).step_by(10) {
            sim.feed(named(s, "RYR92Y"));
        }
        let written: Vec<_> = sim.flight_rows().map(|r| (r.callsign.clone().unwrap(), r.last_ms - T0)).collect();
        assert_eq!(written, [("RYR922".into(), 0), ("RYR92X".into(), 10_000), ("RYR92Y".into(), 610_000)]);
    }

    #[test]
    fn a_leg_lost_in_a_coverage_gap_goes_on_when_the_aircraft_is_heard_flying_again() {
        let (shannon, gander) = ((52.702, -8.9248), (48.9369, -54.5681));
        let trip = 5 * 60;
        let mut sim = Sim::new();
        sim.taxi(shannon, T0);
        sim.fly(shannon, gander, T0, trip, 1..40);
        // Three hours over the ocean: lost after 30 minutes, the aircraft dropped.
        sim.silence(T0 + 40 * MIN, T0 + 220 * MIN);
        assert!(sim.t.craft(ICAO).is_none());
        let silent_from = 40 * 60 - 10;
        assert_eq!(sim.rows()[1..], [(0, 2, Some(60), None, name("EINN"), None)]);
        assert_eq!(sim.flight_rows().last().unwrap().last_ms, T0 + silent_from * 1000);
        sim.fly(shannon, gander, T0, trip, 220..trip);
        sim.feed(fix(T0 + trip * MIN, gander, None, 110.0));
        assert_eq!(
            sim.rows()[2..],
            [(0, 0, Some(60), None, name("EINN"), None), (0, 1, Some(60), Some(trip * 60), name("EINN"), name("CYQX"))]
        );
        let direct = distance_m(shannon.0, shannon.1, gander.0, gander.1) / 1000.0;
        let flown = sim.flight_rows().last().unwrap().dist_km;
        assert!((flown - direct).abs() < 5.0, "{flown} against {direct}");
        assert_eq!(sim.t.flights.opened_today(T0 + trip * MIN), 1);
    }

    #[test]
    fn a_short_gap_changes_nothing_and_a_gap_it_did_not_fly_ends_the_leg() {
        let mut sim = Sim::new();
        sim.taxi(HEATHROW, T0);
        // 12 minutes unheard in cruise, at its usual speed: the same leg, and no write.
        sim.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 1..40);
        sim.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 52..60);
        assert_eq!(sim.rows().len(), 1);
        // Then 25 minutes in which it moved 30 km: it came down somewhere unheard, away from
        // any airport of the table, and is flying again.
        let f = sim.latest().clone();
        let again = T0 + 85 * MIN;
        sim.feed(fix(again, (f.last_lat - 0.27, f.last_lon), Some(20_000), 300.0));
        assert_eq!(
            sim.rows()[1..],
            [(0, 1, Some(60), None, name("EGLL"), None), ((again - T0) / 1000, 0, None, None, None, None)]
        );
        assert_eq!(sim.flight_rows().nth(1).unwrap().last_ms, f.last_ms);
    }

    #[test]
    fn a_leg_last_heard_low_by_an_airport_counts_as_landed_there() {
        let mut sim = Sim::new();
        sim.taxi(HEATHROW, T0);
        sim.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 1..TRIP_MIN - 1);
        // Barcelona is not heard below 4,000 ft here: the last fix is 2 minutes from touchdown,
        // slowed to an approach.
        let f = sim.latest().clone();
        let at = (f.last_lat + 0.1 * (BARCELONA.0 - f.last_lat), f.last_lon + 0.1 * (BARCELONA.1 - f.last_lon));
        sim.feed(fix(f.last_ms + 10_000, at, f.last_alt_ft.map(|a| a - 300), 150.0));
        let last = sim.latest().clone();
        assert!(last.last_alt_ft.unwrap() <= 4_000 && last.vert_fpm.unwrap() < -1_000, "{last:?}");
        assert_eq!(last.approach(), airports::find("LEBL").map(Stop::Airport));
        sim.silence(last.last_ms, last.last_ms + 31 * MIN);
        // Landed, inferred from the approach: status 3.
        assert_eq!(sim.rows()[1..], [(0, 3, Some(60), None, name("EGLL"), name("LEBL"))]);
        assert_eq!(sim.latest().inferred, Some(Inferred::Approach));
        // Heard flying on 40 minutes later and 400 km away, it had not landed.
        let on = last.last_ms + 40 * MIN;
        sim.feed(fix(on, (last.last_lat - 3.6, last.last_lon), Some(9_000), 330.0));
        assert_eq!(sim.rows()[2..], [(0, 0, Some(60), None, name("EGLL"), None)]);

        // Climbing out through 3,000 ft and then lost is not a landing.
        let mut sim = Sim::new();
        sim.taxi(HEATHROW, T0);
        sim.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 1..2);
        sim.silence(T0 + 2 * MIN, T0 + 33 * MIN);
        assert_eq!(sim.rows()[1..], [(0, 2, Some(60), None, name("EGLL"), None)]);
        // Heard at a stand in Barcelona two hours on, it landed there unobserved.
        sim.feed(fix(T0 + 130 * MIN, BARCELONA, None, 0.0));
        assert_eq!(sim.rows()[2..], [(0, 1, Some(60), None, name("EGLL"), name("LEBL"))]);
        assert_eq!(sim.flight_rows().last().unwrap().last_ms, T0 + 2 * MIN - 10_000);
    }

    #[test]
    fn a_landing_that_was_not_heard_counts_the_way_there_once() {
        let direct = distance_m(HEATHROW.0, HEATHROW.1, BARCELONA.0, BARCELONA.1) / 1000.0;
        // Lost two minutes after take-off, and heard at a stand in Barcelona two hours on.
        let mut sim = Sim::new();
        sim.taxi(HEATHROW, T0);
        sim.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 1..2);
        sim.silence(T0 + 2 * MIN, T0 + 33 * MIN);
        sim.feed(fix(T0 + 130 * MIN, BARCELONA, None, 0.0));
        let row = sim.flight_rows().last().unwrap();
        assert_eq!((row.status, row.landed_ms, row.last_ms), (1, None, T0 + 2 * MIN - 10_000));
        assert!((row.dist_km - direct).abs() < 3.0, "{} against {direct}", row.dist_km);
        assert!((sim.latest().distance_km() - row.dist_km).abs() < 0.05, "memory and the row agree");

        // Still in the air when last heard, 12 minutes before it is found on the ground.
        let mut sim = Sim::new();
        sim.taxi(HEATHROW, T0);
        sim.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 1..TRIP_MIN - 12);
        sim.feed(fix(T0 + TRIP_MIN * MIN, BARCELONA, None, 0.0));
        let row = sim.flight_rows().last().unwrap();
        assert_eq!((row.status, row.landed_ms), (1, None));
        assert!((row.dist_km - direct).abs() < 3.0, "{} against {direct}", row.dist_km);
    }

    #[test]
    fn a_new_callsign_in_flight_is_written_once_and_vehicles_fly_no_legs() {
        let mut sim = Sim::new();
        sim.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 10..12);
        let mid = T0 + 12 * MIN;
        sim.feed(Report { callsign: text("RYR9ZZ"), ..fix(mid, (50.5, -0.2), Some(24_000), 430.0) });
        sim.feed(Report { callsign: None, ..fix(mid + 10_000, (50.49, -0.2), Some(24_300), 430.0) });
        let renames: Vec<(Option<&str>, bool)> = sim
            .writes
            .iter()
            .filter_map(|w| match w {
                Write::UpsertFlight { row, renamed } => Some((row.callsign.as_deref(), *renamed)),
                _ => None,
            })
            .collect();
        assert_eq!(renames, [(Some("RYR922"), false), (Some("RYR9ZZ"), true)]);

        let mut sim = Sim::new();
        let van = |at_ms: i64, alt_ft| Report { type_code: text("GND"), ..fix(at_ms, HEATHROW, alt_ft, 40.0) };
        sim.feed(van(T0, None));
        sim.feed(van(T0 + 10_000, Some(100)));
        // An aircraft that reports itself airborne while it taxis opens no leg either.
        let mut taxiing = fix(T0 + 20_000, HEATHROW, Some(100), 12.0);
        taxiing.icao = Icao(0x400002);
        sim.feed(taxiing);
        assert_eq!(sim.rows(), []);
    }

    const DAY: i64 = DAY_MS;
    const GIRONA: (f64, f64) = (41.901, 2.7605);
    /// No airline has this code, so no published route gets in the way of what is learned.
    const UNLISTED: &str = "ZZT123";

    impl Sim {
        /// One whole flight from Heathrow to `to`, taking off a minute after `start_ms`.
        fn trip(&mut self, start_ms: i64, to: (f64, f64)) {
            self.hop(start_ms, HEATHROW, to, TRIP_MIN);
        }

        /// One whole flight of `minutes`, taking off a minute after `start_ms`.
        pub(crate) fn hop(&mut self, start_ms: i64, from: (f64, f64), to: (f64, f64), minutes: i64) {
            self.taxi(from, start_ms);
            self.fly(from, to, start_ms, minutes, 1..minutes);
            self.feed(fix(start_ms + minutes * MIN, to, None, 120.0));
        }

        /// The predicted destination now, as `(ident, basis, confidence in percent, observations)`.
        fn predicted(&self, now_ms: i64) -> Option<(&'static str, &'static str, Option<u32>, u16)> {
            let p = self.latest().prediction(now_ms)?;
            let percent = p.confidence.map(|c| (c * 100.0).round() as u32);
            Some((p.dest.get().ident, p.basis.name(), percent, p.observations))
        }

        fn route_rows(&self) -> Vec<(&str, &str, &str, i64)> {
            let rows = self.writes.iter().filter_map(|w| match w {
                Write::UpsertRoute { row } => Some((&*row.callsign, &*row.origin, &*row.dest, row.seen)),
                _ => None,
            });
            rows.collect()
        }
    }

    #[test]
    fn a_flight_number_flown_once_is_predicted_the_next_time() {
        let mut sim = Sim::named(UNLISTED);
        for day in 0..2 {
            sim.taxi(HEATHROW, T0 + day * DAY);
            sim.fly(HEATHROW, BARCELONA, T0 + day * DAY, TRIP_MIN, 1..60);
            // Nothing is said on the first day. On the second, where it went on the first.
            let want = [None, Some(("LEBL", "learned", Some(67), 1))][day as usize];
            assert_eq!(sim.predicted(T0 + day * DAY + 60 * MIN), want, "day {day}");
            sim.fly(HEATHROW, BARCELONA, T0 + day * DAY, TRIP_MIN, 60..TRIP_MIN);
            sim.feed(fix(T0 + day * DAY + TRIP_MIN * MIN, BARCELONA, None, 120.0));
        }
        // One row a leg that landed, and nothing else was written for the routes.
        assert_eq!(sim.route_rows(), [(UNLISTED, "EGLL", "LEBL", 1), (UNLISTED, "EGLL", "LEBL", 2)]);
        assert_eq!(sim.writes.iter().filter(|w| matches!(w, Write::DeleteRoute { .. })).count(), 0);
        let learned = sim.t.flights.routes.all()[0];
        assert_eq!((learned.typical_duration_s(), learned.typical_departure_min()), (Some(7_440), 481));

        let third = T0 + 2 * DAY;
        sim.taxi(HEATHROW, third);
        sim.fly(HEATHROW, BARCELONA, third, TRIP_MIN, 1..2);
        // From its first fix in the air, and the leg's own destination is still unknown.
        assert_eq!(sim.predicted(third + 2 * MIN), Some(("LEBL", "learned", Some(75), 2)));
        assert_eq!(sim.latest().dest, None);
        let direct = great_circle_m(HEATHROW.0, HEATHROW.1, BARCELONA.0, BARCELONA.1) / 1000.0;
        let mut left = direct;
        for minute in [30, 60, 90, 120] {
            sim.fly(HEATHROW, BARCELONA, third, TRIP_MIN, minute - 28..minute);
            let now = third + minute * MIN;
            let p = sim.latest().prediction(now).unwrap();
            assert!(p.remaining_km < left, "{} km left at minute {minute}, {left} before", p.remaining_km);
            left = p.remaining_km;
            // It lands at minute 125, and keeps its cruise speed to the runway as no aircraft
            // does, so the estimate is late by the allowance for the descent and the approach:
            // 12.5 minutes from 36,000 ft, and less as it comes down. Whole minutes.
            let late = (p.eta_ms.unwrap() - third) / MIN - TRIP_MIN;
            assert!((0..=13).contains(&late), "at minute {minute} the ETA is {late} minutes after the landing");
            assert_eq!(p.eta_ms.unwrap() % MIN, 0);
        }
        assert!((left - direct * 5.0 / 125.0).abs() < 3.0, "{left} km left 5 minutes out");
        sim.fly(HEATHROW, BARCELONA, third, TRIP_MIN, 120..TRIP_MIN);
        sim.feed(fix(third + TRIP_MIN * MIN, BARCELONA, None, 120.0));
        // Landed: the destination is observed, and the prediction is gone.
        assert_eq!(
            (sim.latest().dest.map(|a| a.get().ident), sim.predicted(third + TRIP_MIN * MIN)),
            (Some("LEBL"), None)
        );
        let score = sim.t.flights.score(Basis::Learned);
        assert_eq!((score.right, score.wrong, score.dropped), (2, 0, 0), "the second day and the third");
        assert_eq!(sim.route_rows().last(), Some(&(UNLISTED, "EGLL", "LEBL", 3)));
    }

    #[test]
    fn a_prediction_is_dropped_when_the_aircraft_flies_away_from_it() {
        let mut sim = Sim::named(UNLISTED);
        sim.trip(T0, BARCELONA);
        sim.trip(T0 + DAY, BARCELONA);
        let third = T0 + 2 * DAY;
        sim.taxi(HEATHROW, third);
        sim.fly(HEATHROW, BARCELONA, third, TRIP_MIN, 1..60);
        assert_eq!(sim.predicted(third + 60 * MIN), Some(("LEBL", "learned", Some(75), 2)));
        // It turns back for Paris at 14 km a minute. 5 minutes on it is under 80 km farther
        // from Barcelona, which a hold or a long downwind could be. 8 minutes on it is over
        // 80 km farther, and Barcelona is dropped.
        let turned = sim.latest().clone();
        let paris = (49.0097, 2.5479);
        let back = |sim: &mut Sim, minute: i64| {
            let k = minute as f64 / 22.0;
            let at =
                (turned.last_lat + k * (paris.0 - turned.last_lat), turned.last_lon + k * (paris.1 - turned.last_lon));
            sim.feed(fix(third + (60 + minute) * MIN, at, Some(30_000), 420.0));
        };
        (1..=5).for_each(|m| back(&mut sim, m));
        assert_eq!(sim.predicted(third + 65 * MIN).map(|p| p.0), Some("LEBL"));
        (6..=8).for_each(|m| back(&mut sim, m));
        assert_eq!(sim.predicted(third + 68 * MIN), None);
        // Turning for Barcelona again does not bring it back: the leg has shown it may go anywhere.
        sim.feed(fix(third + 70 * MIN, (turned.last_lat, turned.last_lon), Some(30_000), 420.0));
        assert_eq!(sim.predicted(third + 70 * MIN), None);
        (19..=21).for_each(|m| back(&mut sim, m));
        sim.feed(fix(third + 100 * MIN, paris, None, 120.0));
        let score = sim.t.flights.score(Basis::Learned);
        assert_eq!((score.right, score.wrong, score.dropped), (1, 0, 1), "the second day's was right");
        assert_eq!(sim.route_rows().last(), Some(&(UNLISTED, "EGLL", "LFPG", 1)));

        // The next day nothing is said, since its latest flight went elsewhere. That one
        // lands at Barcelona, and the day after it is predicted again.
        sim.taxi(HEATHROW, third + DAY);
        sim.fly(HEATHROW, BARCELONA, third + DAY, TRIP_MIN, 1..TRIP_MIN);
        assert_eq!(sim.predicted(third + DAY + 100 * MIN), None);
        sim.feed(fix(third + DAY + TRIP_MIN * MIN, BARCELONA, None, 120.0));
        sim.taxi(HEATHROW, third + 2 * DAY);
        sim.fly(HEATHROW, BARCELONA, third + 2 * DAY, TRIP_MIN, 1..30);
        // Three of its four legs from Heathrow, the one to Paris among the newest.
        assert_eq!(sim.predicted(third + 2 * DAY + 30 * MIN), Some(("LEBL", "learned", Some(66), 3)));
    }

    /// Two feeds that name the aircraft differently change its callsign at every fix.
    #[test]
    fn a_dropped_prediction_stays_dropped_through_changes_of_callsign() {
        let mut sim = Sim::named(UNLISTED);
        sim.trip(T0, BARCELONA);
        sim.trip(T0 + DAY, BARCELONA);
        let third = T0 + 2 * DAY;
        sim.taxi(HEATHROW, third);
        sim.fly(HEATHROW, BARCELONA, third, TRIP_MIN, 1..60);
        let turned = sim.latest().clone();
        let paris = (49.0097, 2.5479);
        // Back for Paris, under the other callsign on every odd minute.
        let mut said = Vec::new();
        for minute in 1..=21 {
            let k = minute as f64 / 22.0;
            let at =
                (turned.last_lat + k * (paris.0 - turned.last_lat), turned.last_lon + k * (paris.1 - turned.last_lon));
            sim.callsign = Some(if minute % 2 == 1 { "ZZT999" } else { UNLISTED });
            sim.feed(fix(third + (60 + minute) * MIN, at, Some(30_000), 420.0));
            said.push(sim.predicted(third + (60 + minute) * MIN).map(|p| p.0));
        }
        // Under its own callsign it is still expected at Barcelona while it is under 80 km
        // farther from it than it was, and never after: not at Paris, 300 km farther.
        assert_eq!(said[..4], [None, Some("LEBL"), None, Some("LEBL")]);
        assert_eq!(said[7..], [None; 14]);
        assert_eq!(sim.t.flights.score(Basis::Learned).dropped, 1);
    }

    /// The climb is flown at half the cruise speed. The way left at that speed is hours
    /// more than the flight takes.
    #[test]
    fn the_eta_in_the_climb_follows_what_the_route_usually_takes() {
        let mut sim = Sim::named(UNLISTED);
        let minutes = 459;
        sim.hop(T0, HEATHROW, KENNEDY, minutes);
        sim.hop(T0 + DAY, HEATHROW, KENNEDY, minutes);
        let third = T0 + 2 * DAY;
        sim.taxi(HEATHROW, third);
        sim.feed(fix(third + MIN, (HEATHROW.0, HEATHROW.1 - 0.03), Some(1_500), 160.0));
        sim.feed(fix(third + 3 * MIN, (HEATHROW.0, HEATHROW.1 - 0.2), Some(5_000), 220.0));
        let p = sim.latest().prediction(third + 3 * MIN).unwrap();
        assert_eq!((p.dest.get().ident, p.basis), ("KJFK", Basis::Learned));
        assert!((5_500.0..5_560.0).contains(&p.remaining_km), "{} km left", p.remaining_km);
        // It took off at minute 1 and the route takes 458 minutes.
        let after_takeoff = (p.eta_ms.unwrap() - (third + MIN)) / MIN;
        assert!((after_takeoff - 458).abs() <= 10, "expected to land {after_takeoff} minutes after take-off");
        // Low and slow 194 km out, the way left is not an hour long: 16 minutes at the route's
        // usual speed and 9 for the approach, where 220 kt all the way would take 28.
        sim.fly(HEATHROW, KENNEDY, third, minutes, 4..445);
        let (lat, lon) = (sim.latest().last_lat, sim.latest().last_lon);
        sim.feed(fix(third + 446 * MIN, (lat, lon), Some(7_000), 220.0));
        let p = sim.latest().prediction(third + 446 * MIN).unwrap();
        let left = (p.eta_ms.unwrap() - (third + 446 * MIN)) / MIN;
        assert!(p.remaining_km > 150.0 && (20..=28).contains(&left), "{} km and {left} minutes left", p.remaining_km);
    }

    #[test]
    fn a_callsign_flown_on_another_route_is_not_predicted_on_the_old_one_for_long() {
        let mut sim = Sim::named(UNLISTED);
        for day in 0..3 {
            sim.trip(T0 + day * DAY, BARCELONA);
        }
        // The number now flies to Girona, 80 km short of Barcelona. The first such flight is
        // predicted to Barcelona, and is never far enough from it to be dropped.
        sim.taxi(HEATHROW, T0 + 3 * DAY);
        sim.fly(HEATHROW, GIRONA, T0 + 3 * DAY, TRIP_MIN, 1..TRIP_MIN);
        assert_eq!(sim.predicted(T0 + 3 * DAY + 124 * MIN).map(|p| p.0), Some("LEBL"));
        sim.feed(fix(T0 + 3 * DAY + TRIP_MIN * MIN, GIRONA, None, 120.0));
        assert_eq!(sim.t.flights.score(Basis::Learned).wrong, 1);
        let mut said = Vec::new();
        for day in 4..8 {
            sim.taxi(HEATHROW, T0 + day * DAY);
            sim.fly(HEATHROW, GIRONA, T0 + day * DAY, TRIP_MIN, 1..TRIP_MIN);
            said.push(sim.predicted(T0 + day * DAY + 60 * MIN).map(|p| (p.0, p.2.unwrap())));
            sim.feed(fix(T0 + day * DAY + TRIP_MIN * MIN, GIRONA, None, 120.0));
        }
        // Nothing is said while the two routes are in doubt, then Girona, a little surer each
        // day: its share of the weight is 57% and then 65%, of 7 and then 8 legs.
        assert_eq!(said, [None, None, Some(("LEGE", 56)), Some(("LEGE", 62))]);
    }

    /// A flight number VRS publishes from Heathrow to Kennedy.
    const PUBLISHED: &str = "BAW117";

    /// `(checkpoint, source, bucket, legs, right, with an arrival time)` of every tally.
    fn tallies(sim: &Sim) -> Vec<(&'static str, &'static str, String, u32, u32, u32)> {
        let row = |e: crate::score::Entry| {
            let bucket = score::bucket_name(e.source, e.bucket);
            (e.checkpoint.name(), e.source.name(), bucket, e.tally.n, e.tally.right, e.tally.eta_n)
        };
        sim.t.flights.accuracy.entries().map(row).collect()
    }

    #[test]
    fn a_landing_is_scored_once_it_is_too_old_to_be_a_touch_and_go_and_survives_a_restart() {
        let db = testing::open();
        let mut sim = Sim::named(PUBLISHED);
        sim.hop(T0, HEATHROW, KENNEDY, 460);
        let down = T0 + 460 * MIN;
        assert_eq!(tallies(&sim), [], "it may still fly on");
        sim.silence(down + TOUCH_AND_GO_MS + MIN, down + TOUCH_AND_GO_MS + MIN);
        let unseen = || "unseen".to_string();
        assert_eq!(
            tallies(&sim),
            [("first", "standing", unseen(), 1, 1, 1), ("half_hour", "standing", unseen(), 1, 1, 1)]
        );
        sim.silence(down + 10 * MIN, down + 20 * MIN);
        assert_eq!(tallies(&sim).len(), 2, "scored once");
        let scores = sim.writes.iter().filter(|w| matches!(w, Write::UpsertScore { .. })).count();
        assert_eq!(scores, 2, "and written once");

        // A flight to Barcelona under the same number: New York was said first and taken
        // away as the aircraft flew south, so nothing stood half an hour before the landing.
        sim.hop(T0 + DAY, HEATHROW, BARCELONA, TRIP_MIN);
        sim.silence(T0 + DAY + (TRIP_MIN + 5) * MIN, T0 + DAY + (TRIP_MIN + 5) * MIN);
        let first = sim.t.flights.accuracy.total(T0 + DAY - T0.rem_euclid(DAY), |e| e.checkpoint == Checkpoint::First);
        assert_eq!((first.n, first.right), (1, 0));
        assert_eq!(sim.t.flights.accuracy.total(0, |e| e.checkpoint == Checkpoint::HalfHour).n, 1);
        let misses: Vec<_> = sim.t.flights.accuracy.misses().cloned().collect();
        assert_eq!(misses.len(), 1);
        assert_eq!(
            (misses[0].predicted.as_str(), misses[0].actual.as_deref(), misses[0].origin.as_deref()),
            ("KJFK", Some("LEBL"), Some("EGLL"))
        );
        assert_eq!((misses[0].callsign.as_deref(), misses[0].checkpoint.as_str()), (Some(PUBLISHED), "first"));

        // What a start reads is what memory held.
        testing::apply(&db, &sim.writes);
        let now = T0 + 2 * DAY;
        let mut back = Scores::default();
        back.restore(&testing::scores(&db, now - score::RETAIN_MS), testing::misses(&db, score::MISSES_MAX), now);
        assert_eq!(back.entries().collect::<Vec<_>>(), sim.t.flights.accuracy.entries().collect::<Vec<_>>());
        assert_eq!(back.misses().cloned().collect::<Vec<_>>(), misses);
        // The daily purge takes the days older than they are kept and the misses before the bound.
        assert_eq!(db.execute(store::PURGE_SCORES, [T0 - DAY]).unwrap(), 0);
        assert_eq!(db.execute(store::PURGE_MISSES, [misses[0].landed_ms]).unwrap(), 0);
        assert_eq!(db.execute(store::PURGE_MISSES, [misses[0].landed_ms + 1]).unwrap(), 1);
        assert_eq!(db.execute(store::PURGE_SCORES, [T0]).unwrap(), 2, "the first day's two tallies");
    }

    #[test]
    fn a_touch_and_go_is_not_scored_and_a_leg_never_predicted_counts_as_such() {
        let mut sim = Sim::named(PUBLISHED);
        sim.taxi(HEATHROW, T0);
        sim.fly(HEATHROW, KENNEDY, T0, 460, 1..30);
        // Wheels on the runway for a moment, by a bad bit or a go-around, and on it flies.
        let at = (
            HEATHROW.0 + 29.0 / 460.0 * (KENNEDY.0 - HEATHROW.0),
            HEATHROW.1 + 29.0 / 460.0 * (KENNEDY.1 - HEATHROW.1),
        );
        sim.feed(fix(T0 + 30 * MIN, at, None, 150.0));
        sim.fly(HEATHROW, KENNEDY, T0, 460, 31..460);
        assert_eq!(tallies(&sim), []);
        sim.feed(fix(T0 + 460 * MIN, KENNEDY, None, 120.0));
        sim.taxi(KENNEDY, T0 + 465 * MIN);
        assert_eq!(
            tallies(&sim).iter().map(|t| (t.0, t.3, t.4)).collect::<Vec<_>>(),
            [("first", 1, 1), ("half_hour", 1, 1)]
        );

        // An airline's flight that nothing predicts, and a private one, which is not counted.
        let mut sim = Sim::named(UNLISTED);
        sim.trip(T0, BARCELONA);
        sim.silence(T0 + (TRIP_MIN + 5) * MIN, T0 + (TRIP_MIN + 5) * MIN);
        assert_eq!(tallies(&sim), [("first", "none", "none".to_string(), 1, 0, 0)]);
        let mut sim = Sim::named("GABCD");
        sim.trip(T0, BARCELONA);
        sim.silence(T0 + (TRIP_MIN + 5) * MIN, T0 + (TRIP_MIN + 5) * MIN);
        assert_eq!(tallies(&sim), []);
    }

    #[test]
    fn a_learned_route_is_stored_and_predicts_again_after_a_restart() {
        let db = testing::open();
        let mut before = Sim::named(UNLISTED);
        before.trip(T0, BARCELONA);
        before.trip(T0 + DAY, BARCELONA);
        // The third flight is in the air when the backend stops.
        let third = T0 + 2 * DAY;
        before.taxi(HEATHROW, third);
        before.fly(HEATHROW, BARCELONA, third, TRIP_MIN, 1..50);
        testing::apply(&db, &before.writes);
        let stored: i64 = db.query_row("SELECT seen FROM routes", [], |r| r.get(0)).unwrap();
        assert_eq!(stored, 2, "one row for the route, written twice");

        let start = |now: i64| {
            let mut sim = Sim::named(UNLISTED);
            sim.t.flights.routes.restore(&testing::routes(&db, now - crate::routes::EXPIRE_MS), now);
            sim.t.flights.restore(testing::flights(&db, store::RESTORE_FLIGHTS, &[&(now - RECENT_MS)]), 0, now);
            sim
        };
        let mut after = start(third + 52 * MIN);
        assert_eq!(after.t.flights.routes.all(), before.t.flights.routes.all());
        // Its last fix is the take-off's until it is heard again, so nothing is said yet.
        assert_eq!(after.predicted(third + 52 * MIN), None);
        after.fly(HEATHROW, BARCELONA, third, TRIP_MIN, 53..54);
        let p = after.latest().prediction(third + 54 * MIN).unwrap();
        assert_eq!((p.dest.get().ident, p.basis, p.observations), ("LEBL", Basis::Learned, 2));
        let direct = great_circle_m(HEATHROW.0, HEATHROW.1, BARCELONA.0, BARCELONA.1) / 1000.0;
        assert!((p.remaining_km - direct * 71.0 / 125.0).abs() < 5.0, "{} km left", p.remaining_km);
        after.fly(HEATHROW, BARCELONA, third, TRIP_MIN, 54..TRIP_MIN);
        after.feed(fix(third + TRIP_MIN * MIN, BARCELONA, None, 120.0));
        testing::apply(&db, &after.writes);
        assert_eq!(after.route_rows(), [(UNLISTED, "EGLL", "LEBL", 3)]);

        // A start 31 days after its last flight reads nothing, and the daily purge deletes the row.
        let last = third + MIN;
        assert_eq!(start(last + crate::routes::EXPIRE_MS).t.flights.routes.len(), 1);
        assert_eq!(start(last + crate::routes::EXPIRE_MS + MIN).t.flights.routes.len(), 0);
        assert_eq!(db.execute(store::PURGE_ROUTES, [last - 1]).unwrap(), 0);
        assert_eq!(db.execute(store::PURGE_ROUTES, [last + MIN]).unwrap(), 1);
    }

    #[test]
    fn a_landing_followed_by_a_touch_and_go_is_not_a_route() {
        let mut sim = Sim::named(UNLISTED);
        sim.trip(T0, BARCELONA);
        assert_eq!(sim.route_rows(), [(UNLISTED, "EGLL", "LEBL", 1)]);
        // Off again 40 seconds later: the leg goes on, and what it taught is taken back.
        sim.feed(fix(T0 + TRIP_MIN * MIN + 40_000, (BARCELONA.0 - 0.02, BARCELONA.1), Some(600), 140.0));
        let gone = Write::DeleteRoute { callsign: UNLISTED.into(), origin: "EGLL".into(), dest: "LEBL".into() };
        assert_eq!(sim.writes.iter().filter(|w| **w == gone).count(), 1);
        assert!(sim.t.flights.routes.is_empty());
        // It lands at Girona, and that is the route.
        sim.feed(fix(T0 + TRIP_MIN * MIN + 15 * MIN, GIRONA, None, 100.0));
        assert_eq!(sim.route_rows().last(), Some(&(UNLISTED, "EGLL", "LEGE", 1)));
        assert_eq!(sim.t.flights.routes.len(), 1);
        // Storage ends with what memory holds.
        let db = testing::open();
        testing::apply(&db, &sim.writes);
        let stored = testing::routes(&db, 0);
        assert_eq!(stored.iter().map(|r| (&*r.dest, r.seen)).collect::<Vec<_>>(), [("LEGE", 1)]);

        // A registration flown as a callsign, and a flight back to where it left, teach nothing.
        let mut sim = Sim::named("GABCD");
        sim.trip(T0, BARCELONA);
        sim.callsign = Some(UNLISTED);
        sim.trip(T0 + DAY, HEATHROW);
        assert_eq!(sim.route_rows(), []);
    }

    #[test]
    fn a_published_route_predicts_until_this_backend_has_seen_the_flight_go_elsewhere() {
        // AAE127 is Liège to Hong Kong in VRS standing data, and nobody here has seen it fly.
        let at = |code: &str| airports::find(code).map(|a| (a.get().lat, a.get().lon)).unwrap();
        let (liege, hong_kong, minutes) = (at("EBLG"), at("VHHH"), 11 * 60);
        let mut sim = Sim::named("AAE127");
        sim.taxi(liege, T0);
        sim.fly(liege, hong_kong, T0, minutes, 1..4);
        // Climbing through 8,000 ft at a speed it will not keep, with no usual time for the
        // route: where it is going is said, and when it gets there is not.
        let climbing = sim.latest().prediction(T0 + 4 * MIN).unwrap();
        assert_eq!((climbing.dest.get().ident, climbing.eta_ms), ("VHHH", None));
        sim.fly(liege, hong_kong, T0, minutes, 4..30);
        // Published, not observed: no confidence is claimed for it.
        assert_eq!(sim.predicted(T0 + 30 * MIN), Some(("VHHH", "standing", None, 0)));
        let p = sim.latest().prediction(T0 + 30 * MIN).unwrap();
        assert!(p.eta_ms.is_some(), "level at its cruise speed, it has an arrival time");
        let direct = great_circle_m(liege.0, liege.1, hong_kong.0, hong_kong.1) / 1000.0;
        assert!((9_300.0..9_500.0).contains(&direct), "{direct}");
        assert!(p.remaining_km < direct && p.remaining_km > direct * 0.9, "{} of {direct}", p.remaining_km);

        // First heard in cruise, with no origin: the far end of a direct route, as long as the
        // aircraft is not beyond the route's own length from it.
        let mut sim = Sim::named("AAE127");
        sim.fly(liege, hong_kong, T0, minutes, 200..202);
        assert_eq!((sim.latest().origin, sim.predicted(T0 + 202 * MIN).map(|p| p.0)), (None, Some("VHHH")));
        let mut sim = Sim::named("AAE127");
        sim.fly((-34.8, -58.5), (-23.4, -46.6), T0, 150, 60..62);
        assert_eq!(sim.predicted(T0 + 62 * MIN), None, "over South America, it is not on its way from Liège");
        // First heard 85 km out of Hong Kong, climbing and pointing at Liège: it has just left
        // there under the number of the flight that came in.
        let towards = |from: (f64, f64), to: (f64, f64)| Some(bearing_deg(from.0, from.1, to.0, to.1) as f32);
        let mut sim = Sim::named("AAE127");
        sim.track = towards(hong_kong, liege);
        let leaving = |s: i64| {
            let k = (4 * 60 + s) as f64 / (minutes * 60) as f64;
            let at = (hong_kong.0 + k * (liege.0 - hong_kong.0), hong_kong.1 + k * (liege.1 - hong_kong.1));
            let mut f = fix(T0 + s * 1000, at, Some(14_000), 300.0);
            f.fix.tele.baro_rate_fpm = Some(2_000);
            f
        };
        (0..6).for_each(|i| sim.feed(leaving(i * 10)));
        let out = great_circle_m(sim.latest().last_lat, sim.latest().last_lon, hong_kong.0, hong_kong.1) / 1000.0;
        assert!((70.0..100.0).contains(&out), "{out} km out");
        assert_eq!((sim.latest().origin, sim.predicted(T0 + 5 * MIN)), (None, None));
        // At the same distance and coming in, it is expected there.
        let mut sim = Sim::named("AAE127");
        sim.track = towards(liege, hong_kong).map(|t| t + 60.0);
        sim.fly(liege, hong_kong, T0, minutes, minutes - 8..minutes - 6);
        assert_eq!(sim.predicted(T0 + (minutes - 6) * MIN).map(|p| p.0), Some("VHHH"));
        // And so it is on a downwind 40 km out, level and pointing away.
        let mut sim = Sim::named("AAE127");
        sim.track = Some(90.0);
        let downwind =
            |s: i64| fix(T0 + s * 1000, (hong_kong.0, hong_kong.1 + 0.39 + s as f64 * 0.0001), Some(6_000), 220.0);
        (0..3).for_each(|i| sim.feed(downwind(i * 10)));
        assert_eq!(sim.predicted(T0 + MIN).map(|p| p.0), Some("VHHH"));
        // The way back has another number, so nothing is said from Hong Kong.
        let mut sim = Sim::named("AAE127");
        sim.taxi(hong_kong, T0);
        sim.fly(hong_kong, liege, T0, minutes, 1..30);
        assert_eq!(sim.predicted(T0 + 30 * MIN), None);

        // Seen once from Liège to Barcelona: the published route is no longer believed, and
        // Barcelona is expected the next time.
        let mut sim = Sim::named("AAE127");
        sim.taxi(liege, T0);
        sim.fly(liege, BARCELONA, T0, TRIP_MIN, 1..TRIP_MIN);
        assert_eq!(sim.predicted(T0 + 100 * MIN), None, "dropped on the way: Hong Kong is the other way");
        assert_eq!(sim.t.flights.score(Basis::Standing).dropped, 1);
        sim.feed(fix(T0 + TRIP_MIN * MIN, BARCELONA, None, 120.0));
        sim.taxi(liege, T0 + DAY);
        sim.fly(liege, BARCELONA, T0 + DAY, TRIP_MIN, 1..3);
        assert_eq!(sim.predicted(T0 + DAY + 3 * MIN), Some(("LEBL", "learned", Some(67), 1)));
    }

    /// The last four fixes of a real leg before it went silent at cruise on 26 December 2026,
    /// as `/v1/flights/{id}` of the deployed backend gave them: the aircraft, its callsign and
    /// type, then seconds, latitude, longitude, feet, knots and track.
    pub(crate) type Heard = (u32, &'static str, &'static str, [(i64, f64, f64, i32, f32, f32); 4]);
    /// Kennedy to Heathrow, last heard over the Gulf of Saint Lawrence, 13° off the great circle.
    pub(crate) const BAW176A: Heard = (
        0x400773,
        "BAW176A",
        "B772",
        [
            (0, 47.97176, -66.38552, 38_000, 620.3, 46.5),
            (73, 48.11723, -66.15617, 38_000, 621.8, 46.6),
            (134, 48.23639, -65.96734, 38_000, 625.4, 46.7),
            (211, 48.38846, -65.72472, 38_000, 626.1, 46.9),
        ],
    );
    /// Honolulu to Guam, last heard 270 km west of Honolulu.
    const UAL201: Heard = (
        0xa1f622,
        "UAL201",
        "B77W",
        [
            (0, 21.22642, -159.251, 28_800, 467.0, 269.9),
            (138, 21.22535, -159.57692, 31_900, 476.0, 269.8),
            (361, 21.22238, -160.08174, 33_000, 452.0, 269.6),
            (506, 21.21977, -160.40588, 33_000, 452.0, 269.4),
        ],
    );
    /// San Francisco to Honolulu, 20° off the great circle.
    const UAL1509: Heard = (
        0xa76f68,
        "UAL1509",
        "B753",
        [
            (0, 36.36866, -124.6964, 27_500, 403.4, 233.0),
            (89, 36.26761, -124.86168, 28_000, 402.6, 232.9),
            (394, 35.92357, -125.41887, 28_000, 403.0, 232.6),
            (587, 35.70254, -125.77201, 28_000, 409.2, 232.4),
        ],
    );
    /// Tokyo to Heathrow, leaving eastwards over the Pacific: 94° off the great circle.
    const ANA211: Heard = (
        0x86953e,
        "ANA211",
        "B77W",
        [
            (0, 36.50029, 142.90358, 31_000, 646.7, 71.7),
            (61, 36.55769, 143.11993, 31_000, 647.0, 71.9),
            (166, 36.65533, 143.49243, 31_000, 647.3, 72.1),
            (265, 36.74574, 143.84211, 31_000, 645.5, 72.3),
        ],
    );
    /// Dallas to Honolulu over Mexico, 28° off the great circle. It was heard again 12.8
    /// minutes after the third of these fixes, at the fourth.
    const AAL5: Heard = (
        0xaa9093,
        "AAL5",
        "B772",
        [
            (0, 28.27579, -109.6585, 36_000, 421.5, 248.4),
            (251, 28.09415, -110.17359, 36_000, 421.3, 248.1),
            (377, 28.00234, -110.43134, 36_000, 422.6, 248.1),
            (1_145, 27.72223, -111.20641, 36_000, 426.9, 247.7),
        ],
    );
    /// Honolulu to Hilo, descending through 10,000 ft when it went silent.
    const ASA1072: Heard = (
        0xa5ff93,
        "ASA1072",
        "B712",
        [
            (0, 20.54406, -156.08012, 25_025, 474.4, 114.4),
            (136, 20.41967, -155.79372, 23_700, 457.7, 114.9),
            (288, 20.29179, -155.50167, 15_475, 402.1, 115.5),
            (429, 20.17722, -155.28944, 10_375, 299.5, 138.1),
        ],
    );

    /// A tracker that heard the fixes of a real leg from `T0`, and when it last did.
    pub(crate) fn heard(leg: &Heard) -> (Sim, i64) {
        let mut sim = Sim::new();
        for &(s, lat, lon, alt_ft, gs_kt, track) in &leg.3 {
            let mut f = fix(T0 + s * 1000, (lat, lon), Some(alt_ft), gs_kt);
            (f.fix.icao, f.fix.track_deg) = (Icao(leg.0), Some(track));
            (f.callsign, f.reg, f.type_code) = (text(leg.1), None, text(leg.2));
            sim.feed(f);
        }
        (sim, T0 + leg.3[3].0 * 1000)
    }

    fn coast_of(sim: &Sim, leg: &Heard, now_ms: i64) -> Option<Coast> {
        sim.t.flights.latest(Icao(leg.0)).expect("a leg").coast(now_ms)
    }

    #[test]
    fn a_leg_silent_at_cruise_towards_its_destination_is_estimated_along_the_great_circle() {
        let (mut sim, last) = heard(&BAW176A);
        let heathrow = airports::find("EGLL").unwrap();
        let (lhr, from) = (heathrow.get(), (48.38846, -65.72472));
        // Over the Gulf of Saint Lawrence receivers hear it, so silence alone says nothing.
        // Two minutes on adsb.fi, which heard it, asks for the circle it would be in and
        // does not get it: it left coverage.
        assert_eq!(coast_of(&sim, &BAW176A, last + 10 * MIN), None);
        sim.call(SourceId::AdsbFi, (49.0, -64.0), last + 2 * MIN);
        // Fixes came 3 to 5 minutes apart inside coverage that night: 9 minutes say nothing.
        assert_eq!(coast_of(&sim, &BAW176A, last + 9 * MIN), None);
        let c = coast_of(&sim, &BAW176A, last + 10 * MIN).unwrap();
        assert_eq!(
            (c.dest, c.last_ms, c.last_lat, c.last_lon, c.alt_ft, c.gs_kt),
            (heathrow, last, from.0, from.1, 38_000, 626.1)
        );
        // 10 minutes at 626.1 kt are 193.3 km, on the great circle to Heathrow.
        let flown = great_circle_m(from.0, from.1, c.lat, c.lon) / 1000.0;
        let whole = great_circle_m(from.0, from.1, lhr.lat, lhr.lon) / 1000.0;
        assert!((flown - 193.3).abs() < 0.2, "{flown}");
        assert!((flown + c.remaining_km - whole).abs() < 0.2, "{flown} and {} of {whole}", c.remaining_km);
        let bearing = bearing_deg(from.0, from.1, lhr.lat, lhr.lon);
        assert!((bearing_deg(from.0, from.1, c.lat, c.lon) - bearing).abs() < 0.01);
        // Its track was 13.3° off that bearing: had it kept its track it would be 45 km from the
        // estimate, and a tenth of the way is for the speed.
        assert!((bearing - 46.9 - 13.3).abs() < 0.1, "{bearing}");
        assert!((c.err_m / 1000.0 - 64.1).abs() < 0.5, "{}", c.err_m);

        // Half an hour of silence closes the leg as lost and drops the aircraft. The estimate
        // goes on from the leg alone. The silence wrote the leg once, and the track it closed
        // ends at the last fix: no point of it is an estimate.
        let before = sim.writes.len();
        sim.silence(last + MIN, last + 72 * MIN);
        let leg = sim.t.flights.latest(Icao(BAW176A.0)).unwrap();
        assert_eq!((leg.status, sim.t.craft(Icao(BAW176A.0)).is_none()), (Status::Lost, true));
        assert_eq!(leg.prediction(last + 72 * MIN), None, "a lost leg has no prediction");
        let wrote: Vec<&Write> =
            sim.writes[before..].iter().filter(|w| !matches!(w, Write::UpsertSourceHour { .. })).collect();
        assert!(
            matches!(wrote.as_slice(), [Write::UpsertSegment { ended_ms, .. }, Write::UpsertFlight { row, .. }]
                if *ended_ms == last && row.status == 2 && row.last_ms == last),
            "{wrote:?}"
        );
        let later = coast_of(&sim, &BAW176A, last + 72 * MIN).unwrap();
        assert!((great_circle_m(from.0, from.1, later.lat, later.lon) / 1000.0 - 7.2 * 193.26).abs() < 1.0);
        assert!((later.err_m / c.err_m - 7.2).abs() < 0.01, "the radius grows with the silence");
        assert_eq!((leg.last_ms, leg.last_lat, leg.last_lon, leg.distance_km()), (last, from.0, from.1, 67.4));

        // It ends 400 km before Heathrow, 3 h 33 min on: whoever hears it there says where it is.
        let handover = ((whole - 400.0) / (626.1 * 1.852) * 60.0) as i64;
        assert_eq!(handover, 213);
        assert!(coast_of(&sim, &BAW176A, last + handover * MIN).is_some_and(|c| c.remaining_km < 420.0));
        assert_eq!(coast_of(&sim, &BAW176A, last + (handover + 1) * MIN), None);

        // Heard again over Ireland after 3 hours: the leg goes on and nothing is estimated.
        let at = last + 180 * MIN;
        let mut f = fix(at, (53.2, -9.5), Some(38_000), 600.0);
        (f.fix.icao, f.callsign, f.fix.track_deg) = (Icao(BAW176A.0), text("BAW176A"), Some(100.0));
        assert!(coast_of(&sim, &BAW176A, at).is_some());
        sim.feed(f);
        let leg = sim.t.flights.latest(Icao(BAW176A.0)).unwrap();
        assert_eq!((leg.status, leg.started_ms, leg.coast(at + MIN)), (Status::Airborne, T0, None));
    }

    #[test]
    fn real_legs_that_went_silent_are_estimated_only_when_cruising_towards_their_destination() {
        let at = |leg: &Heard, minutes: i64| {
            let (sim, last) = heard(leg);
            let dest = sim.t.flights.latest(Icao(leg.0)).unwrap().prediction(last).map(|p| p.dest.get().ident);
            (dest, coast_of(&sim, leg, last + minutes * MIN).map(|c| (c.err_m / 1000.0).round()))
        };
        // On their way, 2° and 20° off the great circle: the radius says how far off.
        assert_eq!(at(&UAL201, 60), (Some("PGUM"), Some(108.0)));
        assert_eq!(at(&UAL1509, 60), (Some("PHNL"), Some(328.0)));
        // Seen to leave Haneda 20 minutes before, expected at Heathrow, and flying east: the
        // great circle is not its way.
        let mut sim = Sim::new();
        let haneda = airports::find("RJTT").map(|a| (a.get().lat, a.get().lon)).unwrap();
        for (s, place, alt_ft) in [(-21 * 60, haneda, None), (-20 * 60, (haneda.0, haneda.1 + 0.05), Some(1_500))] {
            let mut f = fix(T0 + s * 1000, place, alt_ft, 160.0);
            (f.fix.icao, f.callsign) = (Icao(ANA211.0), text("ANA211"));
            sim.feed(f);
        }
        let last = T0 + ANA211.3[3].0 * 1000;
        ANA211.3.iter().for_each(|&(s, lat, lon, alt_ft, gs_kt, track)| {
            let mut f = fix(T0 + s * 1000, (lat, lon), Some(alt_ft), gs_kt);
            (f.fix.icao, f.callsign, f.fix.track_deg) = (Icao(ANA211.0), text("ANA211"), Some(track));
            sim.feed(f);
        });
        let leg = sim.t.flights.latest(Icao(ANA211.0)).unwrap();
        assert_eq!(leg.prediction(last).map(|p| p.dest.get().ident), Some("EGLL"));
        assert_eq!((leg.origin.map(|a| a.get().ident), leg.coast(last + 60 * MIN)), (Some("RJTT"), None));
        // 28° off: after 12.8 minutes of silence it was 71 km from the great circle's place.
        assert_eq!(at(&AAL5, 60), (Some("PHNL"), None));
        // Descending through 10,000 ft towards Hilo, 70 km on: low, slow and nearly there.
        assert_eq!(at(&ASA1072, 60), (Some("PHTO"), None));

        // A last fix with a position and no speed or track, as KAL052 had: the estimate rests
        // on the fix before it.
        let (mut sim, last) = heard(&UAL201);
        let mut bare = fix(last + 3 * MIN, (21.2165, -160.83), Some(33_000), 0.0);
        (bare.fix.icao, bare.callsign, bare.fix.gs_kt, bare.fix.track_deg) =
            (Icao(UAL201.0), text("UAL201"), None, None);
        sim.feed(bare);
        let c = coast_of(&sim, &UAL201, last + 63 * MIN).unwrap();
        assert_eq!((c.gs_kt, c.last_ms), (452.0, last + 3 * MIN));

        // Guam is 5,852 km on: at 452 kt the estimate is 400 km from it after 6 h 30 min.
        let (mut sim, last) = heard(&UAL201);
        sim.silence(last + MIN, last + 390 * MIN);
        assert!(coast_of(&sim, &UAL201, last + 390 * MIN).is_some());
        assert_eq!(coast_of(&sim, &UAL201, last + 391 * MIN), None);
        // Liège to Hong Kong is longer than 8 hours can cover: the estimate ends at 8 hours.
        let at = |code: &str| airports::find(code).map(|a| (a.get().lat, a.get().lon)).unwrap();
        let (liege, hong_kong) = (at("EBLG"), at("VHHH"));
        let mut sim = Sim::named("AAE127");
        sim.track = Some(bearing_deg(liege.0, liege.1, hong_kong.0, hong_kong.1) as f32);
        sim.taxi(liege, T0);
        sim.fly(liege, hong_kong, T0, 11 * 60, 1..30);
        let (last, over) = (sim.latest().last_ms, (sim.latest().last_lat, sim.latest().last_lon));
        sim.call(SourceId::AdsbFi, over, last + 2 * MIN);
        sim.silence(last + MIN, last + 8 * 60 * MIN);
        assert!(sim.latest().coast(last + 8 * 60 * MIN).is_some_and(|c| c.remaining_km > 1_000.0));
        assert_eq!(sim.latest().coast(last + 8 * 60 * MIN + 1), None);

        // After a restart the leg has no speed, track or prediction: nothing is estimated.
        let (sim, last) = heard(&BAW176A);
        let row = sim.flight_rows().last().unwrap().clone();
        let put_back = Flight::from_row(row, last + 5 * MIN).unwrap();
        assert_eq!(put_back.coast(last + 20 * MIN), None);
    }

    /// Houston to Newark on 26 December 2026, as `/v1/aircraft/a12ac8/history` of the deployed
    /// backend gave it: the last four fixes before 9.9 minutes in which no call covered it,
    /// over South Carolina. It was heard again 596 s after the fourth, at 34.48544, -80.05821.
    const UAL1053: Heard = (
        0xa12ac8,
        "UAL1053",
        "B39M",
        [
            (0, 31.89471, -81.81429, 37_000, 509.3, 28.9),
            (240, 32.39067, -81.49059, 37_000, 510.8, 29.2),
            (412, 32.74447, -81.25741, 37_000, 506.3, 29.2),
            (684, 33.29532, -80.88942, 37_000, 498.4, 29.5),
        ],
    );

    #[test]
    fn a_silent_leg_is_estimated_only_once_it_left_what_the_feeds_hear() {
        // Inside coverage, and not polled: one circle every 3 minutes, none of them near it.
        let (mut sim, last) = heard(&UAL1053);
        let leg = |sim: &Sim| sim.t.flights.latest(Icao(UAL1053.0)).unwrap().clone();
        assert_eq!(leg(&sim).prediction(last).map(|p| p.dest.get().ident), Some("KEWR"));
        let mut at = last;
        for centre in [(40.6, -73.8), (41.9, -87.9), (33.9, -118.4), (51.5, -0.5), (25.8, -80.3)] {
            at += 3 * MIN;
            sim.call(SourceId::AdsbFi, centre, at);
            sim.silence(at, at);
            assert_eq!(coast_of(&sim, &UAL1053, at), None, "{} min", (at - last) / MIN);
        }
        assert_eq!(at, last + 15 * MIN);
        // A circle around Atlanta holds its last fix, 291 km east, and not the place 487 km east where the
        // aircraft would be 16 minutes on, so it says nothing either.
        let east = |(lat, lon): (f64, f64)| (great_circle_m(33.0, -84.0, lat, lon) / 1000.0).round();
        let then = leg(&sim).projected(last + 16 * MIN).unwrap();
        assert_eq!((east((UAL1053.3[3].1, UAL1053.3[3].2)), east((then.lat, then.lon))), (291.0, 487.0));
        sim.call(SourceId::AdsbFi, (33.0, -84.0), last + 16 * MIN);
        assert_eq!(coast_of(&sim, &UAL1053, last + 16 * MIN), None, "its last fix is in the circle, it is not");
        // Another feed looks where it would be and returns nothing: feeds hear different aircraft.
        sim.call(SourceId::AdsbLol, (35.5, -79.5), last + 17 * MIN);
        sim.call(SourceId::FlyItaly, (35.5, -79.5), last + 17 * MIN);
        sim.silence(last + 17 * MIN, last + 20 * MIN);
        assert_eq!(coast_of(&sim, &UAL1053, last + 20 * MIN), None);

        // The feed that heard it looks where it would be and does not return it: an estimate.
        // The call came 80 s after the last fix, the estimate begins at 10 minutes.
        let (mut sim, last) = heard(&UAL1053);
        sim.call(SourceId::AdsbFi, (33.5, -80.5), last + 60_000);
        assert!(!leg(&sim).left, "a reply may hold a position up to 60 s old");
        sim.call(SourceId::AdsbFi, (33.5, -80.5), last + 80_000);
        assert!(leg(&sim).left);
        assert_eq!(coast_of(&sim, &UAL1053, last + 10 * MIN - 1), None);
        let c = coast_of(&sim, &UAL1053, last + 10 * MIN).unwrap();
        assert_eq!((c.dest.get().ident, c.last_ms), ("KEWR", last));
        // Heard again, as it was: no estimate, and the next silence starts from nothing.
        let mut again = fix(last + 596_000, (34.48544, -80.05821), Some(37_000), 497.2);
        (again.fix.icao, again.callsign, again.fix.track_deg) = (Icao(UAL1053.0), text("UAL1053"), Some(31.3));
        sim.feed(again);
        assert!(!leg(&sim).left);
        assert_eq!(coast_of(&sim, &UAL1053, last + 596_000 + 15 * MIN), None);

        // A circle that holds the estimate but not all of its error radius says nothing: the
        // aircraft may be outside it. 30 minutes on, that radius is 82 km.
        let (mut sim, last) = heard(&UAL1053);
        let c = leg(&sim).projected(last + 30 * MIN).unwrap();
        let north = c.lat + (463_000.0 - c.err_m / 2.0) / 111_195.0;
        assert!((82_000.0..83_000.0).contains(&c.err_m), "{}", c.err_m);
        sim.call(SourceId::AdsbFi, (north, c.lon), last + 30 * MIN);
        assert!(!leg(&sim).left);
        sim.call(SourceId::AdsbFi, (north - 0.5, c.lon), last + 30 * MIN);
        assert!(leg(&sim).left);

        // Over an ocean nobody asks for a circle, and no receiver would hear it: UAL201 went
        // silent 270 km west of Honolulu. With no call at all it is estimated once the
        // estimate is 500 km from every airport, 31 minutes on: Barking Sands on Kauai is the
        // nearest.
        let (mut sim, last) = heard(&UAL201);
        let first = (10..60).find(|m| coast_of(&sim, &UAL201, last + m * MIN).is_some()).unwrap();
        let c = coast_of(&sim, &UAL201, last + first * MIN).unwrap();
        let kauai = airports::nearest(c.lat, c.lon, 600.0).map(|(id, km)| (id.get().ident, km.round()));
        assert_eq!((first, kauai), (31, Some(("PHBK", 503.0))));
        // Calls elsewhere change nothing, and it stays estimated past where the estimate comes
        // within 500 km of Guam, since the ticks kept that it left: nothing heard it since.
        sim.call(SourceId::AdsbFi, (21.3, -157.9), last + 5 * MIN);
        sim.silence(last + MIN, last + 390 * MIN);
        let near = coast_of(&sim, &UAL201, last + 390 * MIN).unwrap();
        assert!(airports::within(near.lat, near.lon, 500.0) && near.remaining_km < 420.0);
        // Without those ticks nothing says it left: asked only now, it is over Guam's receivers.
        let (sim, last) = heard(&UAL201);
        assert_eq!(coast_of(&sim, &UAL201, last + 390 * MIN), None);
    }

    #[test]
    fn legs_are_forgotten_12_hours_after_they_ended() {
        let mut sim = Sim::new();
        sim.taxi(HEATHROW, T0);
        sim.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 1..TRIP_MIN);
        let down = T0 + TRIP_MIN * MIN;
        sim.feed(fix(down, BARCELONA, None, 120.0));
        sim.t.sweep(down + RECENT_MS);
        assert!(sim.t.flights.latest(ICAO).is_some());
        sim.t.sweep(down + RECENT_MS + 1);
        assert_eq!(sim.t.flights.all().count(), 0);
    }

    /// One recorded sequence of `tests/fixtures/inferred`.
    #[derive(serde::Deserialize)]
    struct Case {
        #[serde(default)]
        kind: String,
        callsign: Option<String>,
        next_callsign: Option<String>,
        reg: Option<String>,
        #[serde(rename = "type")]
        type_code: Option<String>,
        category: Option<String>,
        airport: Option<String>,
        #[serde(default)]
        silent_s: i64,
        #[serde(default)]
        before: Vec<Pt>,
        after: Vec<Pt>,
        expect: Expect,
    }

    #[derive(serde::Deserialize)]
    struct Expect {
        landed_at: Option<String>,
        how: Option<String>,
        then: Option<String>,
        origin: Option<String>,
        /// Where an airliner on the same track is taken to have landed.
        airliner: Option<String>,
    }

    /// `[at_ms, lat, lon, alt_ft or null on the ground, gs_kt, track_deg, baro_rate_fpm]`.
    type Pt = (i64, f64, f64, Option<i32>, Option<f32>, Option<f32>, Option<i16>);

    fn cases(file: &str) -> Vec<Case> {
        #[derive(serde::Deserialize)]
        struct File {
            cases: Vec<Case>,
        }
        let path = format!("{}/tests/fixtures/inferred/{file}", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_str::<File>(&std::fs::read_to_string(path).unwrap()).unwrap().cases
    }

    fn recorded(case: &Case, callsign: Option<&String>, p: &Pt) -> Report {
        let mut r = fix(p.0, (p.1, p.2), p.3, p.4.unwrap_or(0.0));
        (r.fix.gs_kt, r.fix.track_deg, r.fix.tele.baro_rate_fpm) = (p.4, p.5, p.6);
        r.callsign = callsign.map(|c| Text::new(c));
        r.reg = case.reg.as_deref().map(Text::new);
        r.type_code = case.type_code.as_deref().map(Text::new);
        r.category = case.category.as_deref().map(Text::new);
        r
    }

    /// The ticks of a silence of `case.silent_s`, 45 minutes at most: a sweep a minute, and
    /// with `called` a call of the feed around the aircraft's last place that returns nothing.
    fn unheard(sim: &mut Sim, case: &Case, called: bool) {
        let last = sim.latest().clone();
        let until = last.last_ms + (case.silent_s * 1000).min(45 * MIN);
        let mut now = last.last_ms + MIN;
        while now < until {
            if called {
                sim.call(SourceId::AdsbFi, (last.last_lat, last.last_lon), now);
            }
            sim.writes.extend(sim.t.sweep(now));
            now += MIN;
        }
    }

    /// The first helicopter of the archive's sequences, last heard on its approach and then
    /// silent for 45 minutes: the tracker, the airport it is taken to stand at, and the time.
    pub(crate) fn helicopter_unheard() -> (Sim, AirportId, i64) {
        let all = cases("archive-2026-12-26.json");
        let case = all.iter().find(|c| c.kind.starts_with("helicopter")).unwrap();
        let mut sim = Sim::new();
        case.before.iter().for_each(|p| sim.feed(recorded(case, None, p)));
        unheard(&mut sim, case, true);
        let f = sim.latest().clone();
        (sim, f.dest.expect("landed"), f.last_ms + 45 * MIN)
    }

    fn inferred_rows(sim: &Sim) -> usize {
        sim.flight_rows().filter(|r| r.status >= 3).count()
    }

    #[test]
    fn real_approaches_that_went_silent_land_and_go_arounds_and_low_losses_do_not() {
        let all = cases("archive-2026-12-26.json");
        assert!(all.len() >= 17, "{}", all.len());
        for case in &all {
            let what = format!("{} {:?} {:?}", case.kind, case.type_code, case.airport);
            let mut sim = Sim::new();
            case.before.iter().for_each(|p| sim.feed(recorded(case, None, p)));
            unheard(&mut sim, case, true);
            let airport = case.expect.landed_at.as_deref().and_then(airports::find);
            let Some(airport) = airport else {
                // A go-around, a circuit, a low pass, or a loss far from any airport.
                assert_eq!(inferred_rows(&sim), 0, "{what}");
                assert!(sim.t.inferred_one(ICAO, i64::MAX / 2).is_none(), "{what}");
                assert!(sim.latest().dest.is_none(), "{what}");
                case.after.iter().for_each(|p| sim.feed(recorded(case, None, p)));
                assert!(sim.flight_rows().all(|r| r.status != 3 && r.status != 4), "{what}");
                continue;
            };
            let f = sim.latest().clone();
            assert_eq!(
                (f.status, f.dest, f.inferred),
                (Status::Landed, Some(airport), Some(Inferred::Approach)),
                "{what}"
            );
            assert_eq!((f.landed_ms, case.expect.how.as_deref()), (None, Some("approach")), "{what}");
            let stand = sim.t.inferred_one(ICAO, f.last_ms + 20 * MIN).expect(&what).clone();
            assert_eq!((stand.airport, stand.since_ms, stand.how), (airport, f.last_ms, Inferred::Approach), "{what}");
            assert_eq!(stand.category.as_deref(), case.category.as_deref(), "{what}");
            case.after.iter().for_each(|p| sim.feed(recorded(case, None, p)));
            // Heard again: it stands there no longer, whatever it does next.
            assert!(sim.t.inferred_one(ICAO, i64::MAX / 2).is_none(), "{what}");
            assert!(matches!(sim.writes.last(), Some(w) if !matches!(w, Write::UpsertInferred { .. })), "{what}");
            let first = sim.flight_rows().filter(|r| r.started_ms == f.started_ms).last().unwrap();
            match case.expect.then.as_deref() {
                // On that airport's ground: the leg is one found on the ground, as before.
                Some("found on the ground") => {
                    assert_eq!((first.status, first.dest.as_deref()), (1, Some(airport.get().ident)), "{what}")
                }
                Some("next leg leaves from there") => {
                    assert_eq!((first.status, first.dest.as_deref()), (3, Some(airport.get().ident)), "{what}");
                    let next = sim.latest();
                    assert_eq!((next.origin, next.takeoff_ms), (Some(airport), None), "{what}");
                    assert!(next.started_ms > f.last_ms, "{what}");
                }
                other => panic!("{what}: {other:?}"),
            }
        }
    }

    /// Five helicopters this backend heard to touch down: on a hospital's roof in London, at
    /// a heliport by Newark and on a hospital's roof in Bern, which were both given the
    /// airport 6 to 7 km away, at a grass airfield, and at an airport.
    #[test]
    fn real_helicopters_heard_to_touch_down_are_at_the_pad_they_stand_on() {
        let all = cases("places-heard-2026-12.json");
        assert_eq!(all.len(), 5);
        let landed = |case: &Case, type_code: &str, category: &str| {
            let mut sim = Sim::new();
            for p in &case.before {
                let mut r = recorded(case, None, p);
                (r.type_code, r.category) = (Some(Text::new(type_code)), Some(Text::new(category)));
                sim.feed(r);
            }
            let f = sim.latest().clone();
            assert_eq!((f.status, f.inferred, f.landed_ms), (Status::Landed, None, Some(f.last_ms)), "{}", case.kind);
            let stored = sim.flight_rows().last().unwrap().dest.clone();
            assert_eq!(stored.as_deref(), f.dest_stop().map(Stop::ident), "{}", case.kind);
            f
        };
        let mut places = Vec::new();
        for case in &all {
            let f = landed(case, case.type_code.as_deref().unwrap(), "A7");
            assert_eq!(f.dest_stop().map(Stop::ident), case.expect.landed_at.as_deref(), "{}", case.kind);
            places.extend(f.dest_place.map(|p| (p.get().name, p.get().kind.name())));
            // An airliner on the same track is at the airport, or nowhere: never at a pad.
            let liner = landed(case, "A320", "A3");
            assert_eq!(liner.dest.map(|a| a.get().ident), case.expect.airliner.as_deref(), "{}", case.kind);
            assert_eq!(liner.dest_place, None, "{}", case.kind);
            // A light aircraft is given the airfield and no heliport.
            let light = landed(case, "C172", "A1");
            let airfield = f.dest_place.is_some_and(|p| p.get().kind == places::Kind::Airfield);
            let same = if airfield { f.dest_stop() } else { Stop::of(liner.dest, None) };
            assert_eq!(light.dest_stop(), same, "{}", case.kind);
        }
        assert_eq!(
            places,
            [
                ("The Royal London Hospital Helipad", "heliport"),
                ("Helo Kearny Heliport", "heliport"),
                ("Inselspital Hospital Heliport", "heliport"),
                ("White Waltham Airfield", "airfield")
            ]
        );
    }

    /// 17 sequences of the same archive day: helicopters and light aircraft last heard coming
    /// down by a heliport or a small airfield, then silent, with what was heard next.
    #[test]
    fn real_approaches_to_a_heliport_or_a_small_airfield_land_there_and_an_airliner_never_does() {
        let all = cases("places-2026-12-26.json");
        assert!(all.len() >= 17, "{}", all.len());
        let (mut heliports, mut airfields, mut airports) = (0, 0, 0);
        for case in &all {
            let what = format!("{} {:?} {:?}", case.kind, case.reg, case.type_code);
            let mut sim = Sim::new();
            case.before.iter().for_each(|p| sim.feed(recorded(case, None, p)));
            unheard(&mut sim, case, true);
            let f = sim.latest().clone();
            let Some(place) = case.expect.landed_at.as_deref() else {
                // A helicopter that came down nowhere near a place, and one that hovered by a
                // hospital's pad for under 10 minutes and flew on.
                assert_eq!((inferred_rows(&sim), f.dest_stop()), (0, None), "{what}");
                case.after.iter().for_each(|p| sim.feed(recorded(case, None, p)));
                assert!(sim.flight_rows().all(|r| r.status < 3 && r.dest.is_none()), "{what}");
                assert_eq!(sim.latest().origin_stop(), None, "{what}");
                continue;
            };
            let stop = Stop::find_ident(place).expect(&what);
            assert_eq!(
                (f.status, f.dest_stop(), f.inferred, f.landed_ms),
                (Status::Landed, Some(stop), Some(Inferred::Approach), None),
                "{what}"
            );
            // Never both, so a leg that ended at a place is one with no airport to the boards.
            assert!(f.dest.is_none() || f.dest_place.is_none(), "{what}");
            match stop {
                Stop::Airport(_) => airports += 1,
                Stop::Place(id) if id.get().kind == places::Kind::Heliport => heliports += 1,
                Stop::Place(_) => airfields += 1,
            }
            // An airliner is given an airport though a heliport is nearer, and only a
            // helicopter is given a heliport.
            let rotor = case.category.as_deref() == Some("A7");
            assert_eq!(stop.place().is_some(), case.category.as_deref() != Some("A3"), "{what}");
            assert!(rotor || stop.place().is_none_or(|id| id.get().kind == places::Kind::Airfield), "{what}");
            // The list of aircraft inferred on the ground is by airport: a place has none.
            assert_eq!(sim.t.inferred_one(ICAO, f.last_ms + 20 * MIN).is_some(), stop.airport().is_some(), "{what}");
            case.after.iter().for_each(|p| sim.feed(recorded(case, None, p)));
            let first = sim.flight_rows().filter(|r| r.started_ms == f.started_ms).last().unwrap();
            match case.expect.then.as_deref() {
                Some("found on the ground") => {
                    assert_eq!((first.status, first.dest.as_deref()), (1, Some(place)), "{what}")
                }
                Some("next leg leaves from there") => {
                    assert_eq!((first.status, first.dest.as_deref()), (3, Some(place)), "{what}");
                    let next = sim.latest();
                    assert!(next.started_ms > f.last_ms, "{what}");
                    assert_eq!((next.origin_stop(), next.takeoff_ms), (Some(stop), None), "{what}");
                }
                other => panic!("{what}: {other:?}"),
            }
            // The row is read back as it was written, by the code that knows the places.
            let back = Flight::from_row(first.clone(), f.last_ms).unwrap();
            assert_eq!(back.dest_stop(), Some(stop), "{what}");
        }
        assert!(heliports >= 6 && airfields >= 6 && airports >= 2, "{heliports} {airfields} {airports}");
    }

    #[test]
    fn legs_lost_on_the_way_down_to_tenerife_south_land_there_once_the_aircraft_leaves_it() {
        let tfs = airports::find("GCTS").unwrap();
        let all = cases("gcts-lost-inbound.json");
        assert!(all.len() >= 12, "{}", all.len());
        let mut descents = 0;
        for case in &all {
            let what = format!("{:?}", case.callsign);
            let mut sim = Sim::new();
            case.before.iter().for_each(|p| sim.feed(recorded(case, case.callsign.as_ref(), p)));
            let last = sim.latest().clone();
            // None is an approach: 4,600 to 24,075 ft, 20 to 106 km out, some flying past.
            assert_eq!(last.approach(), None, "{what}");
            sim.silence(last.last_ms + MIN, last.last_ms + 31 * MIN);
            let f = sim.latest().clone();
            // A callsign with a published route to Tenerife South lands there by its descent,
            // half an hour after its last fix, and stands there. The others are lost.
            let by_descent = f.inferred == Some(Inferred::Descent);
            descents += usize::from(by_descent);
            if by_descent {
                assert_eq!((f.status, f.dest), (Status::Landed, Some(tfs)), "{what}");
                assert_eq!(sim.t.inferred_one(ICAO, last.last_ms + 32 * MIN).map(|s| s.airport), Some(tfs), "{what}");
            } else {
                assert_eq!((f.status, f.dest, f.inferred), (Status::Lost, None, None), "{what}");
                assert!(sim.t.inferred_one(ICAO, last.last_ms + 32 * MIN).is_none(), "{what}");
            }
            // An hour or more on it climbs out of Tenerife South under its next callsign.
            case.after.iter().for_each(|p| sim.feed(recorded(case, case.next_callsign.as_ref(), p)));
            let row = sim.flight_rows().filter(|r| r.started_ms == f.started_ms).last().unwrap();
            let status = if by_descent { 4 } else { 5 };
            assert_eq!((row.status, row.dest.as_deref(), row.landed_ms), (status, Some("GCTS"), None), "{what}");
            assert_eq!(row.last_ms, f.last_ms, "{what}");
            assert_eq!(case.expect.landed_at.as_deref(), Some("GCTS"));
            let next = sim.latest();
            assert_eq!((next.origin, next.status, next.inferred), (Some(tfs), Status::Airborne, None), "{what}");
            // It left: nothing stands there.
            assert!(sim.t.inferred_one(ICAO, next.last_ms).is_none(), "{what}");
        }
        assert_eq!((descents, all.len()), (6, 14));
    }

    #[test]
    fn a_leg_first_heard_after_leaving_gran_canaria_starts_there_when_its_aircraft_was_taken_to_stand_there() {
        let lpa = airports::find("GCLP").unwrap();
        let (at, all) = (lpa.get(), cases("gclp-unseen-departures.json"));
        assert!(all.len() >= 12, "{}", all.len());
        let mut named = 0;
        for case in &all {
            let what = format!("{:?}", case.callsign);
            // It came up the approach to runway 03 two hours before, as 57 arrivals of that day
            // did: last heard at 900 ft, 7 km out.
            let t0 = case.after[0].0 - 120 * MIN;
            let mut sim = Sim::new();
            sim.track = Some(21.0);
            for i in 0..6_i64 {
                let k = (11 - i) as f64 * 0.012;
                let alt = 2_400 - 300 * i as i32;
                sim.feed(fix(t0 + i * 20_000, (at.lat - k, at.lon - k * 0.4), Some(alt), 130.0));
            }
            assert_eq!(sim.latest().approach(), Some(Stop::Airport(lpa)), "{what}");
            let last = sim.latest().last_ms;
            sim.silence(last + MIN, last + 31 * MIN);
            sim.track = None;
            assert!(sim.t.inferred_one(ICAO, last + 60 * MIN).is_some(), "{what}");
            case.after.iter().for_each(|p| sim.feed(recorded(case, case.callsign.as_ref(), p)));
            let next = sim.latest();
            assert!(next.started_ms >= case.after[0].0, "{what}");
            match case.expect.origin.as_deref() {
                // First heard within 50 km: it left from where it stood, the take-off unheard.
                Some("GCLP") => {
                    named += 1;
                    assert_eq!((next.origin, next.takeoff_ms), (Some(lpa), None), "{what}");
                }
                _ => assert_ne!(next.origin, Some(lpa), "{what}"),
            }
        }
        assert_eq!(named, 5);
    }

    #[test]
    fn an_approach_is_a_landing_only_after_ten_silent_minutes_and_a_call_that_missed_it() {
        let lebl = airports::find("LEBL").unwrap();
        let approach = |sim: &mut Sim| {
            sim.taxi(HEATHROW, T0);
            sim.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 1..TRIP_MIN - 1);
            let f = sim.latest().clone();
            let at = (f.last_lat + 0.1 * (BARCELONA.0 - f.last_lat), f.last_lon + 0.1 * (BARCELONA.1 - f.last_lon));
            sim.feed(fix(f.last_ms + 10_000, at, f.last_alt_ft.map(|a| a - 300), 150.0));
            sim.latest().clone()
        };
        let mut sim = Sim::new();
        let last = approach(&mut sim);
        // Nine minutes, with the feed calling over the airport each minute: still flying.
        for m in 1..10 {
            sim.call(SourceId::AdsbFi, BARCELONA, last.last_ms + m * MIN);
        }
        assert_eq!(sim.latest().status, Status::Airborne);
        // Another feed's call says nothing of what this one hears, and a call whose circle
        // ends short of the airport's surroundings neither.
        sim.call(SourceId::AdsbLol, BARCELONA, last.last_ms + 11 * MIN);
        sim.call(SourceId::AdsbFi, (BARCELONA.0 + 4.05, BARCELONA.1), last.last_ms + 11 * MIN);
        assert_eq!(sim.latest().status, Status::Airborne);
        sim.call(SourceId::AdsbFi, BARCELONA, last.last_ms + 11 * MIN);
        let f = sim.latest().clone();
        assert_eq!(
            (f.status, f.dest, f.inferred, f.landed_ms),
            (Status::Landed, Some(lebl), Some(Inferred::Approach), None)
        );
        assert_eq!(sim.rows()[1..], [(0, 3, Some(60), None, name("EGLL"), name("LEBL"))]);
        let stand = sim.t.inferred_one(ICAO, last.last_ms + 12 * MIN).unwrap().clone();
        assert_eq!((stand.airport, stand.since_ms, stand.last_alt_ft), (lebl, last.last_ms, last.last_alt_ft));
        // Never scored: nobody heard the landing.
        sim.silence(last.last_ms + 12 * MIN, last.last_ms + 60 * MIN);
        assert!(!sim.writes.iter().any(|w| matches!(w, Write::UpsertScore { .. } | Write::InsertMiss { .. })));
        // What one aircraft standing there costs in memory, its place in the table apart.
        assert_eq!(std::mem::size_of::<crate::tracker::InferredStand>(), 144);
        // The stand is stored, and a restart puts it back.
        let db = testing::open();
        testing::apply(&db, &sim.writes);
        let rows = testing::inferred(&db);
        assert_eq!(rows.len(), 1);
        let mut again = Tracker::new();
        again.restore_inferred(rows);
        assert_eq!(again.inferred_one(ICAO, last.last_ms + 12 * MIN), Some(&stand));
        // 30 days of silence, and it is gone, from memory and from the table.
        let late = last.last_ms + crate::tracker::PARKED_EXPIRE_MS;
        assert!(sim.t.inferred_one(ICAO, late).is_none());
        let swept = sim.t.sweep(late);
        assert!(swept.contains(&Write::DeleteInferred { icao: ICAO }), "{swept:?}");
        testing::apply(&db, &swept);
        assert_eq!(testing::inferred(&db), []);

        // A go-around: 11 minutes on it is heard climbing out 30 km away. The leg goes on.
        let mut sim = Sim::new();
        let last = approach(&mut sim);
        sim.call(SourceId::AdsbFi, BARCELONA, last.last_ms + 10 * MIN + 1_000);
        assert_eq!(sim.latest().inferred, Some(Inferred::Approach));
        let on = last.last_ms + 11 * MIN;
        sim.feed(fix(on, (last.last_lat - 1.2, last.last_lon), Some(9_000), 330.0));
        let f = sim.latest().clone();
        assert_eq!((f.status, f.dest, f.inferred, f.started_ms), (Status::Airborne, None, None, last.started_ms));
        assert_eq!(sim.rows().last(), Some(&(0, 0, Some(60), None, name("EGLL"), None)));
        assert!(sim.t.inferred_one(ICAO, on + MIN).is_none());
        assert_eq!(sim.writes.iter().filter(|w| matches!(w, Write::DeleteInferred { .. })).count(), 1);

        // Flying level past the airport, climbing away from it, or fast and low over it: no approach.
        for (alt_step, gs, track) in
            [(0, 150.0, 160.0), (300, 150.0, 160.0), (-300, 320.0, 160.0), (-300, 150.0, 340.0)]
        {
            let mut sim = Sim::new();
            sim.track = Some(track);
            sim.fly(HEATHROW, BARCELONA, T0, TRIP_MIN, 1..TRIP_MIN - 1);
            let f = sim.latest().clone();
            sim.feed(fix(f.last_ms + 10_000, (f.last_lat, f.last_lon + 1e-4), f.last_alt_ft.map(|a| a + alt_step), gs));
            assert_eq!(sim.latest().approach(), None, "{alt_step} {gs} {track}");
        }
    }

    #[test]
    fn a_leg_lost_descending_towards_its_predicted_airport_lands_there_and_teaches_nothing() {
        let lebl = airports::find("LEBL").unwrap();
        // The callsign has flown Heathrow to Barcelona twice, heard to land.
        let mut sim = Sim::named("RYR922");
        for day in 0..2 {
            let t0 = T0 + day * 86_400_000;
            sim.taxi(HEATHROW, t0);
            sim.fly(HEATHROW, BARCELONA, t0, TRIP_MIN, 1..TRIP_MIN);
            sim.taxi(BARCELONA, t0 + (TRIP_MIN + 2) * MIN);
        }
        let t0 = T0 + 2 * 86_400_000;
        sim.taxi(HEATHROW, t0);
        // Lost 15 minutes before touchdown, descending through 30,000 ft: too high.
        // Lost 9 minutes before, at 18,000 ft and 130 km out: on its way down to Barcelona.
        sim.fly(HEATHROW, BARCELONA, t0, TRIP_MIN, 1..TRIP_MIN - 9);
        let last = sim.latest().clone();
        assert!(last.predicted.is_some_and(|p| p.dest == lebl), "{:?}", last.predicted);
        assert_eq!((last.approach(), last.last_alt_ft), (None, Some(18_000 + 2_000 / 6)));
        let routes = sim.t.flights.routes.len();
        let learned = sim.writes.iter().filter(|w| matches!(w, Write::UpsertRoute { .. })).count();
        sim.silence(last.last_ms + MIN, last.last_ms + 31 * MIN);
        let f = sim.latest().clone();
        assert_eq!(
            (f.status, f.dest, f.inferred, f.landed_ms),
            (Status::Landed, Some(lebl), Some(Inferred::Descent), None)
        );
        assert_eq!(sim.flight_rows().last().map(|r| r.status), Some(4));
        assert_eq!(sim.t.inferred_one(ICAO, last.last_ms + 40 * MIN).map(|s| s.how), Some(Inferred::Descent));
        // Its destination is the prediction: it is not counted as right, and not learned again.
        assert_eq!(sim.t.flights.routes.len(), routes);
        assert_eq!(sim.writes.iter().filter(|w| matches!(w, Write::UpsertRoute { .. })).count(), learned);
        assert!(!sim.writes.iter().any(|w| matches!(w, Write::InsertMiss { .. })));
    }
}
