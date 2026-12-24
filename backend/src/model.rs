//! Shared value types. Nothing here knows about feeds' wire formats or the Workers runtime.

use std::fmt;

/// A 24-bit ICAO aircraft address.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct Icao(pub u32);

impl Icao {
    /// Parses exactly six hex digits, in either case. Addresses that readsb marks as
    /// non-ICAO (`~` prefix) are rejected.
    pub fn parse(s: &str) -> Option<Icao> {
        if s.len() != 6 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(s, 16).ok().map(Icao)
    }
}

impl fmt::Display for Icao {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:06x}", self.0)
    }
}

impl serde::Serialize for Icao {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

/// The feeds, in tie-break order.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum SourceId {
    OpenSky,
    AdsbFi,
    AdsbLol,
    FlyItaly,
}

impl SourceId {
    pub const COUNT: usize = 4;
    pub const ALL: [SourceId; SourceId::COUNT] =
        [SourceId::OpenSky, SourceId::AdsbFi, SourceId::AdsbLol, SourceId::FlyItaly];

    pub fn name(self) -> &'static str {
        match self {
            SourceId::OpenSky => "opensky",
            SourceId::AdsbFi => "adsb.fi",
            SourceId::AdsbLol => "adsb.lol",
            SourceId::FlyItaly => "flyitaly",
        }
    }

    pub fn from_name(s: &str) -> Option<SourceId> {
        SourceId::ALL.into_iter().find(|id| id.name() == s)
    }

    pub fn index(self) -> usize {
        self as usize
    }
}

impl serde::Serialize for SourceId {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.name())
    }
}

/// How the position was obtained.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FixKind {
    Adsb,
    Adsr,
    Mlat,
    Tisb,
    Other,
}

impl FixKind {
    /// Maps readsb's `type` field.
    pub fn from_readsb(t: &str) -> FixKind {
        if t.starts_with("adsb_") {
            FixKind::Adsb
        } else if t.starts_with("adsr_") {
            FixKind::Adsr
        } else if t == "mlat" {
            FixKind::Mlat
        } else if t.starts_with("tisb_") {
            FixKind::Tisb
        } else {
            FixKind::Other
        }
    }

    /// Maps OpenSky's `position_source`.
    pub fn from_opensky(position_source: i64) -> FixKind {
        match position_source {
            0 => FixKind::Adsb,
            2 => FixKind::Mlat,
            _ => FixKind::Other,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            FixKind::Adsb => "adsb",
            FixKind::Adsr => "adsr",
            FixKind::Mlat => "mlat",
            FixKind::Tisb => "tisb",
            FixKind::Other => "other",
        }
    }
}

/// One position report from one feed.
#[derive(Clone, PartialEq, Debug)]
pub struct Fix {
    pub source: SourceId,
    pub icao: Icao,
    /// When the position was measured, in Unix milliseconds.
    pub at_ms: i64,
    pub lat: f64,
    pub lon: f64,
    pub alt_ft: Option<i32>,
    pub ground: bool,
    pub gs_kt: Option<f32>,
    pub track_deg: Option<f32>,
    pub kind: FixKind,
    /// Estimated position uncertainty in metres.
    pub epu_m: f32,
    pub callsign: Option<String>,
    pub reg: Option<String>,
    pub type_code: Option<String>,
    /// The ADS-B emitter category, such as `A3` or `A7` for a rotorcraft.
    pub category: Option<String>,
    pub tele: Telemetry,
}

/// A transponder code: four octal digits, held as the number they read as, so `7700` is
/// `Squawk(7700)`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Squawk(pub u16);

impl Squawk {
    /// Parses exactly four digits from 0 to 7.
    pub fn parse(s: &str) -> Option<Squawk> {
        if s.len() != 4 || !s.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
            return None;
        }
        s.parse().ok().map(Squawk)
    }

    /// What the three emergency codes mean, in readsb's words.
    pub fn emergency(self) -> Option<Emergency> {
        match self.0 {
            7500 => Some(Emergency::Unlawful),
            7600 => Some(Emergency::Nordo),
            7700 => Some(Emergency::General),
            _ => None,
        }
    }
}

impl fmt::Display for Squawk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}", self.0)
    }
}

impl serde::Serialize for Squawk {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

/// The ADS-B emergency status, with readsb's names.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Emergency {
    None,
    General,
    Lifeguard,
    Minfuel,
    Nordo,
    Unlawful,
    Downed,
    Reserved,
}

impl Emergency {
    const ALL: [Emergency; 8] = [
        Emergency::None,
        Emergency::General,
        Emergency::Lifeguard,
        Emergency::Minfuel,
        Emergency::Nordo,
        Emergency::Unlawful,
        Emergency::Downed,
        Emergency::Reserved,
    ];

    /// Maps readsb's `emergency` field. `None` for a value readsb does not send.
    pub fn from_readsb(s: &str) -> Option<Emergency> {
        Emergency::ALL.into_iter().find(|e| e.name() == s)
    }

    pub fn name(self) -> &'static str {
        match self {
            Emergency::None => "none",
            Emergency::General => "general",
            Emergency::Lifeguard => "lifeguard",
            Emergency::Minfuel => "minfuel",
            Emergency::Nordo => "nordo",
            Emergency::Unlawful => "unlawful",
            Emergency::Downed => "downed",
            Emergency::Reserved => "reserved",
        }
    }
}

/// What an aircraft reports besides its position, as one feed gave it with one fix. Every
/// field is `None` when the feed did not send it. The integer fields are narrow because a
/// tracker holds up to five fixes per aircraft.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Telemetry {
    pub squawk: Option<Squawk>,
    pub emergency: Option<Emergency>,
    /// Barometric and geometric vertical rate, in feet per minute.
    pub baro_rate_fpm: Option<i16>,
    pub geom_rate_fpm: Option<i16>,
    /// Geometric (GNSS) altitude in feet.
    pub alt_geom_ft: Option<i32>,
    pub mag_heading: Option<f32>,
    pub true_heading: Option<f32>,
    pub ias_kt: Option<u16>,
    pub tas_kt: Option<u16>,
    pub mach: Option<f32>,
    /// The altitude selected on the autopilot panel, or the flight management system's
    /// when the feed gave only that, in feet.
    pub nav_alt_ft: Option<i32>,
    pub nav_heading: Option<f32>,
    /// Where the wind comes from, in degrees, and its speed.
    pub wind_dir: Option<u16>,
    pub wind_kt: Option<u16>,
    /// Outside and total air temperature, in °C.
    pub oat_c: Option<i8>,
    pub tat_c: Option<i8>,
}

impl Telemetry {
    /// The emergency this aircraft declares: squawk 7500, 7600 or 7700, or else an
    /// emergency status other than `none`.
    pub fn declared(&self) -> Option<Emergency> {
        self.squawk.and_then(Squawk::emergency).or(self.emergency.filter(|e| *e != Emergency::None))
    }

    /// The vertical rate in feet per minute: barometric, or else geometric.
    pub fn vert_rate_fpm(&self) -> Option<i16> {
        self.baro_rate_fpm.or(self.geom_rate_fpm)
    }

    /// Takes the squawk and emergency status from `other` where this has none.
    pub fn fill_codes(&mut self, other: &Telemetry) {
        self.squawk = self.squawk.or(other.squawk);
        self.emergency = self.emergency.or(other.emergency);
    }

    /// Takes every other field from `other` where this has none.
    pub fn fill_flight(&mut self, other: &Telemetry) {
        self.baro_rate_fpm = self.baro_rate_fpm.or(other.baro_rate_fpm);
        self.geom_rate_fpm = self.geom_rate_fpm.or(other.geom_rate_fpm);
        self.alt_geom_ft = self.alt_geom_ft.or(other.alt_geom_ft);
        self.mag_heading = self.mag_heading.or(other.mag_heading);
        self.true_heading = self.true_heading.or(other.true_heading);
        self.ias_kt = self.ias_kt.or(other.ias_kt);
        self.tas_kt = self.tas_kt.or(other.tas_kt);
        self.mach = self.mach.or(other.mach);
        self.nav_alt_ft = self.nav_alt_ft.or(other.nav_alt_ft);
        self.nav_heading = self.nav_heading.or(other.nav_heading);
        self.wind_dir = self.wind_dir.or(other.wind_dir);
        self.wind_kt = self.wind_kt.or(other.wind_kt);
        self.oat_c = self.oat_c.or(other.oat_c);
        self.tat_c = self.tat_c.or(other.tat_c);
    }
}

/// What kind of thing sends under an address. Feeds list airport vehicles and fixed
/// transmitters next to aircraft.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    Aircraft,
    /// A surface vehicle: a tug, a fire engine, a follow-me car.
    Vehicle,
    /// A fixed transmitter, such as one on a tower or an obstacle.
    Obstacle,
}

impl Class {
    /// From the type code and the ADS-B emitter category. readsb's aircraft database gives
    /// ground vehicles the type `GND` and tower transmitters `TWR`. Category `C1` is a
    /// surface emergency vehicle, `C2` a surface service vehicle, and `C3` to `C5` are
    /// point, cluster and line obstacles. Either one decides, so a vehicle that sends no
    /// category or is missing from the database is still found by the other.
    pub fn of(type_code: Option<&str>, category: Option<&str>) -> Class {
        match (type_code, category) {
            (Some("TWR"), _) | (_, Some("C3" | "C4" | "C5")) => Class::Obstacle,
            (Some("GND"), _) | (_, Some("C1" | "C2")) => Class::Vehicle,
            _ => Class::Aircraft,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Class::Aircraft => "aircraft",
            Class::Vehicle => "vehicle",
            Class::Obstacle => "obstacle",
        }
    }
}

/// Position uncertainty in metres. NACp is the 95% containment radius that an ADS-B
/// transmitter reports for its own position, so it is only trusted for ADS-B and ADS-R.
/// Under GPS jamming NACp drops to 0, which lets an MLAT fix win.
pub fn epu_m(kind: FixKind, nac_p: Option<u8>) -> f32 {
    if matches!(kind, FixKind::Adsb | FixKind::Adsr) {
        let from_nac = match nac_p {
            Some(0 | 1) => Some(18_520.0),
            Some(2) => Some(7_408.0),
            Some(3) => Some(3_704.0),
            Some(4) => Some(1_852.0),
            Some(5) => Some(926.0),
            Some(6) => Some(556.0),
            Some(7) => Some(185.0),
            Some(8) => Some(93.0),
            Some(9) => Some(30.0),
            Some(10) => Some(10.0),
            Some(11) => Some(3.0),
            _ => None,
        };
        if let Some(m) = from_nac {
            return m;
        }
    }
    match kind {
        FixKind::Adsb | FixKind::Adsr => 100.0,
        FixKind::Mlat => 250.0,
        FixKind::Tisb => 500.0,
        FixKind::Other => 1_000.0,
    }
}

/// `[minLon, minLat, maxLon, maxLat]`.
pub type Bbox = [f64; 4];

pub const EARTH_RADIUS_M: f64 = 6_371_008.8;
pub const MPS_PER_KT: f64 = 0.514_444;

/// Equirectangular distance in metres. Accurate to well under 1% at the few-kilometre
/// scales where it is used.
pub fn distance_m(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let mut dlon = lon2 - lon1;
    if dlon > 180.0 {
        dlon -= 360.0;
    } else if dlon < -180.0 {
        dlon += 360.0;
    }
    let x = dlon.to_radians() * ((lat1 + lat2) / 2.0).to_radians().cos();
    let y = (lat2 - lat1).to_radians();
    EARTH_RADIUS_M * x.hypot(y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icao_round_trips_as_lowercase_hex() {
        let icao = Icao::parse("45CF24").unwrap();
        assert_eq!(icao, Icao(0x45cf24));
        assert_eq!(icao.to_string(), "45cf24");
        assert_eq!(Icao(0xab).to_string(), "0000ab");
    }

    #[test]
    fn icao_rejects_non_icao_and_malformed() {
        assert_eq!(Icao::parse("~45cf24"), None);
        assert_eq!(Icao::parse("~45cf2"), None);
        assert_eq!(Icao::parse("45cf2"), None);
        assert_eq!(Icao::parse("45cf245"), None);
        assert_eq!(Icao::parse("45cg24"), None);
        assert_eq!(Icao::parse("+45cf2"), None);
    }

    #[test]
    fn source_names() {
        for id in SourceId::ALL {
            assert_eq!(SourceId::from_name(id.name()), Some(id));
        }
        assert_eq!(SourceId::AdsbFi.name(), "adsb.fi");
    }

    #[test]
    fn readsb_and_opensky_kinds() {
        assert_eq!(FixKind::from_readsb("adsb_icao"), FixKind::Adsb);
        assert_eq!(FixKind::from_readsb("adsb_icao_nt"), FixKind::Adsb);
        assert_eq!(FixKind::from_readsb("adsr_icao"), FixKind::Adsr);
        assert_eq!(FixKind::from_readsb("mlat"), FixKind::Mlat);
        assert_eq!(FixKind::from_readsb("tisb_trackfile"), FixKind::Tisb);
        assert_eq!(FixKind::from_readsb("mode_s"), FixKind::Other);
        assert_eq!(FixKind::from_opensky(0), FixKind::Adsb);
        assert_eq!(FixKind::from_opensky(2), FixKind::Mlat);
        assert_eq!(FixKind::from_opensky(1), FixKind::Other);
        assert_eq!(FixKind::from_opensky(3), FixKind::Other);
    }

    #[test]
    fn epu_follows_nacp_then_kind_defaults() {
        let table = [
            (0, 18_520.0),
            (1, 18_520.0),
            (2, 7_408.0),
            (3, 3_704.0),
            (4, 1_852.0),
            (5, 926.0),
            (6, 556.0),
            (7, 185.0),
            (8, 93.0),
            (9, 30.0),
            (10, 10.0),
            (11, 3.0),
        ];
        for (nac, m) in table {
            assert_eq!(epu_m(FixKind::Adsb, Some(nac)), m, "nac_p {nac}");
            assert_eq!(epu_m(FixKind::Adsr, Some(nac)), m, "nac_p {nac}");
        }
        assert_eq!(epu_m(FixKind::Adsb, None), 100.0);
        assert_eq!(epu_m(FixKind::Adsb, Some(12)), 100.0);
        assert_eq!(epu_m(FixKind::Mlat, Some(11)), 250.0);
        assert_eq!(epu_m(FixKind::Tisb, None), 500.0);
        assert_eq!(epu_m(FixKind::Other, Some(11)), 1_000.0);
    }

    #[test]
    fn squawks_and_emergencies() {
        assert_eq!(Squawk::parse("7700"), Some(Squawk(7700)));
        assert_eq!(Squawk::parse("0237").unwrap().to_string(), "0237");
        for bad in ["770", "77000", "7800", "77 0", "-700", ""] {
            assert_eq!(Squawk::parse(bad), None, "{bad}");
        }
        let with = |squawk: &str, emergency: Option<Emergency>| {
            Telemetry { squawk: Squawk::parse(squawk), emergency, ..Telemetry::default() }.declared()
        };
        assert_eq!(with("7500", None), Some(Emergency::Unlawful));
        assert_eq!(with("7600", Some(Emergency::None)), Some(Emergency::Nordo));
        assert_eq!(with("7700", Some(Emergency::None)), Some(Emergency::General));
        assert_eq!(with("2000", Some(Emergency::Lifeguard)), Some(Emergency::Lifeguard));
        assert_eq!(with("2000", Some(Emergency::None)), None);
        assert_eq!(with("7777", None), None);
        for e in Emergency::ALL {
            assert_eq!(Emergency::from_readsb(e.name()), Some(e));
        }
        assert_eq!(Emergency::from_readsb("mayday"), None);
    }

    #[test]
    fn vehicles_and_obstacles_are_told_from_aircraft() {
        assert_eq!(Class::of(Some("A320"), Some("A3")), Class::Aircraft);
        assert_eq!(Class::of(None, None), Class::Aircraft);
        assert_eq!(Class::of(Some("GND"), None), Class::Vehicle);
        assert_eq!(Class::of(None, Some("C1")), Class::Vehicle);
        assert_eq!(Class::of(None, Some("C2")), Class::Vehicle);
        assert_eq!(Class::of(Some("TWR"), None), Class::Obstacle);
        assert_eq!(Class::of(None, Some("C3")), Class::Obstacle);
        assert_eq!(Class::of(Some("GND"), Some("C3")), Class::Obstacle);
        // B categories are gliders, balloons and drones, and C0 says nothing.
        assert_eq!(Class::of(None, Some("B1")), Class::Aircraft);
        assert_eq!(Class::of(None, Some("C0")), Class::Aircraft);
    }

    #[test]
    fn distance_handles_the_antimeridian() {
        let d = distance_m(0.0, 179.999, 0.0, -179.999);
        assert!((d - 222.4).abs() < 1.0, "{d}");
        let one_deg_lat = distance_m(10.0, 5.0, 11.0, 5.0);
        assert!((one_deg_lat - 111_195.0).abs() < 10.0, "{one_deg_lat}");
    }
}
