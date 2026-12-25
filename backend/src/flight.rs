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
use crate::model::{Fix, Icao, Text, distance_m};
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
/// When the take-off or landing was not heard, the first or last fix in the air names the
/// airport if it is this near and at or below `LOW_FT`, and the aircraft was climbing (for
/// an origin) or descending (for a destination) by at least `LEVEL_FPM`. An aircraft that
/// passes an airport low and level is going somewhere else.
const LOW_AIRPORT_KM: f64 = 15.0;
/// Barometric feet. The table has no airport elevations, so an airport above about
/// 4,000 ft is not matched this way.
const LOW_FT: i32 = 5_000;
const LEVEL_FPM: i32 = 300;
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

    fn from_code(code: i64) -> Option<Status> {
        [Status::Airborne, Status::Landed, Status::Lost].into_iter().find(|s| s.code() == code)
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
    /// 0 airborne, 1 landed, 2 lost.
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

/// What names an aircraft now.
#[derive(Clone, Copy, Default, Debug)]
pub struct Who<'a> {
    pub callsign: Option<&'a str>,
    pub reg: Option<&'a str>,
    pub type_code: Option<&'a str>,
}

/// Where and when an aircraft was last known on the ground: its last fix there, or where
/// it stands parked.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct GroundRef {
    pub at_ms: i64,
    pub lat: f64,
    pub lon: f64,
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

    pub fn row(&self) -> FlightRow {
        let ident = |a: Option<AirportId>| a.map(|a| a.get().ident.to_string());
        FlightRow {
            icao: i64::from(self.icao.0),
            started_ms: self.started_ms,
            callsign: self.callsign.as_deref().map(str::to_string),
            reg: self.reg.as_deref().map(str::to_string),
            type_code: self.type_code.as_deref().map(str::to_string),
            takeoff_ms: self.takeoff_ms,
            landed_ms: self.landed_ms,
            status: self.status.code(),
            origin: ident(self.origin),
            dest: ident(self.dest),
            max_alt_ft: self.max_alt_ft.map(i64::from),
            dist_km: self.distance_km(),
            last_ms: self.last_ms,
            last_lat: self.last_lat,
            last_lon: self.last_lon,
            last_alt_ft: self.last_alt_ft.map(i64::from),
            touch_and_goes: i64::from(self.touch_and_goes),
        }
    }

    /// `None` for a row with an address or status this code does not know. An airport that
    /// is no longer in the table reads as unknown.
    pub fn from_row(r: FlightRow, now_ms: i64) -> Option<Flight> {
        let status = Status::from_code(r.status)?;
        let alt = |v: Option<i64>| v.and_then(|v| i32::try_from(v).ok());
        Some(Flight {
            icao: Icao(u32::try_from(r.icao).ok()?),
            started_ms: r.started_ms,
            callsign: r.callsign.map(Text::from),
            reg: r.reg.map(Text::from),
            type_code: r.type_code.map(Text::from),
            takeoff_ms: r.takeoff_ms,
            landed_ms: r.landed_ms,
            status,
            origin: r.origin.as_deref().and_then(airports::find),
            dest: r.dest.as_deref().and_then(airports::find),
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
        })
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
        let seen = near.filter(|g| fix.at_ms - g.at_ms <= GAP_MS);
        let rate = fix.tele.vert_rate_fpm().map(i32::from);
        let origin = match near {
            Some(g) => airports::nearest(g.lat, g.lon, GROUND_AIRPORT_KM),
            None if rate.is_some_and(|v| v >= LEVEL_FPM) => low_airport(fix.lat, fix.lon, fix.alt_ft),
            None => None,
        };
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
            origin: origin.map(|(id, _)| id),
            dest: None,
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

    /// Takes a newer fix into the leg.
    fn advance(&mut self, fix: &Fix) {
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
        (self.heard_ms, self.unheard) = (fix.at_ms, false);
    }

    /// Takes the aircraft's names.
    fn name(&mut self, who: &Who) {
        if self.reg.is_none() {
            self.reg = who.reg.map(Text::new);
        }
        if self.type_code.is_none() {
            self.type_code = who.type_code.map(Text::new);
        }
        if who.callsign.is_some() && who.callsign != self.callsign.as_deref() {
            self.callsign = who.callsign.map(Text::new);
            self.renamed = true;
        }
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

    /// The airport the leg's last fix in the air was low by while descending. Not when that
    /// fix is only the one a restart put back.
    fn low_destination(&self) -> Option<AirportId> {
        if self.unheard || self.vert_fpm.is_none_or(|v| v > -LEVEL_FPM) {
            return None;
        }
        low_airport(self.last_lat, self.last_lon, self.last_alt_ft).map(|(id, _)| id)
    }
}

fn low_airport(lat: f64, lon: f64, alt_ft: Option<i32>) -> Option<(AirportId, f64)> {
    alt_ft.filter(|a| *a <= LOW_FT).and_then(|_| airports::nearest(lat, lon, LOW_AIRPORT_KM))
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
}

impl Flights {
    /// The latest leg of an aircraft, if it is airborne or ended in the last `RECENT_MS`.
    pub fn latest(&self, icao: Icao) -> Option<&Flight> {
        self.current.get(&icao).map(|f| &**f)
    }

    /// Every leg held, in no order.
    pub fn all(&self) -> impl Iterator<Item = &Flight> {
        self.current.values().map(|f| &**f).chain(&self.past)
    }

    /// Legs that started in the UTC day of `now_ms`.
    pub fn opened_today(&self, now_ms: i64) -> u32 {
        if now_ms.div_euclid(DAY_MS) == self.day { self.opened } else { 0 }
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
            Status::Landed => f.resumable = false,
            Status::Airborne if f.takeoff_ms.is_some_and(|off| fix.at_ms - off < MIN_AIR_MS) => {}
            Status::Airborne | Status::Lost => {
                let seen = f.status == Status::Airborne && fix.at_ms - f.known_ms(down_from_ms) <= GAP_MS;
                if seen {
                    f.add_distance(fix.lat, fix.lon, fix.at_ms, true);
                    f.landed_ms = Some(fix.at_ms);
                    (f.last_ms, f.last_lat, f.last_lon, f.last_alt_ft) = (fix.at_ms, fix.lat, fix.lon, Some(0));
                } else {
                    f.add_unheard_end(fix.lat, fix.lon, fix.at_ms);
                }
                f.status = Status::Landed;
                f.dest = airports::nearest(fix.lat, fix.lon, GROUND_AIRPORT_KM).map(|(id, _)| id);
                f.resumable = false;
                out.push(f.write());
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
                f.advance(fix);
                f.name(who);
                if f.rename_due(fix.at_ms) {
                    out.push(f.write());
                }
            }
            Act::GoOn { touch_and_go } if flying => {
                let f = self.current.get_mut(&fix.icao).expect("matched");
                (f.status, f.landed_ms, f.dest, f.resumable) = (Status::Airborne, None, None, false);
                f.touch_and_goes += u16::from(touch_and_go);
                f.advance(fix);
                f.name(who);
                out.push(f.write());
            }
            Act::New if flying => {
                // A leg still open here stopped somewhere during the silence.
                if let Some(f) = self.current.get_mut(&fix.icao).filter(|f| f.status == Status::Airborne) {
                    (f.status, f.dest, f.resumable) = (Status::Landed, f.low_destination(), false);
                    out.push(f.write());
                }
                let mut flight = Flight::open(who, ground, fix);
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

    /// Ends the leg of an aircraft that is found parked on the ground at `(lat, lon)` since
    /// `since_ms`, when the leg's last fix is older than that. Nobody heard it land: the leg
    /// ends as `landed`, landing not observed, at the airport it stands at. This is for a
    /// start: a leg was in the air when this code stopped, and other code, which keeps stays
    /// and no legs, saw the aircraft park before this code started again.
    pub fn on_parked(&mut self, icao: Icao, since_ms: i64, lat: f64, lon: f64, out: &mut Vec<Write>) {
        let Some(f) = self.current.get_mut(&icao) else { return };
        if f.status == Status::Landed || since_ms <= f.last_ms {
            return;
        }
        f.add_unheard_end(lat, lon, since_ms);
        f.status = Status::Landed;
        f.dest = airports::nearest(lat, lon, GROUND_AIRPORT_KM).map(|(id, _)| id);
        f.resumable = false;
        out.push(f.write());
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
            f.dest = f.low_destination();
            f.status = if f.dest.is_some() { Status::Landed } else { Status::Lost };
            f.resumable = true;
            out.push(f.write());
        }
        self.current.retain(|_, f| f.status == Status::Airborne || now_ms - f.last_ms <= RECENT_MS);
        self.past.retain(|f| now_ms - f.last_ms <= RECENT_MS);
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
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::model::{FixKind, Report, SourceId, Telemetry, Text};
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
    }

    impl Sim {
        pub(crate) fn new() -> Sim {
            Sim { t: Tracker::new(), writes: Vec::new() }
        }

        pub(crate) fn feed(&mut self, f: Report) {
            let now = f.at_ms + 1_000;
            self.t.ingest(vec![f], now);
            self.writes.extend(self.t.settle(now));
            self.writes.extend(self.t.sweep(now));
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

    /// Stores `before`'s legs, and one of another aircraft that opened at `alive_ms`: the
    /// instance before the restart was still running then. Then restarts at `now`.
    fn restarted(before: &Sim, alive_ms: i64, now: i64) -> Sim {
        let db = testing::open();
        testing::apply(&db, &before.writes);
        let mut other = before.flight_rows().next().unwrap().clone();
        (other.icao, other.started_ms, other.last_ms) = (0x400001, alive_ms, alive_ms);
        testing::apply(&db, &[Write::UpsertFlight { row: Box::new(other), renamed: false }]);
        let rows = testing::flights(&db, store::RESTORE_FLIGHTS, &[&(now - RECENT_MS)]);
        let mut after = Sim::new();
        after.t.flights.restore(rows, 0, now);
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
        let stay = |since_ms: i64, ground: bool| StayRow {
            icao: i64::from(ICAO.0),
            started_ms: since_ms,
            lat: BARCELONA.0,
            lon: BARCELONA.1,
            ground: i64::from(ground),
            last_seen_ms: since_ms + MIN,
            ended_ms: None,
            callsign: None,
            reg: None,
            type_code: None,
            category: None,
            expired: 0,
        };
        let start = |stay: StayRow| {
            let mut after = restarted(&before, T0 + 59 * MIN, parked + 60 * MIN);
            after.t.restore_open_stays(vec![stay]);
            after.writes = after.t.land_parked();
            after
        };
        let after = start(stay(parked, true));
        let row = after.flight_rows().last().unwrap();
        assert_eq!((row.status, row.dest.as_deref(), row.landed_ms), (1, Some("LEBL"), None));
        assert_eq!((row.started_ms, row.origin.as_deref(), row.last_ms), (T0, Some("EGLL"), T0 + MIN));
        let direct = distance_m(HEATHROW.0, HEATHROW.1, BARCELONA.0, BARCELONA.1) / 1000.0;
        assert!((row.dist_km - direct).abs() < 3.0, "{} against {direct}", row.dist_km);
        assert!(!after.latest().resumable);
        // Asked again, it writes nothing.
        let mut after = after;
        assert_eq!(after.t.land_parked(), []);

        // A stay from before the leg's last fix says nothing about where the leg went, and
        // neither does one in the air.
        assert_eq!(start(stay(T0 - MIN, true)).writes, []);
        assert_eq!(start(stay(parked, false)).writes, []);
        assert_eq!(start(stay(T0 - MIN, true)).latest().status, Status::Airborne);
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
        // Barcelona is not heard below 4,000 ft here: the last fix is 2 minutes from touchdown.
        let last = sim.latest().clone();
        assert!(last.last_alt_ft.unwrap() <= 4_000 && last.vert_fpm.unwrap() < -1_000, "{last:?}");
        sim.silence(last.last_ms, last.last_ms + 31 * MIN);
        assert_eq!(sim.rows()[1..], [(0, 1, Some(60), None, name("EGLL"), name("LEBL"))]);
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
}
