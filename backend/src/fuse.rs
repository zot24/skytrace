//! Picks one fix per aircraft from the latest fix of each feed.
//!
//! Feeds disagree mostly because their fixes have different ages, so every comparison
//! happens after dead-reckoning each fix to the same instant.

use crate::feeds;
use crate::model::{EARTH_RADIUS_M, Fix, MPS_PER_KT, PerSource, SourceSet, distance_m};

/// Older fixes are not candidates.
pub const MAX_AGE_MS: i64 = 60_000;

// The error model. These are guesses, tuned only against a few minutes of Frankfurt and
// London traffic. `err_at = epu + gs * resolution / 2 + age * (AGE_M_PER_S + AGE_SPEED_SHARE * gs)`.
/// Metres per second of age at any speed: latency the timestamp does not show.
pub const AGE_M_PER_S: f64 = 1.0;
/// Share of the ground speed, per second of age, that dead reckoning can miss in a turn
/// or a speed change.
pub const AGE_SPEED_SHARE: f64 = 0.03;
/// Two fixes agree when they are within `AGREE_FACTOR * (err_a + err_b) + AGREE_SLACK_M`.
pub const AGREE_FACTOR: f64 = 2.0;
pub const AGREE_SLACK_M: f64 = 100.0;

fn gs_mps(gs_kt: Option<f32>) -> f64 {
    gs_kt.map_or(0.0, |kt| f64::from(kt) * MPS_PER_KT)
}

/// How many metres the error of a fix grows per second of age. A missing speed counts as 0.
pub fn err_growth_m_per_s(gs_kt: Option<f32>) -> f64 {
    AGE_M_PER_S + AGE_SPEED_SHARE * gs_mps(gs_kt)
}

/// Where `fix` would be at `t_ms`, moving along its track at its ground speed.
/// Fixes on the ground, or without speed or track, stay put.
pub fn project(fix: &Fix, t_ms: i64) -> (f64, f64) {
    let (Some(gs), Some(track)) = (fix.gs_kt, fix.track_deg) else {
        return (fix.lat, fix.lon);
    };
    if fix.ground {
        return (fix.lat, fix.lon);
    }
    let d = f64::from(gs) * MPS_PER_KT * (t_ms - fix.at_ms) as f64 / 1000.0;
    let track = f64::from(track).to_radians();
    let lat = fix.lat + (d * track.cos() / EARTH_RADIUS_M).to_degrees();
    let cos_lat = fix.lat.to_radians().cos().max(1e-6);
    let mut lon = fix.lon + (d * track.sin() / (EARTH_RADIUS_M * cos_lat)).to_degrees();
    if lon > 180.0 {
        lon -= 360.0;
    } else if lon < -180.0 {
        lon += 360.0;
    }
    (lat.clamp(-90.0, 90.0), lon)
}

/// Expected position error in metres of `fix` dead-reckoned to `t_ms`.
pub fn err_at(fix: &Fix, t_ms: i64) -> f64 {
    let res_s = feeds::spec(fix.source).time_resolution_ms as f64 / 1000.0;
    let age_s = ((t_ms - fix.at_ms) as f64 / 1000.0).max(0.0);
    f64::from(fix.epu_m) + gs_mps(fix.gs_kt) * res_s / 2.0 + age_s * err_growth_m_per_s(fix.gs_kt)
}

#[derive(Clone, PartialEq, Debug)]
pub struct Decision {
    /// The fix to serve.
    pub fix: Fix,
    pub err_m: f32,
    /// Number of candidates.
    pub sources: u8,
    /// Candidates that agree with the best one, the best one included.
    pub agree: u8,
    /// The feeds whose candidate does not agree with the best one.
    pub outliers: SourceSet,
    /// Each candidate's distance from the served fix at `now`, when there are two or more.
    pub deviations: PerSource<f32>,
    /// True when the previously served fix was kept by the consistency rule.
    pub kept_served: bool,
    /// Whether the previously served fix agrees with the best candidate, when there was one.
    pub served_agrees: Option<bool>,
}

struct Projected<'a> {
    fix: &'a Fix,
    at: (f64, f64),
    err: f64,
}

impl<'a> Projected<'a> {
    fn new(fix: &'a Fix, now_ms: i64) -> Self {
        Projected { fix, at: project(fix, now_ms), err: err_at(fix, now_ms) }
    }

    fn agrees(&self, other: &Projected) -> bool {
        let d = distance_m(self.at.0, self.at.1, other.at.0, other.at.1);
        d <= AGREE_FACTOR * (self.err + other.err) + AGREE_SLACK_M
    }
}

/// `candidates` holds the latest fix of each source for one aircraft. `served` is the fix
/// served last time. It acts as a continuity witness and keeps the served fix time from
/// going backwards unless the best candidate disagrees with it.
pub fn fuse(candidates: &[&Fix], served: Option<&Fix>, now_ms: i64) -> Option<Decision> {
    let cands: Vec<Projected> =
        candidates.iter().filter(|f| f.at_ms >= now_ms - MAX_AGE_MS).map(|f| Projected::new(f, now_ms)).collect();
    if cands.is_empty() {
        return None;
    }
    let witness = served.filter(|s| s.at_ms >= now_ms - MAX_AGE_MS).map(|s| Projected::new(s, now_ms));

    // Another candidate counts two and the witness one, so the witness breaks ties but
    // can never outvote a real source.
    let support = |i: usize| -> usize {
        let others = (0..cands.len()).filter(|&j| j != i && cands[i].agrees(&cands[j])).count();
        let w = witness.as_ref().is_some_and(|w| w.agrees(&cands[i]));
        2 * others + usize::from(w)
    };
    let scored: Vec<(usize, usize)> = (0..cands.len()).map(|i| (i, support(i))).collect();
    let &(best, _) = scored
        .iter()
        .min_by(|&&(a, sa), &&(b, sb)| {
            let (ca, cb) = (&cands[a], &cands[b]);
            sb.cmp(&sa)
                .then(ca.err.total_cmp(&cb.err))
                .then(cb.fix.at_ms.cmp(&ca.fix.at_ms))
                .then(ca.fix.source.cmp(&cb.fix.source))
        })
        .expect("at least one candidate");
    let best = &cands[best];

    let served_agrees = witness.as_ref().map(|w| w.agrees(best));
    let kept_served = served_agrees == Some(true) && witness.as_ref().is_some_and(|w| w.fix.at_ms > best.fix.at_ms);
    let chosen = if kept_served { witness.as_ref().expect("witness") } else { best };

    let outliers: SourceSet = cands.iter().filter(|c| !c.agrees(best)).map(|c| c.fix.source).collect();
    let deviations = if cands.len() >= 2 {
        cands.iter().map(|c| (c.fix.source, distance_m(c.at.0, c.at.1, chosen.at.0, chosen.at.1) as f32)).collect()
    } else {
        PerSource::default()
    };
    Some(Decision {
        fix: *chosen.fix,
        err_m: chosen.err as f32,
        sources: cands.len() as u8,
        agree: (cands.len() - outliers.len()) as u8,
        outliers,
        deviations,
        kept_served,
        served_agrees,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feeds::{parse_adsbfi, parse_adsblol, parse_opensky};
    use crate::model::{FixKind, Icao, SourceId};

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    const FRA_NOW: i64 = 1_795_826_661_000;
    const SHARED: [&str; 6] = ["a48850", "a49375", "45cf24", "80159e", "4caff6", "4b9069"];

    fn fra() -> Vec<Fix> {
        let mut all = parse_adsbfi(&fixture("fra-adsbfi.json")).unwrap();
        all.extend(parse_adsblol(&fixture("fra-adsblol.json")).unwrap());
        all.extend(parse_opensky(&fixture("fra-opensky.json")).unwrap());
        all.into_iter().map(|r| r.fix).collect()
    }

    fn for_aircraft(all: &[Fix], hex: &str) -> Vec<Fix> {
        let icao = Icao::parse(hex).unwrap();
        all.iter().filter(|f| f.icao == icao).cloned().collect()
    }

    fn refs(fixes: &[Fix]) -> Vec<&Fix> {
        fixes.iter().collect()
    }

    fn deviation(d: &Decision, source: SourceId) -> f32 {
        d.deviations.get(source).unwrap()
    }

    /// Moves a fix `m` metres north.
    fn shifted(mut f: Fix, m: f64) -> Fix {
        f.lat += (m / EARTH_RADIUS_M).to_degrees();
        f
    }

    #[test]
    fn three_feeds_over_frankfurt_agree() {
        let all = fra();
        for hex in SHARED {
            let fixes = for_aircraft(&all, hex);
            assert_eq!(fixes.len(), 3, "{hex}");
            let d = fuse(&refs(&fixes), None, FRA_NOW).unwrap();
            assert_eq!(d.sources, 3);
            assert_eq!(d.agree, 3, "{hex}");
            assert!(d.outliers.is_empty(), "{hex}: {:?}", d.outliers);
            assert!(matches!(d.fix.source, SourceId::AdsbFi | SourceId::AdsbLol), "{hex}");
            let os = deviation(&d, SourceId::OpenSky);
            assert!(os < 150.0, "{hex}: OpenSky is {os} m off");
            assert_eq!(deviation(&d, d.fix.source), 0.0);
        }
    }

    #[test]
    fn a_source_shifted_5_km_is_an_outlier() {
        let all = fra();
        for hex in SHARED {
            for bad in [SourceId::OpenSky, SourceId::AdsbFi, SourceId::AdsbLol] {
                let fixes: Vec<Fix> = for_aircraft(&all, hex)
                    .into_iter()
                    .map(|f| if f.source == bad { shifted(f, 5_000.0) } else { f })
                    .collect();
                let d = fuse(&refs(&fixes), None, FRA_NOW).unwrap();
                assert_eq!(d.outliers, SourceSet::from_iter([bad]), "{hex} with {bad:?} shifted");
                assert_ne!(d.fix.source, bad);
                assert_eq!(d.agree, 2);
                assert!(deviation(&d, bad) > 4_500.0);
            }
        }
    }

    fn cruise(source: SourceId, at_ms: i64, nac_p: u8) -> Fix {
        let base = Fix {
            source,
            icao: Icao(0xabcdef),
            at_ms: FRA_NOW - 10_000,
            lat: 50.0,
            lon: 8.0,
            alt_ft: Some(35_000),
            ground: false,
            gs_kt: Some(400.0),
            track_deg: Some(90.0),
            kind: FixKind::Adsb,
            epu_m: crate::model::epu_m(FixKind::Adsb, Some(nac_p)),
            tele: crate::model::Telemetry::default(),
        };
        // Put the fix where the aircraft is at `at_ms`.
        let (lat, lon) = project(&base, at_ms);
        Fix { at_ms, lat, lon, ..base }
    }

    #[test]
    fn a_newer_served_fix_that_agrees_is_kept() {
        let fi = cruise(SourceId::AdsbFi, FRA_NOW - 4_000, 11);
        let lol = cruise(SourceId::AdsbLol, FRA_NOW - 1_000, 7);
        let without = fuse(&[&fi, &lol], None, FRA_NOW).unwrap();
        assert_eq!(without.fix, fi, "the more precise, older fix is best on its own");

        let d = fuse(&[&fi, &lol], Some(&lol), FRA_NOW).unwrap();
        assert!(d.kept_served);
        assert_eq!(d.served_agrees, Some(true));
        assert_eq!(d.fix, lol);
        assert!(d.outliers.is_empty());
    }

    #[test]
    fn an_out_voted_served_fix_is_dropped_even_if_newer() {
        // The served fix is the newest and the most precise, and it is still a candidate.
        // Two sources that agree with each other must still outvote it.
        let fi = shifted(cruise(SourceId::AdsbFi, FRA_NOW - 500, 11), 5_000.0);
        let lol = cruise(SourceId::AdsbLol, FRA_NOW - 3_000, 9);
        let os = cruise(SourceId::OpenSky, FRA_NOW - 3_000, 9);
        let d = fuse(&[&os, &fi, &lol], Some(&fi), FRA_NOW).unwrap();
        assert!(!d.kept_served);
        assert_eq!(d.served_agrees, Some(false));
        assert!(d.fix.at_ms < fi.at_ms);
        assert_eq!(d.fix, lol);
        assert_eq!(d.outliers, SourceSet::from_iter([SourceId::AdsbFi]));
    }

    #[test]
    fn the_witness_breaks_a_two_source_tie() {
        let fi = shifted(cruise(SourceId::AdsbFi, FRA_NOW - 1_000, 11), 5_000.0);
        let lol = cruise(SourceId::AdsbLol, FRA_NOW - 2_000, 8);
        assert_eq!(fuse(&[&fi, &lol], None, FRA_NOW).unwrap().fix, fi);
        let d = fuse(&[&fi, &lol], Some(&lol), FRA_NOW).unwrap();
        assert_eq!(d.fix, lol);
        assert_eq!(d.outliers, SourceSet::from_iter([SourceId::AdsbFi]));
    }

    #[test]
    fn stale_candidates_are_ignored() {
        let old = cruise(SourceId::OpenSky, FRA_NOW - 61_000, 10);
        assert_eq!(fuse(&[&old], None, FRA_NOW), None);
        let fresh = cruise(SourceId::AdsbFi, FRA_NOW - 1_000, 10);
        let d = fuse(&[&old, &fresh], None, FRA_NOW).unwrap();
        assert_eq!(d.sources, 1);
        assert!(d.deviations.is_empty());
    }

    #[test]
    fn projection_moves_along_the_track() {
        let f = cruise(SourceId::AdsbFi, FRA_NOW, 10);
        let (lat, lon) = project(&f, FRA_NOW + 10_000);
        let moved = distance_m(f.lat, f.lon, lat, lon);
        assert!((moved - 400.0 * MPS_PER_KT * 10.0).abs() < 1.0, "{moved}");
        assert!(lon > f.lon && (lat - f.lat).abs() < 1e-6);
        let parked = Fix { ground: true, ..f };
        assert_eq!(project(&parked, FRA_NOW + 10_000), (f.lat, f.lon));
    }

    #[test]
    fn error_grows_with_age_and_speed() {
        let f = cruise(SourceId::OpenSky, FRA_NOW, 10);
        let gs = 400.0 * MPS_PER_KT;
        // 10 m epu + half of OpenSky's 1 s resolution.
        assert!((err_at(&f, FRA_NOW) - (10.0 + gs / 2.0)).abs() < 1e-6);
        let later = err_at(&f, FRA_NOW + 5_000);
        assert!((later - (10.0 + gs / 2.0 + 5.0 * (1.0 + 0.03 * gs))).abs() < 1e-6);
        assert!((err_growth_m_per_s(f.gs_kt) - (later - err_at(&f, FRA_NOW)) / 5.0).abs() < 1e-9);
        assert_eq!(err_growth_m_per_s(None), 1.0);
    }
}
