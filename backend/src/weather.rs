//! Airport weather: the latest METAR of an airport, from the data API of the NOAA Aviation
//! Weather Center, <https://aviationweather.gov/data/api/>. The apps ask this backend, never
//! that API: a browser cannot, since it sends no `Access-Control-Allow-Origin`, and one
//! cache here serves every client.
//!
//! Its terms, read on 27 December 2026: "All requests are rate limited to 100 requests per
//! minute", "Set a custom user agent", "Consider product update frequency. For example most
//! METARs update once per hour". The data is a work of the US government and in the public
//! domain. So a report is asked for one station at a time, when a client opens that
//! airport, kept for [`FRESH_MS`], and no more than [`BUDGET`] requests leave in a minute
//! whatever the clients ask. The API's file of every station's METAR is 260 KB gzipped a
//! minute, far more than the few airports open at a time, and would have to be inflated here.
//!
//! This module decides and decodes, and fetches nothing: `shell.rs` makes the request.

use std::collections::HashMap;

use serde::Serialize;
use serde_json::{Value, json};

use crate::airports::AirportId;

/// Who to credit, in every reply.
pub const SOURCE: &str = "NOAA Aviation Weather Center";
pub const SOURCE_URL: &str = "https://aviationweather.gov/";

/// How long a report is served before the source is asked again. Most stations report once
/// or twice an hour, and a special report can come between.
pub const FRESH_MS: i64 = 5 * 60_000;
/// How long "this station has no report" is believed.
pub const NONE_MS: i64 = 30 * 60_000;
/// A report older than this is not served when the source cannot be asked: it would be
/// yesterday's weather.
pub const STALE_MS: i64 = 2 * 3_600_000;
/// The most requests to the source in any 60 s. Its limit is 100.
pub const BUDGET: usize = 30;
const _: () = assert!(BUDGET < 100);
/// After a failed request for a station, how long before it is asked again.
pub const RETRY_MS: i64 = 30_000;

/// The request for one station's latest METAR.
pub fn url(station: &str) -> String {
    format!("https://aviationweather.gov/api/data/metar?ids={station}&format=json")
}

/// The station to ask about for an airport: its ICAO code. `None` for an airport that has
/// only OurAirports' own ident, which no METAR is filed under.
pub fn station(airport: AirportId) -> Option<&'static str> {
    Some(airport.get().ident).filter(|i| i.len() == 4 && i.bytes().all(|b| b.is_ascii_uppercase()))
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Wind {
    /// Where it blows from, in degrees. Null when calm or variable.
    pub dir_deg: Option<u16>,
    pub variable: bool,
    pub speed: u16,
    pub gust: Option<u16>,
    /// `kt` or `m/s`, as the station reports.
    pub unit: &'static str,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Pressure {
    /// Hectopascals, or inches of mercury to two decimals, as the station reports.
    pub value: f64,
    pub unit: &'static str,
}

/// One METAR, with the parts of it a person glances at. A part that could not be read is
/// null, and `raw` is always the whole report.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Report {
    pub raw: String,
    /// When it was observed. Null when the source did not say.
    pub observed_ms: Option<i64>,
    /// The weather when there is some, such as `Light rain`, or else the sky, such as `Overcast`.
    pub conditions: Option<String>,
    pub temp_c: Option<i32>,
    pub dewpoint_c: Option<i32>,
    pub humidity_pct: Option<u8>,
    pub wind: Option<Wind>,
    pub pressure: Option<Pressure>,
}

const WEATHER: [(&str, &str); 11] = [
    ("TS", "Thunderstorm"),
    ("FZRA", "Freezing rain"),
    ("SN", "Snow"),
    ("RA", "Rain"),
    ("DZ", "Drizzle"),
    ("SH", "Showers"),
    ("FG", "Fog"),
    ("BR", "Mist"),
    ("HZ", "Haze"),
    ("GR", "Hail"),
    ("FU", "Smoke"),
];

/// From clear to obscured: the densest layer names the sky.
const COVER: [(&str, &str); 9] = [
    ("SKC", "Clear"),
    ("CLR", "Clear"),
    ("NSC", "Clear"),
    ("CAVOK", "Clear"),
    ("FEW", "Few clouds"),
    ("SCT", "Scattered clouds"),
    ("BKN", "Broken clouds"),
    ("OVC", "Overcast"),
    ("VV", "Sky obscured"),
];

fn digits(s: &str) -> Option<u16> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok()).flatten()
}

/// `25013KT`, `VRB03KT`, `18012G25KT`, `09004MPS`.
fn wind(token: &str) -> Option<Wind> {
    let (rest, unit) = match (token.strip_suffix("KT"), token.strip_suffix("MPS")) {
        (Some(rest), _) => (rest, "kt"),
        (_, Some(rest)) => (rest, "m/s"),
        _ => return None,
    };
    let (dir, rest) = rest.split_at_checked(3)?;
    let (speed, gust) = match rest.split_once('G') {
        Some((speed, gust)) => (speed, Some(gust)),
        None => (rest, None),
    };
    let in_range = |s: &str| (2..=3).contains(&s.len());
    if !in_range(speed) || gust.is_some_and(|g| !in_range(g)) {
        return None;
    }
    let variable = dir == "VRB";
    let speed = digits(speed)?;
    let dir_deg = if variable || speed == 0 { None } else { Some(digits(dir)?) };
    if !variable && digits(dir).is_none() {
        return None;
    }
    Some(Wind { dir_deg, variable, speed, gust: gust.map(digits).unwrap_or(None), unit })
}

/// `11/07`, `M02/M05`, `03/`.
fn temperatures(token: &str) -> Option<(i32, Option<i32>)> {
    let one = |s: &str| -> Option<i32> {
        let (sign, s) = s.strip_prefix('M').map_or((1, s), |s| (-1, s));
        (s.len() == 2).then(|| digits(s)).flatten().map(|v| sign * i32::from(v))
    };
    let (temp, dew) = token.split_once('/')?;
    let temp = one(temp)?;
    if dew.is_empty() { Some((temp, None)) } else { Some((temp, Some(one(dew)?))) }
}

/// `Q1019` or `A2992`.
fn pressure(token: &str) -> Option<Pressure> {
    let value = |s: &str| (s.len() == 4).then(|| digits(s)).flatten();
    if let Some(hpa) = token.strip_prefix('Q').and_then(value) {
        return Some(Pressure { value: f64::from(hpa), unit: "hPa" });
    }
    let inhg = token.strip_prefix('A').and_then(value)?;
    Some(Pressure { value: f64::from(inhg) / 100.0, unit: "inHg" })
}

/// `-RA`, `+TSRA`, `VCSH`, `BR`: the first kind of [`WEATHER`] the group names.
fn weather(token: &str) -> Option<String> {
    let code = token.trim_start_matches(['+', '-']);
    let code = code.strip_prefix("VC").unwrap_or(code);
    if code.is_empty() || code.len() > 8 || !code.bytes().all(|b| b.is_ascii_uppercase()) {
        return None;
    }
    let (_, word) = WEATHER.iter().find(|(key, _)| code.contains(key))?;
    Some(match token.as_bytes()[0] {
        b'+' => format!("Heavy {}", word.to_lowercase()),
        b'-' => format!("Light {}", word.to_lowercase()),
        _ => (*word).to_string(),
    })
}

/// Magnus formula, to a whole percent.
fn humidity(temp: i32, dew: i32) -> u8 {
    let e = |x: f64| (17.625 * x / (243.04 + x)).exp();
    (100.0 * e(f64::from(dew)) / e(f64::from(temp))).round().clamp(0.0, 100.0) as u8
}

/// Reads a METAR. Only the observation counts: the remarks, and a trend that says what is
/// expected, are left alone. The groups before the time, `METAR`, `COR` and the station, are
/// skipped, so a station such as `EGSH` is not read as showers.
pub fn decode(raw: &str, observed_ms: Option<i64>) -> Report {
    let is_time = |t: &str| t.len() == 7 && t.ends_with('Z') && t[..6].bytes().all(|b| b.is_ascii_digit());
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    let start = tokens.iter().position(|t| is_time(t)).map_or(0, |i| i + 1);
    let mut report = Report {
        raw: raw.trim().to_string(),
        observed_ms,
        conditions: None,
        temp_c: None,
        dewpoint_c: None,
        humidity_pct: None,
        wind: None,
        pressure: None,
    };
    let mut said: Option<String> = None;
    let mut sky: Option<usize> = None;
    for token in tokens[start..].iter().take_while(|t| !["RMK", "TEMPO", "BECMG"].contains(t)) {
        if let Some(w) = wind(token) {
            report.wind = Some(w);
        } else if let Some((temp, dew)) = temperatures(token) {
            (report.temp_c, report.dewpoint_c) = (Some(temp), dew);
        } else if let Some(p) = pressure(token) {
            report.pressure = Some(p);
        } else if let Some(rank) = COVER.iter().position(|(key, _)| token.starts_with(key)) {
            sky = sky.max(Some(rank));
        } else if said.is_none() {
            said = weather(token);
        }
    }
    report.conditions = said.or_else(|| sky.map(|rank| COVER[rank].1.to_string()));
    if let (Some(temp), Some(dew)) = (report.temp_c, report.dewpoint_c) {
        report.humidity_pct = Some(humidity(temp, dew));
    }
    report
}

/// What the source's reply holds for `station`: its latest report, or `Ok(None)` when it
/// has none, which the source says with an empty list or an empty body. `Err` for a body
/// that is not such a reply.
pub fn parse(body: &str, station: &str) -> Result<Option<Report>, String> {
    if body.trim().is_empty() {
        return Ok(None);
    }
    let rows: Vec<Value> = serde_json::from_str(body).map_err(|e| format!("not a METAR list: {e}"))?;
    let latest = rows
        .iter()
        .filter(|r| {
            r["icaoId"].as_str() == Some(station) && r["rawOb"].as_str().is_some_and(|raw| !raw.trim().is_empty())
        })
        .max_by_key(|r| r["obsTime"].as_i64().unwrap_or(0));
    Ok(latest.map(|r| {
        let observed_ms = r["obsTime"].as_i64().filter(|s| *s > 0).map(|s| s * 1000);
        decode(r["rawOb"].as_str().unwrap_or_default(), observed_ms)
    }))
}

struct Entry {
    /// When the source last answered for this station.
    at_ms: i64,
    report: Option<Report>,
    /// When a request for it last failed, after `at_ms`.
    failed_ms: Option<i64>,
}

/// What to do for a request.
#[derive(Debug, PartialEq)]
pub enum Plan {
    /// Answer with this status and body.
    Answer(u16, Value),
    /// Ask the source for this station, then call [`Cache::fetched`] or [`Cache::failed`].
    Fetch(&'static str),
}

/// Every station's latest answer, in memory. It is lost at a restart and asked for again.
#[derive(Default)]
pub struct Cache {
    entries: HashMap<AirportId, Entry>,
    /// When each request of the last minute left.
    sent_ms: Vec<i64>,
}

impl Cache {
    /// Answers from what is held when it is fresh enough, and otherwise says to ask the
    /// source, if a request may leave now. A request that may not is answered with what is
    /// held, however old up to [`STALE_MS`], or a `503`.
    pub fn plan(&mut self, airport: AirportId, now_ms: i64) -> Plan {
        let Some(station) = station(airport) else {
            return Plan::Answer(404, json!({ "error": format!("no weather report for {}", airport.get().ident) }));
        };
        if let Some(entry) = self.entries.get(&airport) {
            let keep = if entry.report.is_some() { FRESH_MS } else { NONE_MS };
            if now_ms - entry.at_ms < keep {
                return self.answer(airport, now_ms);
            }
            if entry.failed_ms.is_some_and(|at| now_ms - at < RETRY_MS) {
                return self.answer(airport, now_ms);
            }
        }
        self.sent_ms.retain(|at| now_ms - at < 60_000);
        if self.sent_ms.len() >= BUDGET {
            return self.answer(airport, now_ms);
        }
        self.sent_ms.push(now_ms);
        Plan::Fetch(station)
    }

    /// The source's reply for an airport: see [`parse`].
    pub fn fetched(&mut self, airport: AirportId, body: &str, now_ms: i64) -> Plan {
        match station(airport).ok_or_else(|| "no station".to_string()).and_then(|s| parse(body, s)) {
            Ok(report) => {
                self.entries.insert(airport, Entry { at_ms: now_ms, report, failed_ms: None });
                self.answer(airport, now_ms)
            }
            Err(_) => self.failed(airport, now_ms),
        }
    }

    /// The request for an airport failed: what is held is served while it is not too old.
    pub fn failed(&mut self, airport: AirportId, now_ms: i64) -> Plan {
        match self.entries.get_mut(&airport) {
            Some(entry) => entry.failed_ms = Some(now_ms),
            None => {
                self.entries.insert(airport, Entry { at_ms: i64::MIN / 2, report: None, failed_ms: Some(now_ms) });
            }
        }
        self.answer(airport, now_ms)
    }

    fn answer(&self, airport: AirportId, now_ms: i64) -> Plan {
        let ident = airport.get().ident;
        let unavailable = || {
            Plan::Answer(
                503,
                json!({ "error": format!("the weather source did not answer for {ident}: try again in a minute") }),
            )
        };
        let Some(entry) = self.entries.get(&airport) else { return unavailable() };
        let age = now_ms - entry.at_ms;
        match &entry.report {
            Some(report) if age < STALE_MS => Plan::Answer(200, reply(airport, report, entry.at_ms, now_ms)),
            None if age < NONE_MS => Plan::Answer(404, json!({ "error": format!("no weather report for {ident}") })),
            _ => unavailable(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// The body of `/v1/airports/{code}/weather`.
pub fn reply(airport: AirportId, report: &Report, fetched_ms: i64, now_ms: i64) -> Value {
    let a = airport.get();
    json!({
        "now_ms": now_ms,
        "airport": { "icao": a.ident, "iata": Some(a.iata).filter(|s| !s.is_empty()), "lat": a.lat, "lon": a.lon },
        "fetched_ms": fetched_ms,
        "observed_ms": report.observed_ms,
        "raw": report.raw,
        "conditions": report.conditions,
        "temp_c": report.temp_c,
        "dewpoint_c": report.dewpoint_c,
        "humidity_pct": report.humidity_pct,
        "wind": report.wind,
        "pressure": report.pressure,
        "source": SOURCE,
        "source_url": SOURCE_URL,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::airports;

    /// The reply of `https://aviationweather.gov/api/data/metar?ids=EGLL&format=json` on
    /// 27 December 2026 at 14:07 UTC, whole.
    pub const EGLL: &str = r#"[{"icaoId":"EGLL","receiptTime":"2026-12-27T13:55:05.583Z","obsTime":1798379400,"reportTime":"2026-12-27T14:00:00.000Z","temp":11,"dewp":7,"wdir":250,"wspd":13,"visib":"6+","altim":1019,"qcField":19,"metarType":"METAR","rawOb":"METAR EGLL 271350Z COR AUTO 25013KT 9999 BKN023 11/07 Q1019 NOSIG","lat":51.477,"lon":-0.461,"elev":26,"name":"London/Heathrow Intl, EN, GB","cover":"BKN","clouds":[{"cover":"BKN","base":2300}],"fltCat":"MVFR"}]"#;

    const T0: i64 = 1_798_380_000_000;

    fn egll() -> AirportId {
        airports::find("EGLL").unwrap()
    }

    #[test]
    fn a_metar_is_read_for_what_a_person_glances_at() {
        let r = parse(EGLL, "EGLL").unwrap().unwrap();
        assert_eq!(r.raw, "METAR EGLL 271350Z COR AUTO 25013KT 9999 BKN023 11/07 Q1019 NOSIG");
        assert_eq!(r.observed_ms, Some(1_798_379_400_000));
        assert_eq!(r.conditions.as_deref(), Some("Broken clouds"));
        assert_eq!((r.temp_c, r.dewpoint_c, r.humidity_pct), (Some(11), Some(7), Some(76)));
        assert_eq!(r.wind, Some(Wind { dir_deg: Some(250), variable: false, speed: 13, gust: None, unit: "kt" }));
        assert_eq!(r.pressure, Some(Pressure { value: 1019.0, unit: "hPa" }));

        // Weather comes before the sky, the densest layer names the sky, and remarks are not read.
        let r = decode("KJFK 271351Z 18012G25KT 3SM -RA BR FEW008 OVC015 M02/M05 A2992 RMK AO2 TSB32 SLP132", None);
        assert_eq!(r.conditions.as_deref(), Some("Light rain"));
        assert_eq!((r.temp_c, r.dewpoint_c, r.humidity_pct), (Some(-2), Some(-5), Some(80)));
        assert_eq!(r.wind, Some(Wind { dir_deg: Some(180), variable: false, speed: 12, gust: Some(25), unit: "kt" }));
        assert_eq!(r.pressure, Some(Pressure { value: 29.92, unit: "inHg" }));
        let sky = |raw: &str| decode(raw, None).conditions;
        assert_eq!(sky("LEBL 271400Z 00000KT CAVOK 14/08 Q1021").as_deref(), Some("Clear"));
        assert_eq!(sky("LEBL 271400Z VRB03KT 9999 FEW020 BKN040 SCT100 14/08 Q1021").as_deref(), Some("Broken clouds"));
        assert_eq!(sky("UUEE 271400Z 09004MPS 0400 +SN VV002 M12/M14 Q1002").as_deref(), Some("Heavy snow"));
        assert_eq!(sky("EDDF 271350Z 24008KT 9999 VCSH SCT030 08/04 Q1015").as_deref(), Some("Showers"));
        // A station whose letters spell a weather code, and a trend that expects rain: neither is the weather.
        assert_eq!(sky("METAR EGSH 271350Z 25010KT 9999 FEW030 10/06 Q1018").as_deref(), Some("Few clouds"));
        assert_eq!(sky("KBRO 271353Z 16008KT 10SM CLR 24/18 A3001").as_deref(), Some("Clear"));
        assert_eq!(
            sky("EGLL 271350Z 25013KT 9999 SCT030 11/07 Q1019 TEMPO 4000 RA BKN008").as_deref(),
            Some("Scattered clouds")
        );

        // Calm, variable, metres a second, and what cannot be read.
        let blows = |raw: &str| decode(raw, None).wind.unwrap();
        assert_eq!(blows("LEBL 271400Z 00000KT CAVOK").dir_deg, None);
        assert_eq!(
            blows("LEBL 271400Z VRB03KT CAVOK"),
            Wind { dir_deg: None, variable: true, speed: 3, gust: None, unit: "kt" }
        );
        assert_eq!(blows("UUEE 271400Z 09004MPS CAVOK").unit, "m/s");
        assert_eq!(blows("KDEN 271353Z 270105G120KT 10SM").gust, Some(120));
        let bare = decode("EGLL 271350Z AUTO ///// //// // ////// Q////", None);
        assert_eq!((bare.wind, bare.temp_c, bare.pressure, bare.conditions), (None, None, None, None));
        assert_eq!(decode("EGLL 271350Z 25013KT 03/ Q1019", None).dewpoint_c, None);
        assert_eq!(decode("", None).raw, "");
    }

    #[test]
    fn a_reply_without_the_station_has_no_report() {
        assert_eq!(parse("[]", "EGLL"), Ok(None));
        assert_eq!(parse("", "EGLL"), Ok(None));
        assert_eq!(parse(EGLL, "KJFK"), Ok(None), "another station's report is not this one's");
        assert!(parse("<html>blocked</html>", "EGLL").is_err());
        assert!(parse(r#"{"error":"rate limit"}"#, "EGLL").is_err());
    }

    #[test]
    fn a_report_is_fetched_once_and_served_from_memory_until_it_is_old() {
        let mut cache = Cache::default();
        assert_eq!(cache.plan(egll(), T0), Plan::Fetch("EGLL"));
        assert_eq!(url("EGLL"), "https://aviationweather.gov/api/data/metar?ids=EGLL&format=json");
        let Plan::Answer(200, body) = cache.fetched(egll(), EGLL, T0 + 400) else { panic!("no answer") };
        let keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "now_ms",
                "airport",
                "fetched_ms",
                "observed_ms",
                "raw",
                "conditions",
                "temp_c",
                "dewpoint_c",
                "humidity_pct",
                "wind",
                "pressure",
                "source",
                "source_url"
            ]
        );
        assert_eq!(body["airport"], json!({ "icao": "EGLL", "iata": "LHR", "lat": 51.4707, "lon": -0.4599 }));
        assert_eq!(body["wind"], json!({ "dir_deg": 250, "variable": false, "speed": 13, "gust": null, "unit": "kt" }));
        assert_eq!(body["pressure"], json!({ "value": 1019.0, "unit": "hPa" }));
        assert_eq!((&body["source"], &body["source_url"]), (&json!(SOURCE), &json!(SOURCE_URL)));
        // By its IATA code or its ICAO code, it is one airport and one entry.
        for later in [1_000, FRESH_MS - 1] {
            let Plan::Answer(200, again) = cache.plan(airports::find("LHR").unwrap(), T0 + 400 + later) else {
                panic!("asked the source again after {later} ms")
            };
            assert_eq!((&again["raw"], &again["fetched_ms"]), (&body["raw"], &json!(T0 + 400)));
            assert_eq!(again["now_ms"], T0 + 400 + later);
        }
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.plan(egll(), T0 + 400 + FRESH_MS), Plan::Fetch("EGLL"));
    }

    #[test]
    fn a_source_that_fails_leaves_the_last_report_and_is_not_asked_at_once_again() {
        let mut cache = Cache::default();
        // Nothing held and the source fails: there is nothing to say.
        assert_eq!(cache.plan(egll(), T0), Plan::Fetch("EGLL"));
        assert!(matches!(cache.failed(egll(), T0 + 100), Plan::Answer(503, _)));
        assert!(matches!(cache.plan(egll(), T0 + RETRY_MS - 1), Plan::Answer(503, _)), "not asked again within 30 s");
        assert_eq!(cache.plan(egll(), T0 + 100 + RETRY_MS), Plan::Fetch("EGLL"));
        let got = T0 + 200 + RETRY_MS;
        assert!(matches!(cache.fetched(egll(), EGLL, got), Plan::Answer(200, _)));
        // Old now, and the source answers with a page: the report held is served, until it is 2 hours old.
        assert_eq!(cache.plan(egll(), got + FRESH_MS), Plan::Fetch("EGLL"));
        let Plan::Answer(200, held) = cache.fetched(egll(), "<html>", got + FRESH_MS + 50) else { panic!("dropped") };
        assert_eq!(held["fetched_ms"], got);
        assert!(matches!(cache.plan(egll(), got + FRESH_MS + 1_000), Plan::Answer(200, _)));
        assert_eq!(cache.plan(egll(), got + STALE_MS), Plan::Fetch("EGLL"));
        assert!(matches!(cache.failed(egll(), got + STALE_MS), Plan::Answer(503, _)));
    }

    #[test]
    fn a_station_without_a_report_says_so_and_is_asked_again_only_after_half_an_hour() {
        let mut cache = Cache::default();
        assert_eq!(cache.plan(egll(), T0), Plan::Fetch("EGLL"));
        let Plan::Answer(404, body) = cache.fetched(egll(), "[]", T0) else { panic!("no answer") };
        assert_eq!(body, json!({ "error": "no weather report for EGLL" }));
        assert!(matches!(cache.plan(egll(), T0 + NONE_MS - 1), Plan::Answer(404, _)));
        assert_eq!(cache.plan(egll(), T0 + NONE_MS), Plan::Fetch("EGLL"));
        // An airport with no ICAO code has no station, and the source is never asked.
        let odd = (0..u16::MAX).map(AirportId::from_index).find(|a| station(*a).is_none());
        if let Some(odd) = odd {
            assert!(matches!(cache.plan(odd, T0), Plan::Answer(404, _)));
        }
    }

    #[test]
    fn no_more_than_the_budget_leaves_in_a_minute_whatever_is_asked() {
        let mut cache = Cache::default();
        let stations: Vec<AirportId> =
            (0..2_000).map(AirportId::from_index).filter(|a| station(*a).is_some()).take(BUDGET + 20).collect();
        assert_eq!(stations.len(), BUDGET + 20);
        // Each request that leaves is answered: the station has no report.
        let sent = |cache: &mut Cache, at: i64| {
            let asked: Vec<AirportId> =
                stations.iter().copied().filter(|a| matches!(cache.plan(*a, at), Plan::Fetch(_))).collect();
            for a in &asked {
                cache.fetched(*a, "[]", at);
            }
            asked.len()
        };
        assert_eq!(sent(&mut cache, T0), BUDGET);
        assert_eq!(sent(&mut cache, T0 + 59_999), 0);
        // A minute on, the ones that never got asked are.
        assert_eq!(sent(&mut cache, T0 + 60_000), 20);
    }
}
