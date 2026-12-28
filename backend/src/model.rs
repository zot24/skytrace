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

/// Some of the feeds, in tie-break order. One byte, where a list would be a block.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct SourceSet(u8);

impl SourceSet {
    pub fn insert(&mut self, source: SourceId) {
        self.0 |= 1 << source.index();
    }

    pub fn contains(self, source: SourceId) -> bool {
        self.0 & (1 << source.index()) != 0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn len(self) -> usize {
        self.0.count_ones() as usize
    }

    pub fn iter(self) -> impl Iterator<Item = SourceId> {
        SourceId::ALL.into_iter().filter(move |s| self.contains(*s))
    }
}

impl FromIterator<SourceId> for SourceSet {
    fn from_iter<I: IntoIterator<Item = SourceId>>(sources: I) -> SourceSet {
        let mut set = SourceSet::default();
        sources.into_iter().for_each(|s| set.insert(s));
        set
    }
}

impl fmt::Debug for SourceSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// At most one value for each feed, held in place and read in tie-break order.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PerSource<T>([Option<T>; SourceId::COUNT]);

impl<T: Copy> Default for PerSource<T> {
    fn default() -> Self {
        PerSource([None; SourceId::COUNT])
    }
}

impl<T: Copy> PerSource<T> {
    pub fn set(&mut self, source: SourceId, value: T) {
        self.0[source.index()] = Some(value);
    }

    pub fn get(&self, source: SourceId) -> Option<T> {
        self.0[source.index()]
    }

    pub fn is_empty(&self) -> bool {
        self.0.iter().all(Option::is_none)
    }

    pub fn iter(&self) -> impl Iterator<Item = (SourceId, T)> + '_ {
        SourceId::ALL.into_iter().filter_map(|s| Some((s, self.get(s)?)))
    }
}

impl<T: Copy> FromIterator<(SourceId, T)> for PerSource<T> {
    fn from_iter<I: IntoIterator<Item = (SourceId, T)>>(values: I) -> Self {
        let mut all = PerSource::default();
        values.into_iter().for_each(|(s, v)| all.set(s, v));
        all
    }
}

/// The newest fix of each feed that has reported an aircraft, in tie-break order. Most
/// aircraft are heard by one or two feeds of the four, so only those take room.
#[derive(Clone, Debug, Default)]
pub struct Latest(Vec<Fix>);

impl Latest {
    pub fn get(&self, source: SourceId) -> Option<&Fix> {
        self.0.iter().find(|f| f.source == source)
    }

    /// Keeps `fix` as its feed's newest. False, and nothing kept, when the one held is as
    /// new or newer.
    pub fn put(&mut self, fix: Fix) -> bool {
        match self.0.iter().position(|f| f.source >= fix.source) {
            Some(i) if self.0[i].source == fix.source => {
                if self.0[i].at_ms >= fix.at_ms {
                    return false;
                }
                self.0[i] = fix;
            }
            place => {
                self.0.reserve_exact(1);
                self.0.insert(place.unwrap_or(self.0.len()), fix);
            }
        }
        true
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Fix> {
        self.0.iter()
    }

    /// Drops the fixes of the feeds `keep` refuses.
    pub fn retain(&mut self, keep: impl Fn(SourceId) -> bool) {
        self.0.retain(|f| keep(f.source));
    }

    /// The bytes held on the heap.
    pub fn heap_bytes(&self) -> usize {
        self.0.capacity() * size_of::<Fix>()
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

/// A short text an aircraft is named by: a callsign, a registration, a type code or a
/// category. A tracker holds four for every aircraft and three for every leg, so up to
/// `Text::INLINE` bytes live in the value itself, with no block on the heap. A callsign has
/// at most 8 characters, and the longest registrations about 10. A longer text is kept
/// whole, on the heap.
#[derive(Clone)]
pub struct Text(Repr);

#[derive(Clone)]
enum Repr {
    Inline { len: u8, buf: [u8; Text::INLINE] },
    Heap(Box<str>),
}

impl Text {
    pub const INLINE: usize = 14;

    pub fn new(s: &str) -> Text {
        if s.len() <= Text::INLINE {
            let mut buf = [0; Text::INLINE];
            buf[..s.len()].copy_from_slice(s.as_bytes());
            Text(Repr::Inline { len: s.len() as u8, buf })
        } else {
            Text(Repr::Heap(s.into()))
        }
    }

    pub fn as_str(&self) -> &str {
        match &self.0 {
            // `new` copied these bytes from a `str` and cut nowhere.
            Repr::Inline { len, buf } => std::str::from_utf8(&buf[..usize::from(*len)]).unwrap_or_default(),
            Repr::Heap(s) => s,
        }
    }

    /// The bytes held on the heap: none for a text that fits inline.
    pub fn heap_bytes(&self) -> usize {
        match &self.0 {
            Repr::Inline { .. } => 0,
            Repr::Heap(s) => s.len(),
        }
    }
}

/// A callsign as a feed or a stored row gave it, or `None` when it names nothing. A
/// transponder with no callsign set sends filler: spaces, `00000000`, `@@@@@@@@`, dashes.
/// So a callsign counts only when it has a letter, or a digit other than 0.
pub fn callsign(s: &str) -> Option<Text> {
    let s = s.trim();
    s.bytes().any(|b| b.is_ascii_alphanumeric() && b != b'0').then(|| Text::new(s))
}

impl std::ops::Deref for Text {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl From<&str> for Text {
    fn from(s: &str) -> Text {
        Text::new(s)
    }
}

impl From<String> for Text {
    fn from(s: String) -> Text {
        Text::new(&s)
    }
}

impl PartialEq for Text {
    fn eq(&self, other: &Text) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for Text {}

impl fmt::Debug for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl serde::Serialize for Text {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

/// One position report from one feed, without the names that came with it. A tracker holds
/// one per feed and aircraft and the served one, so it is plain data: no pointer, no block.
#[derive(Clone, Copy, PartialEq, Debug)]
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
    pub tele: Telemetry,
}

/// A row of a feed's reply: a fix, and what the feed calls the aircraft. The tracker keeps
/// the names once per aircraft, not with each feed's fix.
#[derive(Clone, PartialEq, Debug)]
pub struct Report {
    pub fix: Fix,
    pub callsign: Option<Text>,
    pub reg: Option<Text>,
    pub type_code: Option<Text>,
    /// The ADS-B emitter category, such as `A3` or `A7` for a rotorcraft.
    pub category: Option<Text>,
}

impl From<Fix> for Report {
    /// A fix that came with no name.
    fn from(fix: Fix) -> Report {
        Report { fix, callsign: None, reg: None, type_code: None, category: None }
    }
}

impl std::ops::Deref for Report {
    type Target = Fix;

    fn deref(&self) -> &Fix {
        &self.fix
    }
}

impl std::ops::DerefMut for Report {
    fn deref_mut(&mut self) -> &mut Fix {
        &mut self.fix
    }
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

/// ICAO type designators of helicopters, by their first letters: the list the apps draw a
/// helicopter for (`src/kinds.ts`), and the other common ones of adsb.lol's archive.
const ROTORCRAFT: &[&str] = &[
    "R22", "R44", "R66", "B06", "B47", "EC20", "EC30", "H269", "A139", "A169", "A189", "A109", "A119", "EC35", "EC45",
    "EC55", "EC75", "EC25", "H60", "S76", "S92", "S61", "S70", "B412", "B429", "B407", "B505", "B212", "B214", "B222",
    "B230", "B430", "AS50", "AS55", "AS65", "AS32", "AS3B", "AS35", "UH1", "H47", "H53", "H64", "CH47", "MI8", "MI24",
    "MI26", "MI17", "EH10", "NH90", "H225", "H160", "BK17", "B105", "MD52", "MD60", "H500", "EN28", "EN48", "G2CA",
    "EXPL", "LYNX", "PUMA", "GAZL", "ALO2", "ALO3", "LAMA",
];

/// True for a helicopter: by its type code, or by ADS-B emitter category `A7`, rotorcraft.
pub fn is_rotorcraft(type_code: Option<&str>, category: Option<&str>) -> bool {
    category == Some("A7") || type_code.is_some_and(|t| ROTORCRAFT.iter().any(|prefix| t.trim().starts_with(prefix)))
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

/// Great-circle distance in metres, by the haversine formula: for the hundreds and
/// thousands of kilometres to a destination, where `distance_m` is off.
pub fn great_circle_m(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let a = ((p2 - p1) / 2.0).sin().powi(2) + p1.cos() * p2.cos() * ((lon2 - lon1).to_radians() / 2.0).sin().powi(2);
    2.0 * EARTH_RADIUS_M * a.sqrt().min(1.0).asin()
}

/// The initial bearing of the great circle from the first place to the second, in degrees
/// from north, 0 to 360.
pub fn bearing_deg(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let (p1, p2, dlon) = (lat1.to_radians(), lat2.to_radians(), (lon2 - lon1).to_radians());
    let y = dlon.sin() * p2.cos();
    let x = p1.cos() * p2.sin() - p1.sin() * p2.cos() * dlon.cos();
    y.atan2(x).to_degrees().rem_euclid(360.0)
}

/// The place a share of the way along the great circle from the first place to the second.
/// The first place when they are the same.
pub fn along_great_circle(lat1: f64, lon1: f64, lat2: f64, lon2: f64, share: f64) -> (f64, f64) {
    let d = great_circle_m(lat1, lon1, lat2, lon2) / EARTH_RADIUS_M;
    if d < 1e-9 {
        return (lat1, lon1);
    }
    let (a, b) = (((1.0 - share) * d).sin() / d.sin(), (share * d).sin() / d.sin());
    let (p1, l1, p2, l2) = (lat1.to_radians(), lon1.to_radians(), lat2.to_radians(), lon2.to_radians());
    let x = a * p1.cos() * l1.cos() + b * p2.cos() * l2.cos();
    let y = a * p1.cos() * l1.sin() + b * p2.cos() * l2.sin();
    let z = a * p1.sin() + b * p2.sin();
    (z.atan2(x.hypot(y)).to_degrees(), y.atan2(x).to_degrees())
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
    fn a_callsign_of_filler_is_no_callsign() {
        for junk in [
            "",
            " ",
            "        ",
            "00000000",
            "0",
            " 000 ",
            "@@@@@@@@",
            "????????",
            "--------",
            "________",
            "........",
            "0-0 0",
            "\u{0}\u{0}",
        ] {
            assert_eq!(callsign(junk), None, "{junk:?}");
        }
        for (given, kept) in [
            ("RYR922  ", "RYR922"),
            (" N100AB", "N100AB"),
            ("1", "1"),
            ("A0", "A0"),
            ("0001", "0001"),
            ("G-EUYK", "G-EUYK"),
        ] {
            assert_eq!(callsign(given).as_deref(), Some(kept), "{given:?}");
        }
    }

    #[test]
    fn a_text_is_the_same_text_inline_or_on_the_heap() {
        for s in [
            "",
            "A3",
            "RYR922",
            "EI-DYX",
            "Ñ-ÉÀ",
            "12345678901234",
            "123456789012345",
            "a registration longer than any",
        ] {
            let t = Text::new(s);
            assert_eq!((t.as_str(), &*t, t.len()), (s, s, s.len()));
            assert_eq!(t.heap_bytes(), if s.len() <= Text::INLINE { 0 } else { s.len() });
            assert_eq!(t, Text::from(s.to_string()));
            assert_eq!(format!("{t:?}"), format!("{s:?}"));
            assert_eq!(serde_json::to_string(&t).unwrap(), serde_json::to_string(s).unwrap());
        }
        assert_ne!(Text::new("A3"), Text::new("A30"));
        assert_eq!(Some(Text::new("B738")).as_deref(), Some("B738"));
        // Four of them and a fix are what a feed's row is, and none of it needs a block.
        assert!(size_of::<Option<Text>>() <= 24);
    }

    #[test]
    fn the_newest_fix_of_each_feed_is_kept_in_tie_break_order_with_no_room_to_spare() {
        let fix = |source: SourceId, at_ms: i64| Fix {
            source,
            icao: Icao(1),
            at_ms,
            lat: 0.0,
            lon: 0.0,
            alt_ft: None,
            ground: false,
            gs_kt: None,
            track_deg: None,
            kind: FixKind::Adsb,
            epu_m: 10.0,
            tele: Telemetry::default(),
        };
        let mut latest = Latest::default();
        assert_eq!((latest.iter().count(), latest.heap_bytes()), (0, 0));
        assert!(latest.put(fix(SourceId::AdsbLol, 10)));
        assert!(latest.put(fix(SourceId::OpenSky, 5)));
        assert!(latest.put(fix(SourceId::FlyItaly, 7)));
        // As new or older: the one held stays.
        assert!(!latest.put(fix(SourceId::AdsbLol, 10)));
        assert!(!latest.put(fix(SourceId::AdsbLol, 9)));
        assert!(latest.put(fix(SourceId::AdsbLol, 11)));
        let held: Vec<(SourceId, i64)> = latest.iter().map(|f| (f.source, f.at_ms)).collect();
        assert_eq!(held, [(SourceId::OpenSky, 5), (SourceId::AdsbLol, 11), (SourceId::FlyItaly, 7)]);
        assert_eq!(latest.get(SourceId::AdsbLol).map(|f| f.at_ms), Some(11));
        assert_eq!(latest.get(SourceId::AdsbFi), None);
        assert_eq!(latest.heap_bytes(), 3 * size_of::<Fix>());
    }

    #[test]
    fn a_set_of_feeds_and_a_value_per_feed_read_in_tie_break_order() {
        let set: SourceSet = [SourceId::FlyItaly, SourceId::OpenSky, SourceId::FlyItaly].into_iter().collect();
        assert_eq!(set.iter().collect::<Vec<_>>(), [SourceId::OpenSky, SourceId::FlyItaly]);
        assert_eq!((set.len(), set.is_empty(), set.contains(SourceId::AdsbFi)), (2, false, false));
        assert_eq!(format!("{set:?}"), "[OpenSky, FlyItaly]");
        assert!(SourceSet::default().is_empty());
        let each: PerSource<f32> = [(SourceId::AdsbLol, 2.5), (SourceId::OpenSky, 1.0)].into_iter().collect();
        assert_eq!(each.iter().collect::<Vec<_>>(), [(SourceId::OpenSky, 1.0), (SourceId::AdsbLol, 2.5)]);
        assert_eq!((each.get(SourceId::AdsbLol), each.get(SourceId::AdsbFi)), (Some(2.5), None));
        assert!(PerSource::<f32>::default().is_empty() && !each.is_empty());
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
