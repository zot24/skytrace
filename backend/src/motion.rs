//! Decides when an aircraft is stationary. A pure reducer over served fixes and silence.

use crate::model::{Fix, distance_m};

/// At or below this ground speed a fix is still.
pub const STILL_KT: f32 = 3.0;
/// At or above this ground speed a fix leaves. The gap to `STILL_KT` is hysteresis.
pub const LEAVE_KT: f32 = 6.0;
/// A fix leaves when it is farther than `max(LEAVE_MIN_M, LEAVE_EPU_FACTOR * epu)` from the anchor.
pub const LEAVE_MIN_M: f64 = 75.0;
pub const LEAVE_EPU_FACTOR: f64 = 2.0;
/// Still this long opens a stay.
pub const DWELL_MS: i64 = 5 * 60_000;
/// Silence this long after a still fix ends settling: parked on the ground, moving in the air.
pub const SILENCE_MS: i64 = 3 * 60_000;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Motion {
    Moving { last_ms: i64 },
    Settling { anchor: (f64, f64), since_ms: i64, last_ms: i64, ground: bool },
    Stationary { anchor: (f64, f64), since_ms: i64, last_seen_ms: i64, ground: bool },
}

impl Default for Motion {
    fn default() -> Self {
        Motion::Moving { last_ms: i64::MIN }
    }
}

impl Motion {
    /// Time of the last fix stepped.
    pub fn last_ms(&self) -> i64 {
        match *self {
            Motion::Moving { last_ms } | Motion::Settling { last_ms, .. } => last_ms,
            Motion::Stationary { last_seen_ms, .. } => last_seen_ms,
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Motion::Moving { .. } => "moving",
            Motion::Settling { .. } => "settling",
            Motion::Stationary { .. } => "stationary",
        }
    }

    pub fn since_ms(&self) -> Option<i64> {
        match *self {
            Motion::Moving { .. } => None,
            Motion::Settling { since_ms, .. } | Motion::Stationary { since_ms, .. } => Some(since_ms),
        }
    }

    pub fn is_stationary(&self) -> bool {
        matches!(self, Motion::Stationary { .. })
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum StayEvent {
    Opened { since_ms: i64, anchor: (f64, f64), ground: bool },
    Closed { since_ms: i64, ended_ms: i64, last_seen_ms: i64 },
}

pub fn is_still(fix: &Fix) -> bool {
    match fix.gs_kt {
        Some(gs) => gs <= STILL_KT,
        None => fix.ground,
    }
}

fn leaves(fix: &Fix, anchor: (f64, f64)) -> bool {
    let radius = LEAVE_MIN_M.max(LEAVE_EPU_FACTOR * f64::from(fix.epu_m));
    fix.gs_kt.is_some_and(|gs| gs >= LEAVE_KT) || distance_m(anchor.0, anchor.1, fix.lat, fix.lon) > radius
}

/// The state after leaving: settling again at once if this fix is itself still.
fn after_leaving(fix: &Fix) -> Motion {
    if is_still(fix) {
        Motion::Settling { anchor: (fix.lat, fix.lon), since_ms: fix.at_ms, last_ms: fix.at_ms, ground: fix.ground }
    } else {
        Motion::Moving { last_ms: fix.at_ms }
    }
}

pub fn step(motion: Motion, fix: &Fix) -> (Motion, Option<StayEvent>) {
    let t = fix.at_ms;
    if t <= motion.last_ms() {
        return (motion, None);
    }
    match motion {
        Motion::Moving { .. } => (after_leaving(fix), None),
        Motion::Settling { anchor, since_ms, ground, .. } => {
            if leaves(fix, anchor) {
                return (after_leaving(fix), None);
            }
            let still = is_still(fix);
            let ground = if still { fix.ground } else { ground };
            if still && t - since_ms >= DWELL_MS {
                let opened = StayEvent::Opened { since_ms, anchor, ground };
                return (Motion::Stationary { anchor, since_ms, last_seen_ms: t, ground }, Some(opened));
            }
            (Motion::Settling { anchor, since_ms, last_ms: t, ground }, None)
        }
        Motion::Stationary { anchor, since_ms, last_seen_ms, ground } => {
            if leaves(fix, anchor) {
                let closed = StayEvent::Closed { since_ms, ended_ms: t, last_seen_ms };
                return (after_leaving(fix), Some(closed));
            }
            (Motion::Stationary { anchor, since_ms, last_seen_ms: t, ground }, None)
        }
    }
}

/// Applies the passage of time with no new fix.
pub fn silence(motion: Motion, now_ms: i64) -> (Motion, Option<StayEvent>) {
    match motion {
        Motion::Settling { anchor, since_ms, last_ms, ground } if now_ms - last_ms >= SILENCE_MS => {
            if ground {
                // Transponders usually go off at the gate, so silence after a ground stop means parked.
                let opened = StayEvent::Opened { since_ms, anchor, ground };
                (Motion::Stationary { anchor, since_ms, last_seen_ms: last_ms, ground }, Some(opened))
            } else {
                (Motion::Moving { last_ms }, None)
            }
        }
        other => (other, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{FixKind, Icao, SourceId};

    const T0: i64 = 1_800_000_000_000;
    const MIN: i64 = 60_000;

    fn fix(at_ms: i64, gs_kt: Option<f32>, ground: bool) -> Fix {
        Fix {
            source: SourceId::AdsbFi,
            icao: Icao(0x4ca123),
            at_ms,
            lat: 51.47,
            lon: -0.45,
            alt_ft: None,
            ground,
            gs_kt,
            track_deg: None,
            kind: FixKind::Adsb,
            epu_m: 10.0,
            callsign: None,
            reg: None,
            type_code: None,
            category: None,
            tele: crate::model::Telemetry::default(),
        }
    }

    fn run(mut m: Motion, fixes: &[Fix]) -> (Motion, Vec<StayEvent>) {
        let mut events = Vec::new();
        for f in fixes {
            let (next, ev) = step(m, f);
            m = next;
            events.extend(ev);
        }
        (m, events)
    }

    #[test]
    fn five_minutes_still_opens_a_stay_from_the_first_still_fix() {
        let mut fixes = vec![fix(T0 - MIN, Some(15.0), true)];
        fixes.extend((0..=12).map(|i| fix(T0 + i * 30_000, Some(0.0), true)));
        let (m, events) = run(Motion::default(), &fixes);
        assert_eq!(events, [StayEvent::Opened { since_ms: T0, anchor: (51.47, -0.45), ground: true }]);
        assert_eq!(
            m,
            Motion::Stationary { anchor: (51.47, -0.45), since_ms: T0, last_seen_ms: T0 + 6 * MIN, ground: true }
        );
    }

    #[test]
    fn ground_silence_parks_with_the_first_still_since() {
        let fixes = [fix(T0, None, true), fix(T0 + 30_000, Some(1.0), true), fix(T0 + MIN, Some(0.0), true)];
        let (m, events) = run(Motion::default(), &fixes);
        assert!(events.is_empty());
        assert_eq!(silence(m, T0 + MIN + SILENCE_MS - 1), (m, None));
        let (m, ev) = silence(m, T0 + MIN + SILENCE_MS);
        assert_eq!(ev, Some(StayEvent::Opened { since_ms: T0, anchor: (51.47, -0.45), ground: true }));
        assert_eq!(m.last_ms(), T0 + MIN);
        // A parked aircraft stays parked however long it is silent.
        assert_eq!(silence(m, T0 + 30 * 24 * 60 * MIN), (m, None));
    }

    #[test]
    fn leaving_closes_the_stay_at_the_leaving_fix() {
        let fixes = [fix(T0, Some(0.0), true), fix(T0 + 5 * MIN, Some(0.0), true), fix(T0 + 20 * MIN, Some(2.0), true)];
        let (m, events) = run(Motion::default(), &fixes);
        assert_eq!(events.len(), 1);
        // 4 kt is neither still nor leaving: the stay holds.
        let (m, ev) = step(m, &fix(T0 + 21 * MIN, Some(4.0), true));
        assert_eq!(ev, None);
        let (m, ev) = step(m, &fix(T0 + 22 * MIN, Some(8.0), true));
        assert_eq!(ev, Some(StayEvent::Closed { since_ms: T0, ended_ms: T0 + 22 * MIN, last_seen_ms: T0 + 21 * MIN }));
        assert_eq!(m, Motion::Moving { last_ms: T0 + 22 * MIN });
    }

    #[test]
    fn a_still_fix_far_from_the_anchor_closes_and_settles_again() {
        let fixes = [fix(T0, Some(0.0), true), fix(T0 + 5 * MIN, Some(0.0), true)];
        let (m, _) = run(Motion::default(), &fixes);
        let towed = Fix { lat: 51.472, ..fix(T0 + 30 * MIN, Some(0.0), true) };
        let (m, ev) = step(m, &towed);
        assert!(matches!(ev, Some(StayEvent::Closed { ended_ms, .. }) if ended_ms == T0 + 30 * MIN));
        assert!(matches!(m, Motion::Settling { since_ms, .. } if since_ms == T0 + 30 * MIN));
    }

    #[test]
    fn airborne_silence_gives_no_stay() {
        let hover: Vec<Fix> = (0..4).map(|i| fix(T0 + i * 30_000, Some(0.0), false)).collect();
        let (m, events) = run(Motion::default(), &hover);
        assert!(events.is_empty());
        assert!(matches!(m, Motion::Settling { ground: false, .. }));
        let (m, ev) = silence(m, T0 + 90_000 + SILENCE_MS);
        assert_eq!(ev, None);
        assert_eq!(m, Motion::Moving { last_ms: T0 + 90_000 });
    }

    #[test]
    fn a_moving_fix_cancels_settling() {
        let (m, _) = run(Motion::default(), &[fix(T0, Some(0.0), true), fix(T0 + 4 * MIN, Some(0.0), true)]);
        let (m, ev) = step(m, &fix(T0 + 4 * MIN + 1, Some(12.0), true));
        assert_eq!((m, ev), (Motion::Moving { last_ms: T0 + 4 * MIN + 1 }, None));
    }

    #[test]
    fn an_old_fix_is_a_no_op() {
        let (m, _) = run(Motion::default(), &[fix(T0, Some(0.0), true)]);
        assert_eq!(step(m, &fix(T0, Some(30.0), true)), (m, None));
        assert_eq!(step(m, &fix(T0 - 1, Some(30.0), true)), (m, None));
    }

    #[test]
    fn no_speed_in_the_air_is_not_still() {
        let (m, _) = run(Motion::default(), &[fix(T0, None, false)]);
        assert_eq!(m, Motion::Moving { last_ms: T0 });
    }
}
