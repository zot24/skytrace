//! The boundary with the feeds: URLs, wire formats, cadence and backoff. Parsers are pure.

use std::fmt;

use serde::de::{DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Visitor};

use crate::model::{self, Emergency, Fix, FixKind, Icao, MPS_PER_KT, Report, SourceId, Squawk, Telemetry, Text, epu_m};

/// Sent with every request. FlyItalyADSB's Cloudflare blocks requests without a user agent.
pub const USER_AGENT: &str = "skytrace-backend (github.com/zot24/skytrace)";
pub const FETCH_TIMEOUT_MS: i64 = 10_000;
pub const OPENSKY_TOKEN_URL: &str =
    "https://auth.opensky-network.org/auth/realms/opensky-network/protocol/openid-connect/token";
/// A cached OpenSky token is replaced this long before it expires.
pub const TOKEN_EARLY_MS: i64 = 60_000;

/// readsb rows whose position is older than this are dropped at the parser.
pub(crate) const MAX_SEEN_POS_S: f64 = 60.0;
pub(crate) const FT_PER_M: f64 = 3.280_84;

/// Cron ticks drift by a second or two. Without this slack a source due every 120 s
/// would slip to 180 s whenever a tick starts a little early.
pub const DUE_SLACK_MS: i64 = 5_000;
const BACKOFF_BASE_MS: i64 = 60_000;
const BACKOFF_CAP_MS: i64 = 30 * 60_000;
/// After a first `429` a feed with a `rate_pause_ms` goes on in the same tick, with its gap
/// this many times as wide for `RATE_EASE_MS`. A `429` in that time is a repeated one.
const RATE_EASE_GAP: i64 = 2;
const RATE_EASE_MS: i64 = 30_000;
/// A `Retry-After` longer than this ends the round, as any other failure does.
const RATE_PAUSE_MAX_MS: i64 = 10_000;
const DAY_MS: i64 = 24 * 3_600_000;
/// A feed that reports its monthly use stops for the rest of the month once the use
/// reaches this share of its quota, in percent.
const QUOTA_STOP_PERCENT: u64 = 95;
/// A feed that reports what is left of its rate window stops for the rest of that window once
/// this share of the window is left, in percent.
const RATE_STOP_PERCENT: u64 = 2;
/// adsb.lol's daily requests without a key, and the share of a day's quota the schedule
/// spends, in percent: 480 of 500, one call every 180 s.
pub const ADSBLOL_DAILY: u64 = 500;
const DAILY_SPEND_PERCENT: u64 = 96;
/// adsb.lol's feeder tier allows 2 GB a day beside its 7,200 requests. Its page does not say
/// whether that counts the reply as sent or as read, so the reply is counted as read, the
/// larger, and adsb.lol gets no call for the rest of 24 hours once 96% of it is used.
const ADSBLOL_BYTES_DAY: u64 = 2_000_000_000 / 100 * DAILY_SPEND_PERCENT;
/// A follower's call that takes longer than this ends the follower's round for the tick,
/// while its lead still has calls to make. The lead's calls are 1.25 s apart and the tick
/// has 53 s for 40 of them, so every second a follower takes beyond that gap is a lead call
/// dropped at the end of the tick.
pub const FOLLOWER_SLOW_MS: i64 = 2_500;
/// The most adsb.lol calls in one tick, whatever the quota, so a tick still ends in a minute.
const ADSBLOL_MAX_CALLS: u64 = 12;
const TICKS_PER_DAY: u64 = 1_440;
const TICK_MS: i64 = 60_000;
/// A provider's month may turn later than the UTC one. In the first days of a UTC month a
/// feed whose quota still reads as spent tries again the next UTC day, not the next month.
const QUOTA_RETRY_DAILY_DAYS: i64 = 3;

/// Seeds for exploring, as `(lat, lon)`: the busiest regions. Same grid as `worker/index.ts`.
#[rustfmt::skip]
pub const TILES: [(f64, f64); 40] = [
    (40.6, -73.8), (33.6, -84.4), (41.9, -87.6), (32.9, -97.0), (39.8, -104.7),
    (34.0, -118.2), (47.5, -122.3), (25.8, -80.3), (43.7, -79.4), (61.2, -150.0),
    (21.3, -157.9), (19.4, -99.1), (4.7, -74.1), (-23.4, -46.6), (-34.8, -58.4),
    (51.5, -0.5), (50.0, 8.6), (41.9, 12.5), (40.4, -3.7), (59.3, 18.1),
    (55.8, 37.6), (41.0, 29.0), (25.3, 55.4), (30.1, 31.4), (-26.1, 28.2),
    (1.4, 103.8), (13.7, 100.5), (28.6, 77.2), (19.1, 72.9), (31.2, 121.5),
    (39.9, 116.4), (22.3, 114.2), (35.7, 139.8), (37.6, 127.0), (-33.9, 151.2),
    (-37.7, 145.0), (52.0, -30.0), (48.0, -15.0), (30.0, -45.0), (20.0, 160.0),
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Coverage {
    /// One call returns the whole world.
    World,
    /// Each call returns the aircraft within `radius_km` of a centre that `aim` picks.
    Circles { radius_km: f64 },
}

pub struct SourceSpec {
    pub id: SourceId,
    /// The request URL for a centre and a radius in km. A world source ignores both.
    make_url: fn((f64, f64), f64) -> String,
    pub parse: fn(&str) -> Result<Vec<Report>, FeedError>,
    /// Resolution of the feed's position timestamps.
    pub time_resolution_ms: i64,
    pub coverage: Coverage,
    /// Minimum time between the start of one round and the next.
    pub every_ms: i64,
    /// Minimum time between request starts inside one round.
    pub gap_ms: i64,
    /// Minimum time from the first byte of a reply to the next request's start, or 0 for
    /// none. The feed had the request by the time it answered, so this is the least time
    /// between two requests as the feed sees them, however long either took to get there.
    pub reply_gap_ms: i64,
    /// How long the round pauses after a first `429` that names no wait, or 0 when a `429`
    /// ends the round like any other failure. See `Scheduler::record`.
    pub rate_pause_ms: i64,
    /// Calls per round.
    pub calls: usize,
    /// The source whose calls this one is spread between, and whose latest centre it reuses.
    pub follows: Option<SourceId>,
    /// Every how many calls one may go to a place someone is watching now, or 0 for never.
    /// See `aim::ActiveView`.
    pub view_every: usize,
}

impl SourceSpec {
    /// `centre` is `None` only for a world source.
    pub fn url(&self, centre: Option<(f64, f64)>) -> String {
        let radius_km = match self.coverage {
            Coverage::Circles { radius_km } => radius_km,
            Coverage::World => 0.0,
        };
        (self.make_url)(centre.unwrap_or_default(), radius_km)
    }

    /// A disabled source gets no calls: one named in `DISABLED_FEEDS`, or one without its key.
    pub fn enabled(&self, cfg: &Config) -> bool {
        !cfg.disabled[self.id.index()]
            && match self.id {
                SourceId::FlyItaly => cfg.flyitaly_key,
                _ => true,
            }
    }
}

fn nautical_miles(km: f64) -> i64 {
    (km / 1.852).round() as i64
}

/// Indexed by `SourceId::index()`.
pub static SOURCES: [SourceSpec; SourceId::COUNT] = [
    SourceSpec {
        id: SourceId::OpenSky,
        make_url: |_, _| "https://opensky-network.org/api/states/all".to_string(),
        parse: parse_opensky,
        time_resolution_ms: 1_000,
        coverage: Coverage::World,
        every_ms: OPENSKY_ANON_EVERY_MS,
        gap_ms: 0,
        reply_gap_ms: 0,
        rate_pause_ms: 0,
        calls: 1,
        follows: None,
        view_every: 0,
    },
    // 250 nm, the most adsb.fi and adsb.lol allow. adsb.fi allows one request a second and
    // counts it where it arrives. A request that travels 250 ms faster than the one before
    // arrives that much closer to it, so the starts are 1.25 s apart, and a start is also 1 s
    // after the last reply began. 40 calls take 39 gaps, 48.75 s, inside the tick's 53 s.
    // Every second call after the first may go to a place someone is watching now.
    SourceSpec {
        id: SourceId::AdsbFi,
        make_url: |(lat, lon), km| {
            format!("https://opendata.adsb.fi/api/v3/lat/{lat}/lon/{lon}/dist/{}", nautical_miles(km))
        },
        parse: parse_adsbfi,
        time_resolution_ms: 100,
        coverage: Coverage::Circles { radius_km: 463.0 },
        every_ms: 0,
        gap_ms: 1_250,
        reply_gap_ms: 1_000,
        rate_pause_ms: 5_000,
        calls: 40,
        follows: None,
        view_every: 2,
    },
    // One call every 180 s is 480 of the 500 a day without a key. `round` raises the calls with
    // the quota a key gives. From its second call on, every second one may go to a watched place
    // that no feed covered lately, which matters when adsb.fi is off.
    SourceSpec {
        id: SourceId::AdsbLol,
        make_url: |(lat, lon), km| format!("https://api.adsb.lol/v2/point/{lat}/{lon}/{}", nautical_miles(km)),
        parse: parse_adsblol,
        time_resolution_ms: 100,
        coverage: Coverage::Circles { radius_km: 463.0 },
        every_ms: 180_000,
        gap_ms: 1_000,
        reply_gap_ms: 0,
        rate_pause_ms: 0,
        calls: 1,
        follows: Some(SourceId::AdsbFi),
        view_every: 2,
    },
    // The Free plan allows 30 calls a minute, 300,000 a month, and 500 km. 5 calls a tick are
    // 223,200 in a 31-day month, which leaves room under the quota for restarts and tests. Only enabled when FLYITALY_API_KEY is set. Each call goes to
    // a watched place that is due, if there is one, and follows adsb.fi otherwise.
    SourceSpec {
        id: SourceId::FlyItaly,
        make_url: |(lat, lon), km| format!("https://api.flyitalyadsb.com/v2/lat/{lat}/lon/{lon}/dist/{km}"),
        parse: parse_flyitaly,
        // Measured against adsb.fi over New York, Tokyo and Frankfurt: the same aircraft sit
        // 0.3 to 0.6 s behind along their track and 0 to 4 m off across it, so its position
        // times are that much later than the positions. 1.2 s covers 0.6 s either way.
        time_resolution_ms: 1_200,
        coverage: Coverage::Circles { radius_km: 500.0 },
        every_ms: 0,
        gap_ms: 2_000,
        reply_gap_ms: 0,
        rate_pause_ms: 0,
        calls: 5,
        follows: Some(SourceId::AdsbFi),
        view_every: 1,
    },
];

const OPENSKY_AUTH_EVERY_MS: i64 = 120_000;
const OPENSKY_ANON_EVERY_MS: i64 = 900_000;

pub fn spec(id: SourceId) -> &'static SourceSpec {
    &SOURCES[id.index()]
}

#[derive(Clone, PartialEq, Debug)]
pub enum FeedError {
    Json(String),
    Shape(&'static str),
}

impl fmt::Display for FeedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FeedError::Json(e) => write!(f, "bad JSON: {e}"),
            FeedError::Shape(e) => write!(f, "unexpected shape: {e}"),
        }
    }
}

/// The unit of a readsb body's `now`, which differs between feeds.
#[derive(Clone, Copy)]
pub(crate) enum NowUnit {
    Millis,
    Seconds,
}

pub fn parse_adsbfi(body: &str) -> Result<Vec<Report>, FeedError> {
    parse_readsb(SourceId::AdsbFi, NowUnit::Millis, body)
}

pub fn parse_adsblol(body: &str) -> Result<Vec<Report>, FeedError> {
    parse_readsb(SourceId::AdsbLol, NowUnit::Millis, body)
}

pub fn parse_flyitaly(body: &str) -> Result<Vec<Report>, FeedError> {
    parse_readsb(SourceId::FlyItaly, NowUnit::Seconds, body)
}

// The parsers read a reply as a stream: each row becomes a `Report` as it is read, and
// nothing else of the reply is kept. A reply of 20,000 aircraft is 7 MB of text, and read
// into a `serde_json::Value` first it held about 77 MB more for the length of the parse.
// What a reply means is unchanged, and `feeds_value` holds the first parsers to say what
// that is: a field of the wrong type is a field left out, a row that is not an object is
// skipped, and of two fields with one name the last counts.

/// One JSON value as a parser reads it: a number of the kind `serde_json` found, a string
/// turned into `T` where it stood, or anything else, read through and dropped.
enum Scalar<T> {
    Unsigned(u64),
    Signed(i64),
    Float(f64),
    Bool(bool),
    Text(T),
    Other,
}

impl<T> Scalar<T> {
    fn num(&self) -> Option<f64> {
        match *self {
            Scalar::Unsigned(n) => Some(n as f64),
            Scalar::Signed(n) => Some(n as f64),
            Scalar::Float(x) => Some(x),
            _ => None,
        }
        .filter(|x| x.is_finite())
    }

    /// The number when it was written as a whole number that an `i64` holds.
    fn int(&self) -> Option<i64> {
        match *self {
            Scalar::Unsigned(n) => i64::try_from(n).ok(),
            Scalar::Signed(n) => Some(n),
            _ => None,
        }
    }

    fn text(self) -> Option<T> {
        match self {
            Scalar::Text(t) => Some(t),
            _ => None,
        }
    }
}

// A value that is not kept is still read as closely as one that is, and not skipped with
// `IgnoredAny`: skipping passes a number too large for an `f64` and a broken escape in a
// string, which the first parsers refused with the whole reply.

fn drain_seq<'de, A: SeqAccess<'de>>(mut seq: A) -> Result<(), A::Error> {
    while seq.next_element_seed(Read(no_text))?.is_some() {}
    Ok(())
}

fn drain_map<'de, A: MapAccess<'de>>(mut map: A) -> Result<(), A::Error> {
    while map.next_key_seed(Key(&[]))?.is_some() {
        map.next_value_seed(Read(no_text))?;
    }
    Ok(())
}

/// The `Visitor` methods for the JSON values a visitor has no use for. Each reads the value
/// to its end and gives `$other`.
macro_rules! other_values {
    ($other:expr, scalars) => {
        fn visit_bool<E: Error>(self, _: bool) -> Result<Self::Value, E> {
            Ok($other)
        }

        fn visit_u64<E: Error>(self, _: u64) -> Result<Self::Value, E> {
            Ok($other)
        }

        fn visit_i64<E: Error>(self, _: i64) -> Result<Self::Value, E> {
            Ok($other)
        }

        fn visit_f64<E: Error>(self, _: f64) -> Result<Self::Value, E> {
            Ok($other)
        }

        fn visit_str<E: Error>(self, _: &str) -> Result<Self::Value, E> {
            Ok($other)
        }
    };
    ($other:expr, null) => {
        fn visit_unit<E: Error>(self) -> Result<Self::Value, E> {
            Ok($other)
        }
    };
    ($other:expr, seq) => {
        fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
            drain_seq(seq).map(|()| $other)
        }
    };
    ($other:expr, map) => {
        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
            drain_map(map).map(|()| $other)
        }
    };
    ($other:expr, $($kind:ident),+) => {
        $(other_values!($other, $kind);)+
    };
}

/// Reads one value as a `Scalar`, giving a string to `F`.
struct Read<F>(F);

impl<'de, T, F: FnOnce(&str) -> T> DeserializeSeed<'de> for Read<F> {
    type Value = Scalar<T>;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Scalar<T>, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de, T, F: FnOnce(&str) -> T> Visitor<'de> for Read<F> {
    type Value = Scalar<T>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any value")
    }

    fn visit_bool<E: Error>(self, v: bool) -> Result<Scalar<T>, E> {
        Ok(Scalar::Bool(v))
    }

    fn visit_u64<E: Error>(self, v: u64) -> Result<Scalar<T>, E> {
        Ok(Scalar::Unsigned(v))
    }

    fn visit_i64<E: Error>(self, v: i64) -> Result<Scalar<T>, E> {
        Ok(Scalar::Signed(v))
    }

    fn visit_f64<E: Error>(self, v: f64) -> Result<Scalar<T>, E> {
        Ok(Scalar::Float(v))
    }

    fn visit_str<E: Error>(self, v: &str) -> Result<Scalar<T>, E> {
        Ok(Scalar::Text((self.0)(v)))
    }

    other_values!(Scalar::Other, null, seq, map);
}

/// A string with something in it besides spaces, without the spaces round it.
fn named(s: &str) -> Option<Text> {
    let s = s.trim();
    (!s.is_empty()).then(|| Text::new(s))
}

/// For a value whose text is not read.
fn no_text(_: &str) {}

/// The value of a map's entry, when it is a number.
fn number<'de, A: MapAccess<'de>>(map: &mut A) -> Result<Option<f64>, A::Error> {
    Ok(map.next_value_seed(Read(no_text))?.num())
}

/// A key of a JSON object, as one of `KEYS` or none of them. Reading it allocates nothing.
struct Key<const N: usize>(&'static [&'static str; N]);

impl<'de, const N: usize> DeserializeSeed<'de> for Key<N> {
    type Value = Option<usize>;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Option<usize>, D::Error> {
        d.deserialize_str(self)
    }
}

impl<'de, const N: usize> Visitor<'de> for Key<N> {
    type Value = Option<usize>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a key")
    }

    fn visit_str<E: Error>(self, v: &str) -> Result<Option<usize>, E> {
        Ok(self.0.iter().position(|k| *k == v))
    }
}

/// What a reply had under the name of its rows.
#[derive(Default)]
enum Rows<R> {
    #[default]
    Missing,
    Null,
    NotAnArray,
    Array(Vec<R>),
}

/// Reads an array of rows, each through a copy of the seed `S`, which gives `None` for a
/// row to leave out.
struct ReadRows<S>(S);

impl<'de, R, S: DeserializeSeed<'de, Value = Option<R>> + Copy> DeserializeSeed<'de> for ReadRows<S> {
    type Value = Rows<R>;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Rows<R>, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de, R, S: DeserializeSeed<'de, Value = Option<R>> + Copy> Visitor<'de> for ReadRows<S> {
    type Value = Rows<R>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any value")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Rows<R>, A::Error> {
        let mut rows = Vec::new();
        while let Some(row) = seq.next_element_seed(self.0)? {
            rows.extend(row);
        }
        Ok(Rows::Array(rows))
    }

    other_values!(Rows::Null, null);
    other_values!(Rows::NotAnArray, scalars, map);
}

fn parsed<'de, S: DeserializeSeed<'de>>(seed: S, body: &'de str) -> Result<S::Value, FeedError> {
    let mut de = serde_json::Deserializer::from_str(body);
    let doc = seed.deserialize(&mut de).map_err(|e| FeedError::Json(e.to_string()))?;
    de.end().map_err(|e| FeedError::Json(e.to_string()))?;
    Ok(doc)
}

/// A readsb row's fix, and how long before the reply's `now` its position was heard, in
/// seconds. `now` may come after the rows in the reply, so the fix gets its time last.
type ReadsbReport = (Report, f64);

fn parse_readsb(source: SourceId, unit: NowUnit, body: &str) -> Result<Vec<Report>, FeedError> {
    let doc = parsed(ReadsbDoc(source), body)?;
    let now = doc.now.ok_or(FeedError::Shape("no `now`"))?;
    let now = match unit {
        NowUnit::Millis => now,
        NowUnit::Seconds => now * 1000.0,
    };
    let rows = match (doc.ac, doc.aircraft) {
        (Rows::Missing, Rows::Missing) => return Err(FeedError::Shape("no `ac` array")),
        (Rows::Missing, rows) | (rows, _) => rows,
    };
    let rows = match rows {
        Rows::Array(rows) => rows,
        Rows::Null => Vec::new(),
        Rows::NotAnArray | Rows::Missing => return Err(FeedError::Shape("`ac` is not an array")),
    };
    Ok(rows
        .into_iter()
        .map(|(mut report, seen_pos)| {
            report.fix.at_ms = (now - seen_pos * 1000.0).round() as i64;
            report
        })
        .collect())
}

/// The parts of a readsb reply that are read.
#[derive(Default)]
struct ReadsbReply {
    now: Option<f64>,
    ac: Rows<ReadsbReport>,
    aircraft: Rows<ReadsbReport>,
}

struct ReadsbDoc(SourceId);

impl<'de> DeserializeSeed<'de> for ReadsbDoc {
    type Value = ReadsbReply;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<ReadsbReply, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for ReadsbDoc {
    type Value = ReadsbReply;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any value")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<ReadsbReply, A::Error> {
        let mut doc = ReadsbReply::default();
        while let Some(key) = map.next_key_seed(Key(&["now", "ac", "aircraft"]))? {
            match key {
                Some(0) => doc.now = number(&mut map)?,
                Some(1) => doc.ac = map.next_value_seed(ReadRows(ReadsbRow(self.0)))?,
                Some(2) => doc.aircraft = map.next_value_seed(ReadRows(ReadsbRow(self.0)))?,
                _ => {
                    map.next_value_seed(Read(no_text))?;
                }
            }
        }
        Ok(doc)
    }

    other_values!(ReadsbReply::default(), scalars, null, seq);
}

/// The fields of a readsb row that are numbers and nothing else, in the order of `Num`.
const READSB_NUMBERS: [&str; 20] = [
    "lat",
    "lon",
    "seen_pos",
    "alt_geom",
    "gs",
    "track",
    "true_heading",
    "baro_rate",
    "geom_rate",
    "mag_heading",
    "ias",
    "tas",
    "mach",
    "nav_altitude_mcp",
    "nav_altitude_fms",
    "nav_heading",
    "wd",
    "ws",
    "oat",
    "tat",
];

/// The other fields of a readsb row that are read, after the numbers.
const READSB_KEYS: [&str; 30] = {
    let others = ["hex", "type", "nac_p", "alt_baro", "flight", "r", "t", "category", "squawk", "emergency"];
    let mut keys = [""; 30];
    let mut i = 0;
    while i < 30 {
        keys[i] = if i < 20 { READSB_NUMBERS[i] } else { others[i - 20] };
        i += 1;
    }
    keys
};

#[derive(Clone, Copy)]
struct ReadsbRow(SourceId);

impl<'de> DeserializeSeed<'de> for ReadsbRow {
    type Value = Option<ReadsbReport>;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Option<ReadsbReport>, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for ReadsbRow {
    type Value = Option<ReadsbReport>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any value")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Option<ReadsbReport>, A::Error> {
        let mut n = [None; READSB_NUMBERS.len()];
        let (mut icao, mut kind, mut nac_p) = (None, FixKind::Other, None);
        let (mut ground, mut alt_baro) = (false, None);
        let (mut callsign, mut reg, mut type_code, mut category) = (None, None, None, None);
        let (mut squawk, mut emergency) = (None, None);
        while let Some(key) = map.next_key_seed(Key(&READSB_KEYS))? {
            match key {
                Some(i) if i < n.len() => n[i] = number(&mut map)?,
                Some(20) => icao = map.next_value_seed(Read(Icao::parse))?.text().flatten(),
                Some(21) => {
                    kind = map.next_value_seed(Read(FixKind::from_readsb))?.text().unwrap_or(FixKind::Other);
                }
                Some(22) => {
                    nac_p = match map.next_value_seed(Read(no_text))? {
                        Scalar::Unsigned(n) => u8::try_from(n).ok(),
                        _ => None,
                    };
                }
                Some(23) => {
                    let v = map.next_value_seed(Read(|s: &str| s == "ground"))?;
                    alt_baro = v.num();
                    ground = v.text() == Some(true);
                }
                Some(24) => callsign = map.next_value_seed(Read(model::callsign))?.text().flatten(),
                Some(25) => reg = map.next_value_seed(Read(named))?.text().flatten(),
                Some(26) => type_code = map.next_value_seed(Read(named))?.text().flatten(),
                Some(27) => category = map.next_value_seed(Read(named))?.text().flatten(),
                Some(28) => squawk = map.next_value_seed(Read(Squawk::parse))?.text().flatten(),
                Some(29) => emergency = map.next_value_seed(Read(Emergency::from_readsb))?.text().flatten(),
                _ => {
                    map.next_value_seed(Read(no_text))?;
                }
            }
        }
        let [
            lat,
            lon,
            seen_pos,
            alt_geom,
            gs,
            track,
            true_heading,
            baro_rate,
            geom_rate,
            mag_heading,
            ias,
            tas,
            mach,
            nav_mcp,
            nav_fms,
            nav_heading,
            wd,
            ws,
            oat,
            tat,
        ] = n;
        let (Some(icao), Some(lat), Some(lon)) = (icao, lat, lon) else { return Ok(None) };
        if !in_range(lat, lon) {
            return Ok(None);
        }
        let Some(seen_pos) = seen_pos.map(|s| s.max(0.0)).filter(|s| *s <= MAX_SEEN_POS_S) else { return Ok(None) };
        let single = |v: Option<f64>| v.map(|v| v as f32);
        let fix = Fix {
            source: self.0,
            icao,
            // Set once the reply's `now` is known.
            at_ms: 0,
            lat,
            lon,
            alt_ft: alt_baro.or(alt_geom).map(|a| a.round() as i32),
            ground,
            gs_kt: single(gs),
            track_deg: single(track.or(true_heading)),
            kind,
            epu_m: epu_m(kind, nac_p),
            // readsb leaves a field out when the aircraft did not send it.
            tele: Telemetry {
                squawk,
                emergency,
                baro_rate_fpm: whole(baro_rate),
                geom_rate_fpm: whole(geom_rate),
                alt_geom_ft: whole(alt_geom),
                mag_heading: single(mag_heading),
                true_heading: single(true_heading),
                ias_kt: whole(ias),
                tas_kt: whole(tas),
                mach: single(mach),
                nav_alt_ft: whole(nav_mcp.or(nav_fms)),
                nav_heading: single(nav_heading),
                wind_dir: whole(wd),
                wind_kt: whole(ws),
                oat_c: whole(oat),
                tat_c: whole(tat),
            },
        };
        Ok(Some((Report { fix, callsign, reg, type_code, category }, seen_pos)))
    }

    other_values!(None, scalars, null, seq);
}

pub fn parse_opensky(body: &str) -> Result<Vec<Report>, FeedError> {
    match parsed(OpenSkyDoc, body)? {
        (Rows::Array(states), _) => Ok(states),
        (Rows::Null | Rows::Missing, true) => Ok(Vec::new()),
        _ => Err(FeedError::Shape("no `states` array")),
    }
}

/// Reads an OpenSky reply as its states and whether it has a `time`.
struct OpenSkyDoc;

impl<'de> DeserializeSeed<'de> for OpenSkyDoc {
    type Value = (Rows<Report>, bool);

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for OpenSkyDoc {
    type Value = (Rows<Report>, bool);

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any value")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let (mut states, mut time) = (Rows::Missing, false);
        while let Some(key) = map.next_key_seed(Key(&["states", "time"]))? {
            match key {
                Some(0) => states = map.next_value_seed(ReadRows(OpenSkyState))?,
                _ => {
                    time |= key.is_some();
                    map.next_value_seed(Read(no_text))?;
                }
            }
        }
        Ok((states, time))
    }

    other_values!((Rows::Missing, false), scalars, null, seq);
}

#[derive(Clone, Copy)]
struct OpenSkyState;

impl<'de> DeserializeSeed<'de> for OpenSkyState {
    type Value = Option<Report>;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Option<Report>, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for OpenSkyState {
    type Value = Option<Report>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any value")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Option<Report>, A::Error> {
        // A state is an array, and a field is its place in it.
        let mut n = [None; 14];
        let (mut icao, mut callsign, mut ground, mut squawk, mut position_source) = (None, None, false, None, None);
        for i in 0.. {
            let more = match i {
                0 => seq.next_element_seed(Read(Icao::parse))?.map(|v| icao = v.text().flatten()),
                1 => seq.next_element_seed(Read(model::callsign))?.map(|v| callsign = v.text().flatten()),
                8 => seq.next_element_seed(Read(no_text))?.map(|v| ground = matches!(v, Scalar::Bool(true))),
                14 => seq.next_element_seed(Read(Squawk::parse))?.map(|v| squawk = v.text().flatten()),
                16 => seq.next_element_seed(Read(no_text))?.map(|v| position_source = v.int()),
                _ => seq.next_element_seed(Read(no_text))?.map(|v| {
                    if let Some(slot) = n.get_mut(i) {
                        *slot = v.num();
                    }
                }),
            };
            if more.is_none() {
                break;
            }
        }
        let (Some(icao), Some(time_position), Some(lon), Some(lat)) = (icao, n[3], n[5], n[6]) else {
            return Ok(None);
        };
        if !in_range(lat, lon) {
            return Ok(None);
        }
        let kind = position_source.map_or(FixKind::Other, FixKind::from_opensky);
        let fix = Fix {
            source: SourceId::OpenSky,
            icao,
            at_ms: (time_position * 1000.0).round() as i64,
            lat,
            lon,
            alt_ft: n[7].or(n[13]).map(|m| (m * FT_PER_M).round() as i32),
            ground,
            gs_kt: n[9].map(|mps| (mps / MPS_PER_KT) as f32),
            track_deg: n[10].map(|v| v as f32),
            kind,
            epu_m: epu_m(kind, None),
            tele: Telemetry {
                squawk,
                // OpenSky does not say which vertical rate this is. It is kept as barometric.
                baro_rate_fpm: whole(n[11].map(|mps| mps * FT_PER_M * 60.0)),
                alt_geom_ft: whole(n[13].map(|m| m * FT_PER_M)),
                ..Telemetry::default()
            },
        };
        // OpenSky sends a category only with `extended=1`. Over Frankfurt on 6 December 2026 it
        // was 0 or 1, no information, for all 30 aircraft, so the backend does not ask for it.
        Ok(Some(Report { callsign, ..Report::from(fix) }))
    }

    other_values!(None, scalars, null, map);
}

/// Rounds to a whole number of the field's type. `None` when it does not fit, so a
/// nonsense value is dropped and not clamped into a plausible one.
pub(crate) fn whole<T: TryFrom<i64>>(v: Option<f64>) -> Option<T> {
    let v = v?.round();
    if v.abs() > 1e15 {
        return None;
    }
    T::try_from(v as i64).ok()
}

pub(crate) fn in_range(lat: f64, lon: f64) -> bool {
    lat.abs() <= 90.0 && lon.abs() <= 180.0
}

/// Runtime settings that change the cadence.
#[derive(Clone, Copy, Debug, Default)]
pub struct Config {
    pub opensky_auth: bool,
    /// `OPENSKY_EVERY_S`, when set.
    pub opensky_every_s: Option<i64>,
    /// `FLYITALY_API_KEY` is set. FlyItalyADSB gets no calls without it.
    pub flyitaly_key: bool,
    /// The feeds that are switched off, by `SourceId::index()`: `Switches::off`. They get no
    /// calls, so nothing of theirs is fused, and what they gave before is withheld.
    pub disabled: [bool; SourceId::COUNT],
    /// `ADSBLOL_DAILY`, when set: adsb.lol's requests a day. It wins over what the replies report.
    pub adsblol_daily: Option<u64>,
}

/// The feeds whose published terms do not let a public backend pass their data on: OpenSky's
/// forbid making it available to others, and adsb.fi's allow personal use only. They get no
/// calls unless `PERMITTED_FEEDS` names them. See "What each provider allows" in README.md.
pub const NEEDS_PERMISSION: [SourceId; 2] = [SourceId::OpenSky, SourceId::AdsbFi];

/// What each feed is called in `DISABLED_FEEDS` and `PERMITTED_FEEDS`, without case and
/// punctuation: its name here, its provider's name, and its host.
const FEED_NAMES: [(SourceId, &[&str]); SourceId::COUNT] = [
    (SourceId::OpenSky, &["opensky", "openskynetwork", "openskynetworkorg", "theopenskynetwork"]),
    (SourceId::AdsbFi, &["adsbfi", "opendataadsbfi"]),
    (SourceId::AdsbLol, &["adsblol", "apiadsblol"]),
    (SourceId::FlyItaly, &["flyitaly", "flyitalyadsb", "flyitalyadsbcom", "apiflyitalyadsbcom", "fia"]),
];

/// Reads a list of feed names, such as `adsb.fi,opensky`. Anything but a letter, a digit, a
/// dot, a hyphen or an underscore separates two names, and case and those three are ignored
/// inside one, so `ADSBFI`, `adsb-fi` and `FlyItalyADSB` each name their feed. Returns the
/// flags by `SourceId::index()` and the names that are no feed's.
pub fn disabled_feeds(value: &str) -> ([bool; SourceId::COUNT], Vec<String>) {
    let plain = |s: &str| s.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
    let mut named = [false; SourceId::COUNT];
    let mut unknown = Vec::new();
    let separates = |c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    for name in value.split(separates).filter(|n| !plain(n).is_empty()) {
        match FEED_NAMES.iter().find(|(_, names)| names.contains(&plain(name).as_str())) {
            Some((id, _)) => named[id.index()] = true,
            None => unknown.push(name.to_string()),
        }
    }
    (named, unknown)
}

/// Which feeds get no calls, by `DISABLED_FEEDS` and `PERMITTED_FEEDS`.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Switches {
    /// By `SourceId::index()`.
    pub off: [bool; SourceId::COUNT],
    /// The names in either variable that are no feed's.
    pub unknown: Vec<String>,
    /// The feeds that are off only because `PERMITTED_FEEDS` does not name them.
    pub unpermitted: Vec<SourceId>,
}

/// Reads both switches. A feed is off when `DISABLED_FEEDS` names it, or when it is one of
/// `NEEDS_PERMISSION` and `PERMITTED_FEEDS` does not name it.
///
/// Both fail towards off, since they are how an operator keeps to a provider's terms. A name
/// in `DISABLED_FEEDS` that is no feed's switches every feed off: whichever feed was meant is
/// then off, and a backend with no aircraft is noticed where one that still polls the feed
/// is not. A name in `PERMITTED_FEEDS` that is no feed's permits nothing.
pub fn switches(disabled: Option<&str>, permitted: Option<&str>) -> Switches {
    let (named_off, mut unknown) = disabled.map(disabled_feeds).unwrap_or_default();
    let (allowed, unknown_allowed) = permitted.map(disabled_feeds).unwrap_or_default();
    let unpermitted: Vec<SourceId> =
        NEEDS_PERMISSION.into_iter().filter(|s| !allowed[s.index()] && !named_off[s.index()]).collect();
    let off = SourceId::ALL.map(|s| !unknown.is_empty() || named_off[s.index()] || unpermitted.contains(&s));
    unknown.extend(unknown_allowed);
    Switches { off, unknown, unpermitted }
}

/// A round of adsb.lol for a quota of `daily` requests a day, as `(every_ms, calls)`. It spends
/// at most 96% of the quota: one call every few ticks below 1,500 a day, and from there on
/// several calls every tick, 12 at most.
pub fn adsblol_round(daily: u64) -> (i64, usize) {
    let budget = (daily.saturating_mul(DAILY_SPEND_PERCENT) / 100).max(1);
    if budget >= TICKS_PER_DAY {
        (TICK_MS, (budget / TICKS_PER_DAY).min(ADSBLOL_MAX_CALLS) as usize)
    } else {
        (TICKS_PER_DAY.div_ceil(budget) as i64 * TICK_MS, 1)
    }
}

/// How often `spec`'s round runs and how many calls it makes, as `(every_ms, calls)`. Only
/// adsb.lol's changes with what is known of its quota: `ADSBLOL_DAILY`, or else the daily
/// limit its last reply reported, or else the 500 a day it gives without a key.
pub fn round(spec: &SourceSpec, cfg: &Config, st: &SourceSchedule) -> (i64, usize) {
    match spec.id {
        SourceId::AdsbLol => adsblol_round(cfg.adsblol_daily.or(st.quota_day).unwrap_or(ADSBLOL_DAILY)),
        _ => (every_ms(spec, cfg), spec.calls),
    }
}

pub fn every_ms(spec: &SourceSpec, cfg: &Config) -> i64 {
    match spec.id {
        SourceId::OpenSky => match cfg.opensky_every_s {
            Some(s) => s * 1000,
            None if cfg.opensky_auth => OPENSKY_AUTH_EVERY_MS,
            None => OPENSKY_ANON_EVERY_MS,
        },
        _ => spec.every_ms,
    }
}

/// How many of the lead's `lead_calls` come before call `i` of a follower that makes
/// `calls` calls, so the follower's calls fall evenly between the lead's.
fn spread(i: usize, calls: usize, lead_calls: usize) -> usize {
    (((i as f64 + 0.5) * lead_calls as f64 / calls as f64).round() as usize).min(lead_calls)
}

/// True when a call of `source` that took `took_ms` should be its last of the tick: it
/// answered, but so slowly that more such calls would cost its lead's. Nothing is recorded
/// as a failure and nothing backs off: the next tick tries again.
pub fn too_slow(source: SourceId, took_ms: i64, lead_has_calls_left: bool) -> bool {
    spec(source).follows.is_some() && lead_has_calls_left && took_ms > FOLLOWER_SLOW_MS
}

/// `prior_failures` counts the consecutive failures before this one, so the first
/// failure waits 60 s.
pub fn backoff_ms(prior_failures: u32, retry_after_ms: Option<i64>) -> i64 {
    let exp = BACKOFF_BASE_MS.saturating_mul(1i64 << prior_failures.min(20)).min(BACKOFF_CAP_MS);
    exp.max(retry_after_ms.unwrap_or(0))
}

/// True for the error of a reply with status 429, as the shell words it.
pub fn is_rate_limited(error: &str) -> bool {
    error == "HTTP 429"
}

/// True for a reply header that says something of a rate limit: `retry-after`,
/// `x-rate-limit-retry-after-seconds`, `ratelimit-policy`, `x-ratelimit-remaining` and the like.
pub fn is_rate_header(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.contains("retry") || name.contains("ratelimit") || name.contains("rate-limit")
}

#[derive(Clone, PartialEq, Debug)]
pub enum PollOutcome {
    Ok { fixes: usize },
    Failed { error: String, retry_after_ms: Option<i64> },
}

/// One request in a tick.
#[derive(Clone, PartialEq, Debug)]
pub struct Call {
    pub source: SourceId,
    pub url: String,
    /// Where a circles call is aimed, as `(lat, lon)`. `None` for a world call.
    pub centre: Option<(f64, f64)>,
}

#[derive(Clone, Default, Debug, serde::Serialize)]
pub struct SourceSchedule {
    pub next_due_ms: i64,
    pub failures: u32,
    pub last_ok_ms: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_ms: Option<i64>,
    /// When the last call started. The next starts `gap_ms` later at the earliest, also
    /// across ticks.
    pub last_start_ms: Option<i64>,
    /// When the last reply began to arrive, or the last call ended without one.
    pub last_reply_ms: Option<i64>,
    /// No call starts before this: the pause after a first `429`.
    pub hold_until_ms: i64,
    /// Until this the gap is `RATE_EASE_GAP` times as wide, and a `429` is a repeated one.
    pub eased_until_ms: i64,
    /// This month's calls and quota, as the feed's last reply reported them.
    pub used_month: Option<u64>,
    pub quota_month: Option<u64>,
    /// The requests a day the feed allows, and what is left of its tightest rate window, as
    /// the feed's last reply reported them.
    pub quota_day: Option<u64>,
    pub quota_left: Option<u64>,
    /// The feed is switched off, or lacks its key, as of the last tick.
    pub off: bool,
    /// The bytes of the replies read since `bytes_from_ms`, which is at most 24 hours ago.
    /// Memory only, so a restart counts from nothing.
    pub bytes_day: u64,
    pub bytes_from_ms: i64,
}

/// What a reply said of the feed's quotas.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Usage {
    /// This month's use and quota, as FlyItalyADSB reports them.
    pub month: Option<(u64, u64)>,
    /// The rate windows, as adsb.lol reports them.
    pub rate: Option<RateLimit>,
    /// The length of the reply's body as read.
    pub bytes: u64,
}

/// What a reply's `x-ratelimit-*` headers say, as adsb.lol sends them.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct RateLimit {
    /// The limit of the window that `remaining` counts down.
    pub window: u64,
    pub remaining: u64,
    /// How long until that window starts again.
    pub reset_ms: i64,
    /// The limit of the 24-hour window, when the reply names one.
    pub day: Option<u64>,
}

/// Reads `x-ratelimit-limit`, `x-ratelimit-remaining` and `x-ratelimit-reset`. adsb.lol sent
/// `500, 500;w=86400`, `499` and `69352` on 25 December 2026: the limit of the window nearest
/// its end, then every window as `limit;w=seconds`, the requests left in that nearest window,
/// and the seconds until it starts again. `None` unless all three are there and read as that.
pub fn rate_limit(limit: Option<&str>, remaining: Option<&str>, reset: Option<&str>) -> Option<RateLimit> {
    let mut items = limit?.split(',').map(str::trim);
    let window = items.next()?.split(';').next()?.trim().parse::<u64>().ok().filter(|&n| n > 0)?;
    let day = items.find_map(|item| {
        let (n, params) = item.split_once(';')?;
        params.split(';').any(|p| p.trim() == "w=86400").then(|| n.trim().parse::<u64>().ok())?
    });
    let remaining = remaining?.trim().parse::<u64>().ok()?;
    let reset_s = reset?.trim().parse::<f64>().ok().filter(|s| s.is_finite() && *s >= 0.0)?;
    Some(RateLimit { window, remaining, reset_ms: (reset_s * 1000.0) as i64, day })
}

#[derive(Clone, Default, Debug)]
pub struct Scheduler {
    pub sources: [SourceSchedule; SourceId::COUNT],
}

impl Scheduler {
    /// Returns the sources of this tick's calls, in order, and pushes each due source's
    /// `next_due_ms` forward before anything is fetched, so an overlapping tick cannot
    /// claim it again. The calls get their centres later, one at a time, from `aim`.
    ///
    /// World calls come first. A follower's calls are spread evenly between its lead's
    /// calls and reuse the lead's latest centre. Fixes are compared after dead reckoning,
    /// and two fixes taken 45 s apart in a turn disagree by kilometres, so two feeds should
    /// see a circle at nearly the same time. A follower whose lead has no calls this tick
    /// runs on its own.
    pub fn claim(&mut self, now_ms: i64, cfg: &Config) -> Vec<SourceId> {
        // Each due source with the calls of its round.
        let mut due: Vec<(&SourceSpec, usize)> = Vec::new();
        for spec in &SOURCES {
            let st = &mut self.sources[spec.id.index()];
            st.off = !spec.enabled(cfg);
            if st.off || now_ms + DUE_SLACK_MS < st.next_due_ms {
                continue;
            }
            let (every_ms, calls) = round(spec, cfg, st);
            st.next_due_ms = now_ms + every_ms;
            due.push((spec, calls));
        }
        let mut slots = Vec::new();
        for (spec, calls) in due.iter().filter(|(s, _)| s.coverage == Coverage::World) {
            slots.extend(std::iter::repeat_n(spec.id, *calls));
        }
        let leads: Vec<(&SourceSpec, usize)> =
            due.iter().copied().filter(|(s, _)| s.coverage != Coverage::World && s.follows.is_none()).collect();
        for &(lead, lead_calls) in &leads {
            // (lead calls before it, source) for each follower call.
            let mut followers: Vec<(usize, SourceId)> = due
                .iter()
                .filter(|(f, _)| f.follows == Some(lead.id))
                .flat_map(|&(f, calls)| (0..calls).map(move |i| (spread(i, calls, lead_calls), f.id)))
                .collect();
            followers.sort_unstable();
            let mut followers = followers.into_iter().peekable();
            for n in 0..=lead_calls {
                while let Some((_, id)) = followers.next_if(|&(after, _)| after == n) {
                    slots.push(id);
                }
                if n < lead_calls {
                    slots.push(lead.id);
                }
            }
        }
        // Followers whose lead has no round this tick take turns, so their circles alternate.
        let mut alone: Vec<(usize, SourceId)> = due
            .iter()
            .filter(|(s, _)| s.follows.is_some_and(|lead| !leads.iter().any(|(l, _)| l.id == lead)))
            .flat_map(|&(s, calls)| (0..calls).map(move |i| (i * 1_000 / calls, s.id)))
            .collect();
        alone.sort_by_key(|&(at, _)| at);
        slots.extend(alone.into_iter().map(|(_, id)| id));
        slots
    }

    /// How long the next call of `source` must wait: until `gap_ms` after the last start,
    /// `reply_gap_ms` after the last reply began, and the end of a pause. Every bound counts
    /// from what happened, never from a plan, so a late call makes the next one no earlier.
    pub fn wait_ms(&self, source: SourceId, now_ms: i64) -> i64 {
        let (st, spec) = (&self.sources[source.index()], spec(source));
        let gap_ms = if now_ms < st.eased_until_ms { spec.gap_ms * RATE_EASE_GAP } else { spec.gap_ms };
        let after_start = st.last_start_ms.map_or(now_ms, |at| at + gap_ms);
        let after_reply = st.last_reply_ms.map_or(now_ms, |at| at + spec.reply_gap_ms);
        (after_start.max(after_reply).max(st.hold_until_ms) - now_ms).max(0)
    }

    /// Records when the reply to the last call of `source` began to arrive, or when the
    /// call ended without one.
    pub fn replied(&mut self, source: SourceId, at_ms: i64) {
        self.sources[source.index()].last_reply_ms = Some(at_ms);
    }

    /// Records that a call of `source` starts now.
    pub fn started(&mut self, source: SourceId, now_ms: i64) {
        self.sources[source.index()].last_start_ms = Some(now_ms);
    }

    /// Records the monthly use that a reply reported. Returns true when the use reached 95%
    /// of the quota. The source then makes no more calls until `quota_resume_ms`.
    pub fn note_quota(&mut self, source: SourceId, now_ms: i64, used: u64, quota: u64) -> bool {
        let st = &mut self.sources[source.index()];
        (st.used_month, st.quota_month) = (Some(used), Some(quota));
        let spent = used.saturating_mul(100) >= quota.saturating_mul(QUOTA_STOP_PERCENT);
        if spent {
            st.next_due_ms = st.next_due_ms.max(quota_resume_ms(now_ms));
        }
        spent
    }

    /// Records what a reply said of the feed's quotas. Returns true when one of them is spent.
    pub fn note_usage(&mut self, source: SourceId, now_ms: i64, usage: &Usage) -> bool {
        let month = usage.month.is_some_and(|(used, quota)| self.note_quota(source, now_ms, used, quota));
        let rate = usage.rate.is_some_and(|rate| self.note_rate(source, now_ms, &rate));
        let bytes = self.note_bytes(source, now_ms, usage.bytes);
        month || rate || bytes
    }

    /// Counts the bytes of a reply into the feed's 24 hours. Returns true when the feed has
    /// a daily allowance of bytes and this reply used it up. The source then makes no more
    /// calls until the 24 hours are over.
    pub fn note_bytes(&mut self, source: SourceId, now_ms: i64, bytes: u64) -> bool {
        let st = &mut self.sources[source.index()];
        if now_ms - st.bytes_from_ms >= DAY_MS {
            (st.bytes_day, st.bytes_from_ms) = (0, now_ms);
        }
        st.bytes_day = st.bytes_day.saturating_add(bytes);
        let spent = source == SourceId::AdsbLol && st.bytes_day >= ADSBLOL_BYTES_DAY;
        if spent {
            st.next_due_ms = st.next_due_ms.max(st.bytes_from_ms + DAY_MS);
        }
        spent
    }

    /// Records what a reply said of the feed's rate windows. Returns true when 2% or less of
    /// the window is left. The source then makes no more calls until the window starts again.
    pub fn note_rate(&mut self, source: SourceId, now_ms: i64, rate: &RateLimit) -> bool {
        let st = &mut self.sources[source.index()];
        st.quota_left = Some(rate.remaining);
        if rate.day.is_some() {
            st.quota_day = rate.day;
        }
        let spent = rate.remaining.saturating_mul(100) <= rate.window.saturating_mul(RATE_STOP_PERCENT);
        if spent {
            st.next_due_ms = st.next_due_ms.max(now_ms + rate.reset_ms);
        }
        spent
    }

    /// Records how a call ended. Returns whether the source's round goes on in this tick.
    ///
    /// A failure ends the round and the source waits out its backoff. The one exception is
    /// a first `429` of a feed with a `rate_pause_ms`: first means that the call before it
    /// succeeded and that no `429` came in the last `RATE_EASE_MS`. The round then pauses for
    /// `rate_pause_ms`, or for the reply's `Retry-After` when that is longer, and goes on with
    /// a wider gap. A `Retry-After` above `RATE_PAUSE_MAX_MS` ends the round and is waited
    /// out. Any `429` that is not a first one backs off as every failure does, 60 s and then
    /// doubling, so a feed that keeps refusing is asked less and less.
    pub fn record(&mut self, source: SourceId, now_ms: i64, outcome: &PollOutcome) -> bool {
        let st = &mut self.sources[source.index()];
        match outcome {
            PollOutcome::Ok { .. } => {
                st.failures = 0;
                st.last_ok_ms = Some(now_ms);
                true
            }
            PollOutcome::Failed { error, retry_after_ms } => {
                st.last_error = Some(error.clone());
                st.last_error_ms = Some(now_ms);
                let pause_ms = spec(source).rate_pause_ms.max(retry_after_ms.unwrap_or(0));
                let first = is_rate_limited(error)
                    && spec(source).rate_pause_ms > 0
                    && st.failures == 0
                    && now_ms >= st.eased_until_ms;
                if is_rate_limited(error) {
                    st.eased_until_ms = now_ms + pause_ms.min(RATE_PAUSE_MAX_MS) + RATE_EASE_MS;
                }
                if first && pause_ms <= RATE_PAUSE_MAX_MS {
                    st.hold_until_ms = now_ms + pause_ms;
                    return true;
                }
                let wait = backoff_ms(st.failures, *retry_after_ms);
                st.next_due_ms = st.next_due_ms.max(now_ms + wait);
                st.failures += 1;
                false
            }
        }
    }
}

/// This month's use and quota from FlyItalyADSB's `x-fia-used-month` and
/// `x-fia-quota-month` headers. `None` unless both are whole numbers and the quota is above 0.
pub fn month_quota(used: Option<&str>, quota: Option<&str>) -> Option<(u64, u64)> {
    let num = |v: Option<&str>| v?.trim().parse::<u64>().ok();
    Some((num(used)?, num(quota)?)).filter(|&(_, quota)| quota > 0)
}

/// When a source whose monthly quota is spent may call again: the start of the next UTC
/// month. In the first `QUOTA_RETRY_DAILY_DAYS` days of a month the provider's month may
/// not have turned yet, so the source then tries again at the start of the next UTC day.
pub fn quota_resume_ms(now_ms: i64) -> i64 {
    let day = now_ms.div_euclid(DAY_MS);
    let (year, month, mday) = civil_from_days(day);
    if mday <= QUOTA_RETRY_DAILY_DAYS {
        return (day + 1) * DAY_MS;
    }
    let (year, month) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    days_from_civil(year, month, 1) * DAY_MS
}

/// Days since 1970-01-01 of a proleptic Gregorian date, after Howard Hinnant's
/// `days_from_civil`.
fn days_from_civil(year: i64, month: i64, mday: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + mday - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `(year, month, day)` of a day counted from 1970-01-01, after Howard Hinnant's
/// `civil_from_days`.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let mday = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, mday)
}

/// `application/x-www-form-urlencoded` body for the OpenSky client-credentials grant.
pub fn opensky_token_body(client_id: &str, client_secret: &str) -> String {
    format!(
        "grant_type=client_credentials&client_id={}&client_secret={}",
        form_encode(client_id),
        form_encode(client_secret)
    )
}

fn form_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Seconds to wait from `X-Rate-Limit-Retry-After-Seconds` or `Retry-After` (delta form).
pub fn retry_after_ms(opensky_header: Option<&str>, retry_after: Option<&str>) -> Option<i64> {
    [opensky_header, retry_after]
        .into_iter()
        .flatten()
        .find_map(|v| v.trim().parse::<f64>().ok())
        .filter(|s| s.is_finite() && *s >= 0.0)
        .map(|s| (s * 1000.0) as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feeds_value;

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    fn find(fixes: &[Report], hex: &str) -> Report {
        let icao = Icao::parse(hex).unwrap();
        fixes.iter().find(|f| f.icao == icao).cloned().unwrap()
    }

    /// A source of the same numbers on every run.
    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }

        fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
            from[self.below(from.len())]
        }
    }

    /// Values a feed sends, and values it should not: every JSON type, in and out of range.
    const VALUES: [&str; 40] = [
        "0",
        "1",
        "-1",
        "7",
        "12",
        "255",
        "256",
        "51.47",
        "-0.45",
        "-0",
        "90.0001",
        "181",
        "59.9",
        "60.1",
        "36000",
        "-1984",
        "99999",
        "1e3",
        "1e300",
        "18446744073709551615",
        "18446744073709551616",
        "-9223372036854775809",
        "1795826660001",
        "1795826660.5",
        "null",
        "true",
        "false",
        "\"ground\"",
        "\"4ca6fb\"",
        "\"~4CA6FB\"",
        "\" BAW5GU \"",
        "\"\"",
        "\"  \"",
        "\"7700\"",
        "\"general\"",
        "\"adsb_icao\"",
        "\"mlat\"",
        "\"a registration longer than any\"",
        "[1, [2], {\"a\": 3}]",
        "{\"lat\": 1, \"b\": [null]}",
    ];

    /// Values that make the whole reply bad JSON.
    const BROKEN: [&str; 3] = ["1e999", "\"\\ud800\"", "nul"];

    fn value(rng: &mut Rng) -> &'static str {
        if rng.below(400) == 0 { rng.pick(&BROKEN) } else { rng.pick(&VALUES) }
    }

    /// An object of up to `fields` fields after `first`, with keys doubled and values of
    /// any type.
    fn object(rng: &mut Rng, first: &str, keys: &[&str], fields: usize) -> String {
        let mut all = Vec::new();
        if rng.below(4) > 0 {
            all.push(first.to_string());
        }
        all.extend((0..rng.below(fields + 1)).map(|_| format!("\"{}\": {}", rng.pick(keys), value(rng))));
        format!("{{{}}}", all.join(", "))
    }

    /// A reply with `first` and then rows under keys from `top`: fields missing, doubled
    /// and of the wrong type, rows that are not rows, and now and then a reply cut short.
    fn reply(rng: &mut Rng, first: &str, top: &[&str], row: impl Fn(&mut Rng) -> String) -> String {
        let mut fields = Vec::new();
        if rng.below(8) > 0 {
            fields.push(first.to_string());
        }
        for _ in 0..rng.below(4) {
            let key = rng.pick(top);
            let content = match rng.below(10) {
                0 => value(rng).to_string(),
                _ => {
                    let rows: Vec<String> = (0..rng.below(6))
                        .map(|_| if rng.below(8) == 0 { value(rng).to_string() } else { row(rng) })
                        .collect();
                    format!("[{}]", rows.join(", "))
                }
            };
            fields.push(format!("\"{key}\": {content}"));
        }
        let mut body = match rng.below(40) {
            0 => value(rng).to_string(),
            _ => format!("{{{}}}", fields.join(", ")),
        };
        match rng.below(40) {
            0 => body.truncate(body.len() / 2),
            1 => body.push_str(" x"),
            _ => {}
        }
        body
    }

    #[test]
    fn a_callsign_of_filler_from_any_feed_is_read_as_none() {
        let row = |flight: &str| {
            format!(
                r#"{{"now": 5000, "ac": [{{"hex": "4ca6fb", "flight": "{flight}", "r": "EI-DYX", "lat": 1, "lon": 2, "seen_pos": 0}}]}}"#
            )
        };
        let state = |callsign: &str| {
            format!(
                r#"{{"time": 1700000001, "states": [["4ca6fb", "{callsign}", "IE", 1700000000, 1700000000, -6.2, 53.4, 300, false, 5, 90, 0, null, 310, "7000", false, 0]]}}"#
            )
        };
        for junk in ["00000000", "0", "        ", "@@@@@@@@", "????????", "--------", "0000    "] {
            for parse in [parse_adsbfi, parse_adsblol, parse_flyitaly] {
                let reports = parse(&row(junk)).unwrap();
                assert_eq!(
                    (reports[0].callsign.as_deref(), reports[0].reg.as_deref()),
                    (None, Some("EI-DYX")),
                    "{junk:?}"
                );
            }
            let reports = parse_opensky(&state(junk)).unwrap();
            assert_eq!(reports[0].callsign, None, "{junk:?}");
            assert_eq!(reports, feeds_value::parse_opensky(&state(junk)).unwrap());
        }
        assert_eq!(parse_adsblol(&row("RYR922  ")).unwrap()[0].callsign.as_deref(), Some("RYR922"));
        assert_eq!(parse_opensky(&state("N100AB  ")).unwrap()[0].callsign.as_deref(), Some("N100AB"));
    }

    #[test]
    fn a_reply_read_as_a_stream_means_what_it_meant_read_as_a_tree() {
        type Parse = fn(&str) -> Result<Vec<Report>, FeedError>;
        let readsb: [(Parse, Parse); 3] = [
            (parse_adsbfi, |b| feeds_value::parse_readsb(SourceId::AdsbFi, NowUnit::Millis, b)),
            (parse_adsblol, |b| feeds_value::parse_readsb(SourceId::AdsbLol, NowUnit::Millis, b)),
            (parse_flyitaly, |b| feeds_value::parse_readsb(SourceId::FlyItaly, NowUnit::Seconds, b)),
        ];
        // The recorded replies, each through every parser: a reply of the wrong feed is a
        // reply of the wrong shape.
        let recorded = [
            "flyitaly.json",
            "fra-adsbfi.json",
            "fra-adsblol.json",
            "fra-opensky.json",
            "lon-adsbfi.json",
            "lon-adsblol.json",
            "world-opensky-300.json",
        ];
        let mut rows = 0;
        for name in recorded {
            let body = fixture(name);
            for (stream, tree) in readsb {
                let read = stream(&body);
                assert_eq!(read, tree(&body), "{name}");
                rows += read.map_or(0, |r| r.len());
            }
            let read = parse_opensky(&body);
            assert_eq!(read, feeds_value::parse_opensky(&body), "{name}");
            rows += read.map_or(0, |r| r.len());
        }
        // 8 + 25 from each of adsb.fi and adsb.lol, through three parsers; FlyItaly's 0 in
        // seconds and its rows through the other two a long time old; 6 + 298 from OpenSky.
        assert!(rows >= 3 * 66 + 304, "{rows}");

        // Replies no feed sent.
        let written = [
            "",
            "null",
            "[]",
            "{}",
            r#"{"now": 1}"#,
            r#"{"ac": []}"#,
            r#"{"now": 1, "ac": null}"#,
            r#"{"now": 1, "ac": 3, "aircraft": []}"#,
            r#"{"now": 1, "aircraft": [], "ac": null}"#,
            r#"{"ac": [{"hex": "4ca6fb", "lat": 1, "lon": 2, "seen_pos": 0.5}], "now": 5000}"#,
            r#"{"now": 5000, "ac": [{"hex": "4ca6fb", "lat": 1, "lon": 2, "seen_pos": 0.5}], "ac": []}"#,
            r#"{"now": "5000", "now": 5000, "ac": [{"hex": "4ca6fb", "hex": 1, "lat": 1, "lon": 2, "seen_pos": 0}]}"#,
            r#"{"now": 5000, "ac": [{"hex": "4ca6fb", "lat": 1, "lat": 2, "lon": 2, "seen_pos": 0, "flight": "A\u0042C"}]}"#,
            r#"{"now": 5000, "ac": [{"hex": "4ca6fb", "lat": 1, "lon": 2, "seen_pos": 0, "alt_baro": "ground", "alt_baro": 300}]}"#,
            r#"{"now": 5000, "ac": [{"hex": "4ca6fb", "lat": 1, "lon": 2, "seen_pos": 0, "nac_p": 9.0, "type": 4}]}"#,
            r#"{"now": 5000, "ac": [{"hex": "4ca6fb", "lat": 1, "lon": 2, "seen_pos": 1e400}]}"#,
            // What is not kept is read as closely as what is.
            r#"{"now": 5000, "total": 1e400, "ac": []}"#,
            r#"{"now": 5000, "ac": [{"seen": 1e400}]}"#,
            r#"{"now": 5000, "ac": [{"note": "\ud800"}]}"#,
            r#"{"now": 5000, "ac": [], "\ud800": 1}"#,
            r#"{"now": 5000, "ac": [[1e400]]}"#,
            r#"{"now": 5000, "ac": [], "deep": {"a": [{"b": "\x"}]}}"#,
            r#"{"time": 1, "states": [[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 1e400]]}"#,
            r#"{"time": 1, "states": null}"#,
            r#"{"states": null}"#,
            r#"{"time": null}"#,
            r#"{"states": [["4ca6fb", "RYR1 ", "IE", 1700000000, 1700000000, -6.2, 53.4, 300, true, 5, 90, 0, null, 310, "7000", false, 0]]}"#,
            r#"{"time": 2, "states": [["4ca6fb", "00000000", "IE", 1700000000, 1700000000, -6.2, 53.4, 300, true, 5, 90, 0, null, 310, "7000", false, 0]]}"#,
            r#"{"now": 5000, "ac": [{"hex": "4ca6fb", "lat": 1, "lon": 2, "seen_pos": 0, "flight": "@@@@@@@@"}, {"hex": "4ca6fc", "lat": 1, "lon": 2, "seen_pos": 0, "flight": "00000000"}]}"#,
            r#"{"states": [["4ca6fb", null, "IE", 1700000000.4], 4, ["4ca6fb", 1, 2, 3, 4, 5, 6, "7", 1, 9, 10, 11, 12, 13, 14, 15, -2, 17, 18]], "time": 2}"#,
            r#"{"states": {"0": []}, "time": 2}"#,
        ];
        let mut errors = 0;
        let mut same = |body: &str| {
            for (stream, tree) in readsb {
                assert_eq!(stream(body), tree(body), "{body}");
            }
            let read = parse_opensky(body);
            assert_eq!(read, feeds_value::parse_opensky(body), "{body}");
            errors += usize::from(read.is_err());
            read.map_or(0, |r| r.len())
        };
        for body in written {
            same(body);
        }

        // And 20,000 made of the fields the parsers read and of others, with every kind of
        // value in every field.
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let mut keys = READSB_KEYS.to_vec();
        keys.extend(["hex", "lat", "lon", "seen_pos", "hex", "lat", "lon", "seen_pos", "seen", "messages"]);
        let (mut readsb_rows, mut opensky_rows) = (0, 0);
        for _ in 0..10_000 {
            let body = reply(&mut rng, r#""now": 1795826660001"#, &["now", "ac", "ac", "aircraft", "total"], |rng| {
                object(rng, r#""hex": "4ca6fb", "lat": 53.4, "lon": -6.2, "seen_pos": 1.5"#, &keys, 10)
            });
            readsb_rows += parse_adsbfi(&body).map_or(0, |r| r.len());
            same(&body);
            let body = reply(&mut rng, r#""time": 1795826660"#, &["states", "states", "time", "total"], |rng| {
                // A state with a position, and then one field in six replaced.
                let mut fields: Vec<&str> = r#""4ca6fb", "RYR1 ", "IE", 1795826650, 1795826655, -6.2, 53.4, 300, false, 150, 90, -3.2, null, 310, "7000", false, 0, 1"#.split(", ").collect();
                fields.truncate(20 - rng.below(8));
                for field in &mut fields {
                    if rng.below(6) == 0 {
                        *field = value(rng);
                    }
                }
                format!("[{}]", fields.join(", "))
            });
            opensky_rows += same(&body);
        }
        // The made-up replies do reach every outcome: fixes, and errors of both kinds.
        assert!(readsb_rows > 1_000 && opensky_rows > 1_000 && errors > 1_000, "{readsb_rows} {opensky_rows} {errors}");
        println!("{readsb_rows} readsb fixes, {opensky_rows} OpenSky fixes, {errors} replies refused");
    }

    #[test]
    fn readsb_counts() {
        assert_eq!(parse_adsbfi(&fixture("fra-adsbfi.json")).unwrap().len(), 8);
        assert_eq!(parse_adsblol(&fixture("fra-adsblol.json")).unwrap().len(), 8);
        assert_eq!(parse_adsbfi(&fixture("lon-adsbfi.json")).unwrap().len(), 25);
        assert_eq!(parse_adsblol(&fixture("lon-adsblol.json")).unwrap().len(), 25);
    }

    #[test]
    fn opensky_counts() {
        assert_eq!(parse_opensky(&fixture("fra-opensky.json")).unwrap().len(), 6);
        let world = parse_opensky(&fixture("world-opensky-300.json")).unwrap();
        // Two of the 300 states have no position.
        assert_eq!(world.len(), 298);
        assert_eq!(world.iter().filter(|f| f.ground).count(), 150);
    }

    #[test]
    fn readsb_fields_of_one_aircraft() {
        let f = find(&parse_adsbfi(&fixture("fra-adsbfi.json")).unwrap(), "45cf24");
        assert_eq!(f.source, SourceId::AdsbFi);
        assert_eq!(f.at_ms, 1_795_826_660_001 - 28);
        assert_eq!((f.lat, f.lon), (50.823778, 7.805862));
        assert_eq!(f.alt_ft, Some(13_875));
        assert!(!f.ground);
        assert_eq!(f.gs_kt, Some(331.2));
        assert_eq!(f.track_deg, Some(340.42));
        assert_eq!(f.kind, FixKind::Adsb);
        assert_eq!(f.epu_m, 3.0);
        assert_eq!(f.callsign.as_deref(), Some("SRR6401"));
        assert_eq!(f.reg.as_deref(), Some("OY-SYD"));
        assert_eq!(f.type_code.as_deref(), Some("B763"));
        assert_eq!(f.category.as_deref(), Some("A5"));
        let lol = find(&parse_adsblol(&fixture("fra-adsblol.json")).unwrap(), "45cf24");
        assert_eq!(lol.category.as_deref(), Some("A5"));
        assert_eq!(
            f.tele,
            Telemetry {
                squawk: Some(Squawk(7517)),
                emergency: Some(Emergency::None),
                baro_rate_fpm: Some(-2048),
                alt_geom_ft: Some(14_175),
                nav_alt_ft: Some(11_008),
                nav_heading: Some(340.31),
                ..Telemetry::default()
            }
        );
        assert_eq!(f.tele.declared(), None);
    }

    #[test]
    fn telemetry_is_none_where_a_feed_sends_none() {
        // An MLAT row carries what Mode S gave: no emergency status and no headings.
        let lon = parse_adsbfi(&fixture("lon-adsbfi.json")).unwrap();
        assert_eq!(
            find(&lon, "400f2a").tele,
            Telemetry {
                squawk: Some(Squawk(43)),
                baro_rate_fpm: Some(-40),
                tas_kt: Some(106),
                oat_c: Some(49),
                ..Telemetry::default()
            }
        );
        // OpenSky: squawk, vertical rate in m/s and geometric altitude in metres.
        let os = find(&parse_opensky(&fixture("fra-opensky.json")).unwrap(), "a48850");
        assert_eq!(
            os.tele,
            Telemetry {
                squawk: Some(Squawk(237)),
                baro_rate_fpm: Some(0),
                alt_geom_ft: Some(34_175),
                ..Telemetry::default()
            }
        );
        assert_eq!(os.tele.squawk.unwrap().to_string(), "0237");
        let body = r#"{"now": 1000000, "ac": [{"hex": "abcdef", "lat": 1, "lon": 1, "seen_pos": 1,
            "squawk": "7700", "emergency": "general", "baro_rate": -1984, "geom_rate": 99999, "oat": -56.4,
            "nav_altitude_fms": 36000, "ias": -3, "wd": 271.6, "ws": 48}]}"#;
        let t = parse_adsblol(body).unwrap()[0].tele;
        assert_eq!((t.squawk, t.emergency), (Some(Squawk(7700)), Some(Emergency::General)));
        assert_eq!(t.declared(), Some(Emergency::General));
        // A rate that does not fit and a negative speed are dropped.
        assert_eq!((t.baro_rate_fpm, t.geom_rate_fpm, t.ias_kt), (Some(-1984), None, None));
        assert_eq!((t.oat_c, t.nav_alt_ft, t.wind_dir, t.wind_kt), (Some(-56), Some(36_000), Some(272), Some(48)));
    }

    #[test]
    fn readsb_ground_mlat_and_fallbacks() {
        let lon = parse_adsbfi(&fixture("lon-adsbfi.json")).unwrap();
        let parked = find(&lon, "40649f");
        assert!(parked.ground);
        assert_eq!(parked.alt_ft, None);
        assert_eq!(parked.track_deg, None);
        assert_eq!(parked.epu_m, 30.0);
        // On the ground alt_baro is "ground", so altitude falls back to alt_geom.
        assert_eq!(find(&lon, "4d228f").alt_ft, Some(550));
        // No `track`, so `true_heading` is used.
        assert_eq!(find(&lon, "346319").track_deg, Some(222.19));
        let heli = find(&lon, "400f2a");
        assert_eq!(heli.kind, FixKind::Mlat);
        assert_eq!(heli.epu_m, 250.0);
        // NACp 0 means the transmitter does not trust its own position.
        assert_eq!(find(&lon, "424a66").epu_m, 18_520.0);
        // Blank callsign.
        assert_eq!(find(&lon, "407994").callsign, None);
        // Ground vehicles say C2. MLAT rows carry no emitter category.
        assert_eq!(find(&lon, "42592e").category.as_deref(), Some("C2"));
        assert_eq!(heli.category, None);
    }

    #[test]
    fn readsb_skips_bad_rows() {
        let body = r#"{"now": 1000000, "ac": [
            {"hex": "~abcdef", "lat": 1, "lon": 1, "seen_pos": 1},
            {"hex": "abcdeg", "lat": 1, "lon": 1, "seen_pos": 1},
            {"hex": "abcdef", "lon": 1, "seen_pos": 1},
            {"hex": "abcdef", "lat": 91, "lon": 1, "seen_pos": 1},
            {"hex": "abcdef", "lat": 1, "lon": -181, "seen_pos": 1},
            {"hex": "abcdef", "lat": 1, "lon": 1, "seen_pos": 61},
            {"hex": "abcdef", "lat": 1, "lon": 1, "seen_pos": 60, "type": "tisb_icao"}
        ]}"#;
        let fixes = parse_adsblol(body).unwrap();
        assert_eq!(fixes.len(), 1);
        assert_eq!(fixes[0].at_ms, 1_000_000 - 60_000);
        assert_eq!(fixes[0].kind, FixKind::Tisb);
        assert_eq!(fixes[0].epu_m, 500.0);
    }

    #[test]
    fn flyitaly_rows_with_now_in_seconds() {
        let fixes = parse_flyitaly(&fixture("flyitaly.json")).unwrap();
        // The fourth aircraft's position is 75 s old.
        assert_eq!(fixes.len(), 3);
        let f = find(&fixes, "300789");
        assert_eq!(f.source, SourceId::FlyItaly);
        assert_eq!(f.at_ms, 1_792_670_400_100 - 800);
        assert_eq!((f.alt_ft, f.gs_kt, f.track_deg), (Some(12_000), Some(310.4), Some(182.3)));
        assert_eq!((f.kind, f.epu_m), (FixKind::Adsb, 100.0), "no nac_p, so the ADS-B default");
        assert_eq!(
            (f.callsign.as_deref(), f.reg.as_deref(), f.type_code.as_deref()),
            (Some("AZA1234"), Some("EI-DTF"), Some("A320"))
        );
        assert_eq!(f.category.as_deref(), Some("A3"));
        let parked = find(&fixes, "33ff12");
        assert!(parked.ground);
        assert_eq!(parked.alt_ft, None);
        let mlat = find(&fixes, "3c6dd4");
        assert_eq!((mlat.kind, mlat.epu_m), (FixKind::Mlat, 250.0));
    }

    #[test]
    fn opensky_fields_of_one_aircraft() {
        let f = find(&parse_opensky(&fixture("fra-opensky.json")).unwrap(), "45cf24");
        assert_eq!(f.source, SourceId::OpenSky);
        assert_eq!(f.at_ms, 1_795_826_656_000);
        assert_eq!((f.lat, f.lon), (50.8179, 7.8092));
        assert_eq!(f.alt_ft, Some(14_025));
        assert!((f.gs_kt.unwrap() - 331.15).abs() < 0.01);
        assert_eq!(f.track_deg, Some(340.42));
        assert_eq!(f.kind, FixKind::Adsb);
        assert_eq!(f.epu_m, 100.0);
        assert_eq!(f.callsign.as_deref(), Some("SRR6401"));
        assert_eq!(f.category, None);
    }

    #[test]
    fn feed_errors() {
        assert!(matches!(parse_adsbfi("<html>"), Err(FeedError::Json(_))));
        assert!(matches!(parse_adsbfi(r#"{"ac": []}"#), Err(FeedError::Shape(_))));
        assert!(matches!(parse_opensky(r#"{"x": 1}"#), Err(FeedError::Shape(_))));
        assert_eq!(parse_opensky(r#"{"time": 1, "states": null}"#).unwrap(), vec![]);
    }

    #[test]
    fn backoff_doubles_to_a_cap_and_honours_retry_after() {
        assert_eq!(backoff_ms(0, None), 60_000);
        assert_eq!(backoff_ms(1, None), 120_000);
        assert_eq!(backoff_ms(4, None), 960_000);
        assert_eq!(backoff_ms(5, None), 1_800_000);
        assert_eq!(backoff_ms(40, None), 1_800_000);
        assert_eq!(backoff_ms(0, Some(3_600_000)), 3_600_000);
        assert_eq!(backoff_ms(3, Some(1_000)), 480_000);
        assert_eq!(retry_after_ms(Some("42"), Some("7")), Some(42_000));
        assert_eq!(retry_after_ms(None, Some("7")), Some(7_000));
        assert_eq!(retry_after_ms(None, Some("Wed, 21 Oct 2026 07:28:00 GMT")), None);
    }

    /// One letter per slot: O OpenSky, f adsb.fi, l adsb.lol, y FlyItalyADSB.
    fn plan(slots: &[SourceId]) -> String {
        slots
            .iter()
            .map(|s| match s {
                SourceId::OpenSky => 'O',
                SourceId::AdsbFi => 'f',
                SourceId::AdsbLol => 'l',
                SourceId::FlyItaly => 'y',
            })
            .collect()
    }

    #[test]
    fn cadence() {
        let anon = Config::default();
        let auth = Config { opensky_auth: true, ..anon };
        let forced = Config { opensky_every_s: Some(120), ..anon };
        let os = spec(SourceId::OpenSky);
        assert_eq!(every_ms(os, &anon), 900_000);
        assert_eq!(every_ms(os, &auth), 120_000);
        assert_eq!(every_ms(os, &forced), 120_000);

        let mut s = Scheduler::default();
        let t0 = 1_000_000_000;
        let (fi, half) = ("f".repeat(40), "f".repeat(20));
        // OpenSky first, then adsb.fi's 40 calls with adsb.lol's one call in the middle.
        assert_eq!(plan(&s.claim(t0, &forced)), format!("O{half}l{half}"));
        // A minute later only adsb.fi is due. A tick that starts 2 s early still counts.
        assert_eq!(plan(&s.claim(t0 + 60_000, &forced)), fi);
        assert_eq!(plan(&s.claim(t0 + 118_000, &forced)), format!("O{fi}"));
        assert_eq!(plan(&s.claim(t0 + 180_000, &forced)), format!("{half}l{half}"));
        // With adsb.fi backing off, adsb.lol runs on its own.
        s.sources[SourceId::AdsbFi.index()].next_due_ms = t0 + 3_600_000;
        assert_eq!(plan(&s.claim(t0 + 360_000, &forced)), "Ol");
    }

    #[test]
    fn an_ocean_reply_recorded_from_adsb_lol() {
        // api.adsb.lol/v2/point/51/-18/250 on 25 December 2026, 04:46 UTC: the eastbound
        // flights between 16° W and 12° W, the edge of what receivers in Ireland hear.
        let fixes = parse_adsblol(&fixture("ocean-adsblol.json")).unwrap();
        assert_eq!(fixes.len(), 10);
        assert!(fixes.iter().all(|f| f.kind == FixKind::Adsb && !f.ground && f.lon < -11.0 && f.lon > -16.0));
        let f = find(&fixes, "c058c2");
        assert_eq!((f.callsign.as_deref(), f.type_code.as_deref()), (Some("ACA898"), Some("B788")));
        assert_eq!((f.alt_ft, f.epu_m), (Some(40_000), 30.0), "NACp 9");
        assert_eq!((f.tele.mach, f.tele.nav_alt_ft), (Some(0.848), Some(40_000)));
    }

    #[test]
    fn disabled_feeds_names_the_feeds_to_switch_off() {
        let off = |v: &str| {
            let (flags, unknown) = disabled_feeds(v);
            let names: Vec<&str> = SourceId::ALL.into_iter().filter(|s| flags[s.index()]).map(SourceId::name).collect();
            (names.join("+"), unknown.join("+"))
        };
        assert_eq!(off(""), (String::new(), String::new()));
        assert_eq!(off("adsb.fi"), ("adsb.fi".into(), String::new()));
        assert_eq!(off(" ADSBFI , OpenSky "), ("opensky+adsb.fi".into(), String::new()));
        assert_eq!(off("adsb-fi adsb_lol;flyitaly"), ("adsb.fi+adsb.lol+flyitaly".into(), String::new()));
        // A name that is no feed's is reported.
        assert_eq!(off("adsb.fy,opensky"), ("opensky".into(), "adsb.fy".into()));
        assert_eq!(off("true"), (String::new(), "true".into()));
        // The names the providers and this README use, and every way to separate two.
        assert_eq!(off("FlyItalyADSB"), ("flyitaly".into(), String::new()));
        assert_eq!(off("opensky-network, flyitalyadsb.com"), ("opensky+flyitaly".into(), String::new()));
        for list in
            ["adsb.fi/opensky", "adsb.fi|opensky", "adsb.fi+opensky", "[\"adsb.fi\",\"opensky\"]", "adsb.fi\r\nopensky"]
        {
            assert_eq!(off(list), ("opensky+adsb.fi".into(), String::new()), "{list}");
        }
    }

    #[test]
    fn the_switches_fail_towards_off() {
        let off = |disabled: Option<&str>, permitted: Option<&str>| {
            let s = switches(disabled, permitted);
            let names: Vec<&str> =
                SourceId::ALL.into_iter().filter(|id| s.off[id.index()]).map(SourceId::name).collect();
            (names.join("+"), s.unknown.join("+"), s.unpermitted.len())
        };
        // Unset, the two feeds whose terms do not allow a public backend get no calls.
        assert_eq!(off(None, None), ("opensky+adsb.fi".into(), String::new(), 2));
        assert_eq!(off(None, Some("adsb.fi")), ("opensky".into(), String::new(), 1));
        assert_eq!(off(None, Some("adsb.fi, OpenSky")), (String::new(), String::new(), 0));
        // Disabled wins over permitted, and the other two need no permission.
        assert_eq!(off(Some("adsb.fi"), Some("adsb.fi,opensky")), ("adsb.fi".into(), String::new(), 0));
        assert_eq!(off(Some("adsb.lol"), Some("adsb.fi,opensky")), ("adsb.lol".into(), String::new(), 0));
        // A name that is no feed's: every feed is off, since the one that was meant must be.
        let all = "opensky+adsb.fi+adsb.lol+flyitaly";
        assert_eq!(off(Some("adsb.fy"), Some("adsb.fi,opensky")), (all.into(), "adsb.fy".into(), 0));
        assert_eq!(off(Some("adsbfiopensky"), Some("adsb.fi,opensky")), (all.into(), "adsbfiopensky".into(), 0));
        // And one in the permissions permits nothing.
        assert_eq!(off(None, Some("adsb.fy,opensky")), ("adsb.fi".into(), "adsb.fy".into(), 1));
        assert_eq!(off(None, Some("all")), ("opensky+adsb.fi".into(), "all".into(), 2));
        // The default takes both out of a tick.
        let cfg = Config { disabled: switches(None, None).off, flyitaly_key: true, ..Config::default() };
        assert_eq!(plan(&Scheduler::default().claim(1_000_000_000, &cfg)), "lyyyyy");
    }

    #[test]
    fn a_switched_off_feed_gets_no_calls_and_its_followers_run_alone() {
        let t0 = 1_000_000_000;
        let keyed = Config { flyitaly_key: true, opensky_every_s: Some(120), ..Config::default() };
        // With every feed permitted, nothing is off.
        assert_eq!(switches(None, Some("opensky,adsb.fi")).off, Config::default().disabled);
        let mut s = Scheduler::default();
        assert_eq!(plan(&s.claim(t0, &keyed)).matches('f').count(), 40);
        assert!(s.sources.iter().all(|st| !st.off));

        // adsb.fi off: OpenSky, then adsb.lol's call among FlyItalyADSB's five.
        let no_fi = Config { disabled: disabled_feeds("adsb.fi").0, ..keyed };
        let mut s = Scheduler::default();
        assert_eq!(plan(&s.claim(t0, &no_fi)), "Olyyyyy");
        assert_eq!(plan(&s.claim(t0 + 60_000, &no_fi)), "yyyyy");
        assert_eq!(plan(&s.claim(t0 + 120_000, &no_fi)), "Oyyyyy");
        assert!(s.sources[SourceId::AdsbFi.index()].off);
        assert_eq!(s.sources[SourceId::AdsbFi.index()].next_due_ms, 0, "never claimed");
        // adsb.fi and OpenSky off, and a feeder's quota at adsb.lol: its 4 calls take turns
        // with FlyItalyADSB's 5.
        let clean = Config { disabled: disabled_feeds("adsb.fi,opensky").0, adsblol_daily: Some(7_200), ..keyed };
        assert_eq!(plan(&s.claim(t0 + 180_000, &clean)), "lyylylyly");
        // Switched on again, adsb.fi leads at once.
        assert_eq!(plan(&s.claim(t0 + 240_000, &keyed)).matches('f').count(), 40);
        assert!(!s.sources[SourceId::AdsbFi.index()].off);
    }

    #[test]
    fn adsb_lol_stops_for_the_day_once_its_replies_reach_the_bytes_it_allows() {
        let t0 = 1_800_000_000_000;
        let cfg =
            Config { adsblol_daily: Some(7_200), disabled: switches(None, Some("adsb.fi")).off, ..Config::default() };
        let mut s = Scheduler::default();
        let lol = SourceId::AdsbLol;
        // A feeder's 4 calls a tick, each answered with 500 KB: 2.88 GB in a day of 5,760 calls.
        let reply = Usage { bytes: 500_000, ..Usage::default() };
        let mut calls = 0;
        let mut stopped_at = None;
        for tick in 0..1_440 {
            let now = t0 + tick * 60_000;
            for _ in s.claim(now, &cfg).into_iter().filter(|id| *id == lol) {
                calls += 1;
                if s.note_usage(lol, now, &reply) {
                    stopped_at.get_or_insert(tick);
                    break;
                }
            }
        }
        // 1.92 GB is 3,840 replies, the 960th tick. Nothing more is asked until the day is over.
        assert_eq!((calls, stopped_at), (3_840, Some(959)));
        assert_eq!(s.sources[lol.index()].bytes_day, 1_920_000_000);
        assert_eq!(s.sources[lol.index()].next_due_ms, t0 + DAY_MS);
        assert!(s.claim(t0 + DAY_MS, &cfg).contains(&lol));
        assert!(!s.note_usage(lol, t0 + DAY_MS, &reply), "a new day counts from nothing");
        // Only adsb.lol has such an allowance.
        assert!(!s.note_usage(SourceId::AdsbFi, t0, &Usage { bytes: u64::MAX, ..Usage::default() }));
    }

    #[test]
    fn a_slow_follower_stops_for_the_tick_while_its_lead_has_calls_left() {
        // adsb.lol answers in 4 s, with 200: no failure, and no backoff.
        assert!(too_slow(SourceId::AdsbLol, 4_000, true));
        assert!(too_slow(SourceId::FlyItaly, 9_000, true));
        assert!(!too_slow(SourceId::AdsbLol, 2_500, true), "a reply within the allowance");
        // With no lead call left to delay, a slow reply costs nothing.
        assert!(!too_slow(SourceId::AdsbLol, 9_000, false));
        // The lead itself and OpenSky are never stopped for it.
        assert!(!too_slow(SourceId::AdsbFi, 9_000, true) && !too_slow(SourceId::OpenSky, 9_000, true));
        // 12 adsb.lol calls at 4 s would take 48 s of the tick's 53. One takes 4.
        let cfg = Config { adsblol_daily: Some(20_000), ..Config::default() };
        let slots = Scheduler::default().claim(1_800_000_000_000, &cfg);
        assert_eq!(slots.iter().filter(|s| **s == SourceId::AdsbLol).count(), 12);
    }

    #[test]
    fn adsb_lol_spends_at_most_96_percent_of_its_daily_quota() {
        // Without a key, an ad hoc key, a feeder's key, and a sponsor's.
        assert_eq!(adsblol_round(500), (180_000, 1));
        assert_eq!(adsblol_round(1_000), (120_000, 1));
        assert_eq!(adsblol_round(7_200), (60_000, 4));
        assert_eq!(adsblol_round(360_000), (60_000, 12));
        assert_eq!(adsblol_round(0), (86_400_000, 1));
        for daily in [1, 7, 499, 500, 501, 1_000, 1_499, 1_500, 1_563, 7_200, 20_000] {
            let (every_ms, calls) = adsblol_round(daily);
            let a_day = 86_400_000 / every_ms as u64 * calls as u64;
            assert!(a_day * 100 <= daily.max(2) * 96, "{daily}: {a_day} a day");
        }

        let cfg = Config { opensky_every_s: Some(1_000_000_000), ..Config::default() };
        let lol = SourceId::AdsbLol;
        let mut s = Scheduler::default();
        let t0 = 1_000_000_000;
        assert_eq!(plan(&s.claim(t0, &cfg)).matches('l').count(), 1);
        // The reply names a feeder's daily window, so the next rounds make 4 calls a tick,
        // after adsb.fi's calls 5, 15, 25 and 35.
        let rate = rate_limit(Some("600, 600;w=300, 7200;w=86400"), Some("599"), Some("12")).unwrap();
        assert!(!s.note_usage(lol, t0, &Usage { month: None, rate: Some(rate), bytes: 0 }));
        assert_eq!(s.sources[lol.index()].quota_day, Some(7_200));
        let f = |n: usize| "f".repeat(n);
        let four = format!("{}l{}l{}l{}l{}", f(5), f(10), f(10), f(10), f(5));
        assert_eq!(plan(&s.claim(t0 + 180_000, &cfg)), four);
        assert_eq!(plan(&s.claim(t0 + 240_000, &cfg)), four);
        // `ADSBLOL_DAILY` wins over what the reply said.
        let forced = Config { adsblol_daily: Some(500), ..cfg };
        assert_eq!(plan(&s.claim(t0 + 300_000, &forced)).matches('l').count(), 1);
        assert_eq!(plan(&s.claim(t0 + 360_000, &forced)).matches('l').count(), 0);
    }

    #[test]
    fn adsb_lol_rate_headers_and_a_spent_window() {
        // The headers of api.adsb.lol's reply on 25 December 2026, without a key.
        let rate = rate_limit(Some("500, 500;w=86400"), Some("499"), Some("69352")).unwrap();
        assert_eq!(rate, RateLimit { window: 500, remaining: 499, reset_ms: 69_352_000, day: Some(500) });
        // No daily window named: the limit is not taken for one.
        assert_eq!(rate_limit(Some("100"), Some("3"), Some("7")).unwrap().day, None);
        assert_eq!(rate_limit(Some("60, 60;w=60"), Some("3"), Some("7")).unwrap().day, None);
        assert_eq!(rate_limit(None, Some("3"), Some("7")), None);
        assert_eq!(rate_limit(Some("500, 500;w=86400"), None, Some("7")), None);
        assert_eq!(rate_limit(Some("500, 500;w=86400"), Some("-1"), Some("7")), None);
        assert_eq!(rate_limit(Some("lots"), Some("3"), Some("7")), None);
        assert_eq!(rate_limit(Some("0, 0;w=86400"), Some("0"), Some("7")), None);

        let lol = SourceId::AdsbLol;
        let cfg = Config::default();
        let t0 = 1_000_000_000;
        let mut s = Scheduler::default();
        s.claim(t0, &cfg);
        let left = |remaining: u64| RateLimit { remaining, ..rate };
        assert!(!s.note_rate(lol, t0, &left(11)));
        assert_eq!(s.sources[lol.index()].next_due_ms, t0 + 180_000);
        // 10 of 500 left is 2%: no call until the window starts again, 69,352 s later.
        assert!(s.note_rate(lol, t0, &left(10)));
        let st = &s.sources[lol.index()];
        assert_eq!((st.quota_day, st.quota_left, st.next_due_ms), (Some(500), Some(10), t0 + 69_352_000));
        for t in (t0 + 60_000..t0 + 69_352_000 - DUE_SLACK_MS).step_by(60_000) {
            assert!(!s.claim(t, &cfg).contains(&lol), "called at {t}");
        }
        assert!(s.claim(t0 + 69_352_000, &cfg).contains(&lol));
        // A window of 30 stops only when nothing is left.
        let small = RateLimit { window: 30, remaining: 1, reset_ms: 60_000, day: None };
        assert!(!s.note_rate(lol, t0, &small));
        assert!(s.note_rate(lol, t0, &RateLimit { remaining: 0, ..small }));
    }

    #[test]
    fn flyitaly_spreads_five_calls_between_adsb_fi_calls_only_with_a_key() {
        let keyed = Config { flyitaly_key: true, ..Config::default() };
        let mut s = Scheduler::default();
        let t0 = 1_000_000_000;
        // After adsb.fi calls 4, 12, 20, 28 and 36, and adsb.lol after call 20, before FlyItalyADSB's.
        let f = |n: usize| "f".repeat(n);
        let spread = format!("{}y{}y{}ly{}y{}y{}", f(4), f(8), f(8), f(8), f(8), f(4));
        assert_eq!(plan(&s.claim(t0, &keyed)), format!("O{spread}"));
        assert_eq!(plan(&s.claim(t0 + 60_000, &keyed)), spread.replace('l', ""));
        assert_eq!(plan(&s.claim(t0 + 120_000, &Config::default())), f(40));
        // Without adsb.fi, FlyItalyADSB makes its five calls on its own.
        s.sources[SourceId::AdsbFi.index()].next_due_ms = t0 + 3_600_000;
        assert_eq!(plan(&s.claim(t0 + 180_000, &keyed)), "lyyyyy");
    }

    #[test]
    fn urls_carry_the_centre_and_the_spec_radius() {
        assert_eq!(spec(SourceId::OpenSky).url(None), "https://opensky-network.org/api/states/all");
        assert_eq!(
            spec(SourceId::AdsbFi).url(Some((41.0, -73.0))),
            "https://opendata.adsb.fi/api/v3/lat/41/lon/-73/dist/250"
        );
        assert_eq!(spec(SourceId::AdsbLol).url(Some((50.0, 8.6))), "https://api.adsb.lol/v2/point/50/8.6/250");
        assert_eq!(
            spec(SourceId::FlyItaly).url(Some((45.0, 9.0))),
            "https://api.flyitalyadsb.com/v2/lat/45/lon/9/dist/500"
        );
    }

    #[test]
    fn a_failure_never_pulls_the_next_poll_earlier() {
        let mut s = Scheduler::default();
        let t0 = 1_000_000_000;
        s.claim(t0, &Config::default());
        let fail = PollOutcome::Failed { error: "429".into(), retry_after_ms: None };
        s.record(SourceId::OpenSky, t0, &fail);
        assert_eq!(s.sources[0].next_due_ms, t0 + 900_000);
        s.record(SourceId::AdsbFi, t0, &fail);
        s.record(SourceId::AdsbFi, t0, &fail);
        assert_eq!(s.sources[1].next_due_ms, t0 + 120_000);
        assert_eq!(s.sources[1].failures, 2);
        s.record(SourceId::AdsbFi, t0, &PollOutcome::Ok { fixes: 3 });
        assert_eq!(s.sources[1].failures, 0);
        assert_eq!(s.sources[1].last_error.as_deref(), Some("429"));
    }

    #[test]
    fn calls_of_one_source_start_at_least_its_gap_apart_across_ticks() {
        let mut s = Scheduler::default();
        let t0 = 1_000_000_000;
        assert_eq!(s.wait_ms(SourceId::AdsbFi, t0), 0);
        s.started(SourceId::AdsbFi, t0);
        assert_eq!(s.wait_ms(SourceId::AdsbFi, t0 + 400), 850);
        assert_eq!(s.wait_ms(SourceId::AdsbFi, t0 + 1_250), 0);
        assert_eq!(s.wait_ms(SourceId::FlyItaly, t0 + 400), 0, "each source has its own gap");
        s.started(SourceId::FlyItaly, t0);
        assert_eq!(s.wait_ms(SourceId::FlyItaly, t0 + 1_100), 900);
        // adsb.fi's next call also starts a second after the last reply began. The others
        // have no such bound.
        s.replied(SourceId::AdsbFi, t0 + 200);
        assert_eq!(s.wait_ms(SourceId::AdsbFi, t0 + 400), 850);
        s.replied(SourceId::AdsbFi, t0 + 900);
        assert_eq!(s.wait_ms(SourceId::AdsbFi, t0 + 1_300), 600);
        s.replied(SourceId::FlyItaly, t0 + 1_900);
        assert_eq!(s.wait_ms(SourceId::FlyItaly, t0 + 1_950), 50);
        // A new tick does not reset the gap.
        s.claim(t0 + 500, &Config { flyitaly_key: true, ..Config::default() });
        assert_eq!(s.wait_ms(SourceId::FlyItaly, t0 + 500), 1_500);
    }

    /// Runs ticks as the shell does, with adsb.fi alone. Each call's request takes
    /// `uplink(n)` ms to reach the feed, which answers 100 ms later, and the reply's body
    /// takes 150 ms more. `refused(n, start_ms)` says whether the feed answers call `n` with
    /// a `429`. Returns when each request reached the feed, and the errors.
    fn run_ticks(
        s: &mut Scheduler,
        ticks: i64,
        uplink: impl Fn(usize) -> i64,
        mut refused: impl FnMut(usize, i64) -> bool,
    ) -> (Vec<i64>, usize) {
        const BUDGET_MS: i64 = 53_000;
        let fi = SourceId::AdsbFi;
        let cfg = Config { disabled: SourceId::ALL.map(|id| id != fi), ..Config::default() };
        let t0 = 1_798_390_800_000;
        let (mut arrivals, mut errors) = (Vec::new(), 0);
        for tick in 0..ticks {
            let started = t0 + tick * TICK_MS;
            let mut now = started;
            for source in s.claim(now, &cfg) {
                let wait = s.wait_ms(source, now);
                if now + wait - started > BUDGET_MS {
                    continue;
                }
                now += wait;
                s.started(source, now);
                let n = arrivals.len();
                arrivals.push(now + uplink(n));
                let answered = now + uplink(n) + 100;
                s.replied(source, answered);
                now = answered + 150;
                let outcome = match refused(n, now) {
                    true => PollOutcome::Failed { error: "HTTP 429".into(), retry_after_ms: None },
                    false => PollOutcome::Ok { fixes: 1 },
                };
                errors += usize::from(outcome != PollOutcome::Ok { fixes: 1 });
                if !s.record(source, now, &outcome) {
                    break;
                }
            }
        }
        (arrivals, errors)
    }

    /// A request's way to the feed, 20 to 2,019 ms, from a fixed sequence: mostly fast,
    /// and one in eight as slow as a connection that had to be opened again.
    fn uplink_ms(n: usize) -> i64 {
        let x = (n as u64 + 1).wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407) >> 33;
        20 + if x.is_multiple_of(8) { (x / 8 % 2_000) as i64 } else { (x / 8 % 60) as i64 }
    }

    #[test]
    fn requests_reach_adsb_fi_at_least_a_second_apart_however_long_each_takes_to_get_there() {
        // What the feed sees is the start plus the way there, and the way varies. Starts
        // 1.1 s apart, which is what this backend did until 27 December 2026, reach the
        // feed 0.82 s apart when one request takes 300 ms and the next 20 ms. A request
        // that takes 1.5 s, answered 0.1 s later, let the next one start at once: 0.12 s.
        let seen = |gap_ms: i64, starts_after_reply: bool, (slow, fast): (i64, i64)| {
            let next_start = if starts_after_reply { gap_ms.max(slow + 100) } else { gap_ms };
            next_start + fast - slow
        };
        assert_eq!(seen(1_100, false, (300, 20)), 820);
        assert_eq!(seen(1_100, true, (1_500, 20)), 120);

        let gaps = |arrivals: &[i64]| arrivals.windows(2).map(|w| w[1] - w[0]).collect::<Vec<i64>>();
        // The same two requests now, and then an hour of them.
        let (arrivals, _) = run_ticks(&mut Scheduler::default(), 1, |n| [300, 20, 1_500, 20][n % 4], |_, _| false);
        assert_eq!(gaps(&arrivals)[..3], [1_120, 2_730, 1_120]);
        let (arrivals, _) = run_ticks(&mut Scheduler::default(), 60, uplink_ms, |_, _| false);
        let least = gaps(&arrivals).into_iter().min().unwrap();
        assert!(least >= 1_000, "{least}");
        assert!(arrivals.len() > 2_000, "{}", arrivals.len());
        // With every request as fast as the last, a tick makes all its 40 calls, 1.25 s
        // apart, and the last starts 48.75 s into the minute.
        let (arrivals, _) = run_ticks(&mut Scheduler::default(), 60, |_| 20, |_, _| false);
        assert_eq!(arrivals.len(), 2_400);
        assert!(gaps(&arrivals[..40]).iter().all(|&g| g == 1_250));
        assert_eq!(arrivals[39] - arrivals[0], 48_750);
    }

    #[test]
    fn a_first_429_pauses_adsb_fi_and_a_repeated_one_backs_off() {
        let fi = SourceId::AdsbFi;
        let refuse = |retry_after_ms| PollOutcome::Failed { error: "HTTP 429".into(), retry_after_ms };
        let ok = PollOutcome::Ok { fixes: 1 };
        let t0 = 1_000_000_000;
        let mut s = Scheduler::default();
        s.claim(t0, &Config::default());
        let due = s.sources[fi.index()].next_due_ms;
        // The first: the round goes on after 5 s, then with calls 2.5 s apart for 30 s.
        s.started(fi, t0);
        assert!(s.record(fi, t0 + 300, &refuse(None)));
        assert_eq!((s.sources[fi.index()].failures, s.sources[fi.index()].next_due_ms), (0, due));
        assert_eq!(s.sources[fi.index()].last_error.as_deref(), Some("HTTP 429"));
        assert_eq!(s.wait_ms(fi, t0 + 300), 5_000);
        s.started(fi, t0 + 5_300);
        assert!(s.record(fi, t0 + 5_600, &ok));
        assert_eq!(s.wait_ms(fi, t0 + 5_600), 2_200);
        s.started(fi, t0 + 34_000);
        assert_eq!(s.wait_ms(fi, t0 + 35_299), 1_201);
        assert_eq!(s.wait_ms(fi, t0 + 35_300), 0, "1.25 s again");
        // A second inside those 30 s ends the round for 60 s, and the next ones double.
        let mut s = Scheduler::default();
        assert!(s.record(fi, t0, &refuse(None)));
        assert!(s.record(fi, t0 + 6_000, &ok));
        assert!(!s.record(fi, t0 + 9_000, &refuse(None)));
        assert_eq!(s.sources[fi.index()].next_due_ms, t0 + 69_000);
        assert!(!s.record(fi, t0 + 69_000, &refuse(None)));
        assert_eq!(s.sources[fi.index()].next_due_ms, t0 + 189_000);
        assert!(!s.record(fi, t0 + 189_000, &refuse(None)));
        assert_eq!((s.sources[fi.index()].failures, s.sources[fi.index()].next_due_ms), (3, t0 + 429_000));
        // After a success and 30 quiet seconds a 429 is a first one again.
        assert!(s.record(fi, t0 + 429_000, &ok));
        assert!(s.record(fi, t0 + 500_000, &refuse(None)));
        // `Retry-After` is waited out: in the tick up to 10 s, and as a backoff beyond.
        let mut s = Scheduler::default();
        assert!(s.record(fi, t0, &refuse(Some(8_000))));
        assert_eq!(s.wait_ms(fi, t0), 8_000);
        let mut s = Scheduler::default();
        assert!(!s.record(fi, t0, &refuse(Some(90_000))));
        assert_eq!(s.sources[fi.index()].next_due_ms, t0 + 90_000);
        // Any other failure ends adsb.fi's round, and so does a 429 after one.
        let mut s = Scheduler::default();
        assert!(!s.record(fi, t0, &PollOutcome::Failed { error: "timeout".into(), retry_after_ms: None }));
        assert!(!s.record(fi, t0 + 60_000, &refuse(None)));
        assert_eq!(s.sources[fi.index()].next_due_ms, t0 + 180_000);
        // The other feeds have no pause: a 429 ends their round.
        for source in [SourceId::OpenSky, SourceId::AdsbLol, SourceId::FlyItaly] {
            assert!(!Scheduler::default().record(source, t0, &refuse(None)), "{source:?}");
        }
        assert!(is_rate_header("Retry-After") && is_rate_header("x-ratelimit-remaining"));
        assert!(is_rate_header("X-Rate-Limit-Retry-After-Seconds") && !is_rate_header("cf-ray"));
    }

    /// The pattern of 27 December 2026 from 17:00 UTC: a `429` every three and a half minutes.
    #[test]
    fn an_hour_of_429s_every_few_minutes_keeps_nine_calls_in_ten() {
        let hour = |every_ms: i64| {
            let mut next = 1_798_390_800_000 + every_ms;
            run_ticks(
                &mut Scheduler::default(),
                60,
                |_| 20,
                move |_, now| {
                    let refused = now >= next;
                    next += if refused { every_ms } else { 0 };
                    refused
                },
            )
        };
        let (arrivals, errors) = hour(210_000);
        println!("{} calls, {errors} errors", arrivals.len());
        // Until 27 December 2026 a tick made 44 calls and a 429 ended the round and cost
        // the next: 1,800 calls in this hour, of 2,640 without an error.
        assert_eq!((arrivals.len(), errors), (2_241, 17));
        // The feed refusing every call gets 7 calls in the hour, not 2,400.
        let (arrivals, errors) = run_ticks(&mut Scheduler::default(), 60, |_| 20, |_, _| true);
        assert_eq!((arrivals.len(), errors), (7, 7));
    }

    #[test]
    fn a_spent_monthly_quota_stops_the_source_until_the_next_month() {
        assert_eq!(month_quota(Some("1234"), Some(" 300000 ")), Some((1_234, 300_000)));
        assert_eq!(month_quota(Some("1234"), None), None);
        assert_eq!(month_quota(Some("-1"), Some("300000")), None);
        assert_eq!(month_quota(Some("0"), Some("0")), None, "no quota is no guard");

        let keyed = Config { flyitaly_key: true, ..Config::default() };
        let nov_30 = 1_796_040_000_000; // 2026-11-30 12:00 UTC
        let dec_1 = 1_796_083_200_000;
        let mut s = Scheduler::default();
        s.claim(nov_30, &keyed);
        assert!(!s.note_quota(SourceId::FlyItaly, nov_30, 284_999, 300_000));
        assert!(s.note_quota(SourceId::FlyItaly, nov_30, 285_000, 300_000), "95% of 300,000");
        let st = &s.sources[SourceId::FlyItaly.index()];
        assert_eq!((st.used_month, st.quota_month, st.next_due_ms), (Some(285_000), Some(300_000), dec_1));
        // No FlyItalyADSB call in any tick before December. adsb.fi keeps its 40.
        for t in (nov_30 + 60_000..dec_1 - DUE_SLACK_MS).step_by(60_000) {
            let slots = s.claim(t, &keyed);
            assert!(!slots.contains(&SourceId::FlyItaly), "called at {t}");
            assert_eq!(slots.iter().filter(|&&id| id == SourceId::AdsbFi).count(), 40);
        }
        assert!(s.claim(dec_1, &keyed).contains(&SourceId::FlyItaly));
        // A failure's backoff never shortens the stop, and the stop never shortens a backoff.
        s.note_quota(SourceId::FlyItaly, dec_1 + 5 * DAY_MS, 299_000, 300_000);
        s.record(
            SourceId::FlyItaly,
            dec_1 + 5 * DAY_MS,
            &PollOutcome::Failed { error: "HTTP 429".into(), retry_after_ms: Some(60_000) },
        );
        assert_eq!(s.sources[SourceId::FlyItaly.index()].next_due_ms, 1_798_761_600_000, "2027-01-01");
    }

    #[test]
    fn a_quota_spent_early_in_a_month_is_checked_again_daily() {
        let at = |iso_ms: i64| quota_resume_ms(iso_ms);
        // 2026-12-31 23:59:59 to 2027-01-01.
        assert_eq!(at(1_798_761_599_000), 1_798_761_600_000);
        // 2027-01-01 00:00 and 2027-01-02 05:00 are early in the month: the next UTC day.
        assert_eq!(at(1_798_761_600_000), 1_798_761_600_000 + DAY_MS);
        assert_eq!(at(1_798_866_000_000), 1_798_934_400_000);
        // 2027-01-03 23:59:59 is still early; 2027-01-04 00:00 waits for February.
        assert_eq!(at(1_799_020_799_000), 1_799_020_800_000);
        assert_eq!(at(1_799_020_800_000), 1_801_440_000_000);
        // 2028-02-29 10:00 to 2028-03-01, a leap day.
        assert_eq!(at(1_835_431_200_000), 1_835_481_600_000);
        for days in [-1, 0, 59, 10_957, 20_788, 2_932_896] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days, "{y}-{m}-{d}");
        }
    }

    #[test]
    fn token_body_is_form_encoded() {
        assert_eq!(
            opensky_token_body("me@x", "a b&c"),
            "grant_type=client_credentials&client_id=me%40x&client_secret=a%20b%26c"
        );
    }
}
