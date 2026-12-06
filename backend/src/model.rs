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
    fn distance_handles_the_antimeridian() {
        let d = distance_m(0.0, 179.999, 0.0, -179.999);
        assert!((d - 222.4).abs() < 1.0, "{d}");
        let one_deg_lat = distance_m(10.0, 5.0, 11.0, 5.0);
        assert!((one_deg_lat - 111_195.0).abs() < 10.0, "{one_deg_lat}");
    }
}
