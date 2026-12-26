//! The feed parsers as they were first written: the whole reply read into a `Value` tree,
//! and the fields looked up in it. They take about 10 times the reply's size in memory, so
//! the Worker does not use them. They stay as the statement of what a reply means: the
//! tests of `feeds` hold the parsers that read a reply as a stream to these, reply by reply.

use serde_json::Value;

use crate::feeds::{FT_PER_M, FeedError, MAX_SEEN_POS_S, NowUnit, in_range, whole};
use crate::model::{self, Emergency, Fix, FixKind, Icao, MPS_PER_KT, Report, SourceId, Squawk, Telemetry, Text, epu_m};

pub(crate) fn parse_readsb(source: SourceId, unit: NowUnit, body: &str) -> Result<Vec<Report>, FeedError> {
    let doc: Value = serde_json::from_str(body).map_err(|e| FeedError::Json(e.to_string()))?;
    let now = num(&doc["now"]).ok_or(FeedError::Shape("no `now`"))?;
    let now = match unit {
        NowUnit::Millis => now,
        NowUnit::Seconds => now * 1000.0,
    };
    let rows = doc.get("ac").or_else(|| doc.get("aircraft")).ok_or(FeedError::Shape("no `ac` array"))?;
    let rows = match rows {
        Value::Array(rows) => rows.as_slice(),
        Value::Null => &[],
        _ => return Err(FeedError::Shape("`ac` is not an array")),
    };
    Ok(rows.iter().filter_map(|row| readsb_fix(source, now, row)).collect())
}

fn readsb_fix(source: SourceId, now_ms: f64, row: &Value) -> Option<Report> {
    let icao = Icao::parse(row["hex"].as_str()?)?;
    let (lat, lon) = (num(&row["lat"])?, num(&row["lon"])?);
    if !in_range(lat, lon) {
        return None;
    }
    let seen_pos = num(&row["seen_pos"])?.max(0.0);
    if seen_pos > MAX_SEEN_POS_S {
        return None;
    }
    let kind = row["type"].as_str().map_or(FixKind::Other, FixKind::from_readsb);
    let nac_p = row["nac_p"].as_u64().and_then(|n| u8::try_from(n).ok());
    let ground = row["alt_baro"].as_str() == Some("ground");
    let alt = num(&row["alt_baro"]).or_else(|| num(&row["alt_geom"]));
    Some(Report {
        fix: Fix {
            source,
            icao,
            at_ms: (now_ms - seen_pos * 1000.0).round() as i64,
            lat,
            lon,
            alt_ft: alt.map(|a| a.round() as i32),
            ground,
            gs_kt: num(&row["gs"]).map(|v| v as f32),
            track_deg: num(&row["track"]).or_else(|| num(&row["true_heading"])).map(|v| v as f32),
            kind,
            epu_m: epu_m(kind, nac_p),
            tele: readsb_telemetry(row),
        },
        callsign: row["flight"].as_str().and_then(model::callsign),
        reg: text(&row["r"]),
        type_code: text(&row["t"]),
        category: text(&row["category"]),
    })
}

pub(crate) fn parse_opensky(body: &str) -> Result<Vec<Report>, FeedError> {
    let doc: Value = serde_json::from_str(body).map_err(|e| FeedError::Json(e.to_string()))?;
    let states = match &doc["states"] {
        Value::Array(states) => states.as_slice(),
        Value::Null if doc.get("time").is_some() => &[],
        _ => return Err(FeedError::Shape("no `states` array")),
    };
    Ok(states.iter().filter_map(opensky_fix).collect())
}

fn opensky_fix(state: &Value) -> Option<Report> {
    let s = state.as_array()?;
    let at = |i: usize| s.get(i).unwrap_or(&Value::Null);
    let icao = Icao::parse(at(0).as_str()?)?;
    let time_position = num(at(3))?;
    let (lon, lat) = (num(at(5))?, num(at(6))?);
    if !in_range(lat, lon) {
        return None;
    }
    let kind = at(16).as_i64().map_or(FixKind::Other, FixKind::from_opensky);
    let alt_m = num(at(7)).or_else(|| num(at(13)));
    Some(Report {
        fix: Fix {
            source: SourceId::OpenSky,
            icao,
            at_ms: (time_position * 1000.0).round() as i64,
            lat,
            lon,
            alt_ft: alt_m.map(|m| (m * FT_PER_M).round() as i32),
            ground: at(8).as_bool().unwrap_or(false),
            gs_kt: num(at(9)).map(|mps| (mps / MPS_PER_KT) as f32),
            track_deg: num(at(10)).map(|v| v as f32),
            kind,
            epu_m: epu_m(kind, None),
            tele: Telemetry {
                squawk: at(14).as_str().and_then(Squawk::parse),
                // OpenSky does not say which vertical rate this is. It is kept as barometric.
                baro_rate_fpm: whole(num(at(11)).map(|mps| mps * FT_PER_M * 60.0)),
                alt_geom_ft: whole(num(at(13)).map(|m| m * FT_PER_M)),
                ..Telemetry::default()
            },
        },
        callsign: at(1).as_str().and_then(model::callsign),
        reg: None,
        type_code: None,
        // OpenSky sends a category only with `extended=1`. Over Frankfurt on 6 December 2026 it
        // was 0 or 1, no information, for all 30 aircraft, so the backend does not ask for it.
        category: None,
    })
}

/// The fields of a readsb row that are not part of its position. readsb leaves a field out
/// when the aircraft did not send it.
fn readsb_telemetry(row: &Value) -> Telemetry {
    let heading = |key: &str| num(&row[key]).map(|v| v as f32);
    Telemetry {
        squawk: row["squawk"].as_str().and_then(Squawk::parse),
        emergency: row["emergency"].as_str().and_then(Emergency::from_readsb),
        baro_rate_fpm: whole(num(&row["baro_rate"])),
        geom_rate_fpm: whole(num(&row["geom_rate"])),
        alt_geom_ft: whole(num(&row["alt_geom"])),
        mag_heading: heading("mag_heading"),
        true_heading: heading("true_heading"),
        ias_kt: whole(num(&row["ias"])),
        tas_kt: whole(num(&row["tas"])),
        mach: num(&row["mach"]).map(|v| v as f32),
        nav_alt_ft: whole(num(&row["nav_altitude_mcp"]).or_else(|| num(&row["nav_altitude_fms"]))),
        nav_heading: heading("nav_heading"),
        wind_dir: whole(num(&row["wd"])),
        wind_kt: whole(num(&row["ws"])),
        oat_c: whole(num(&row["oat"])),
        tat_c: whole(num(&row["tat"])),
    }
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64().filter(|x| x.is_finite())
}

fn text(v: &Value) -> Option<Text> {
    let s = v.as_str()?.trim();
    (!s.is_empty()).then(|| Text::new(s))
}
