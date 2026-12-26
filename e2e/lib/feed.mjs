// Builds feed replies in the shape adsb.fi and adsb.lol send (readsb's JSON), from scripted
// aircraft. The row keys and value forms are those of the replies recorded in
// backend/tests/fixtures: `alt_baro` is a number or "ground", `flight` is padded to 8, and so on.

export const MIN = 60_000;

export const AIRPORTS = {
  EGLL: [51.4707, -0.4599],
  EGKK: [51.1487, -0.1857],
  EGBB: [52.4539, -1.748],
  EGSS: [51.885, 0.235],
};

const rad = (d) => (d * Math.PI) / 180;

export function distanceKm([lat1, lon1], [lat2, lon2]) {
  const a = Math.sin(rad(lat2 - lat1) / 2) ** 2 + Math.cos(rad(lat1)) * Math.cos(rad(lat2)) * Math.sin(rad(lon2 - lon1) / 2) ** 2;
  return 2 * 6371 * Math.asin(Math.sqrt(a));
}

function bearing([lat1, lon1], [lat2, lon2]) {
  const y = Math.sin(rad(lon2 - lon1)) * Math.cos(rad(lat2));
  const x = Math.cos(rad(lat1)) * Math.sin(rad(lat2)) - Math.sin(rad(lat1)) * Math.cos(rad(lat2)) * Math.cos(rad(lon2 - lon1));
  return ((Math.atan2(y, x) * 180) / Math.PI + 360) % 360;
}

/** Standing still at `pos`, transponder on. */
export const park = (pos) => () => ({ pos, alt: 'ground', gs: 0, track: 0 });

/** Rolling at 15 kt from `pos`, eastwards: 460 m a minute. `m0` is the minute it starts. */
export const taxi = (pos, m0) => (m) => ({ pos: [pos[0], pos[1] + (m - m0) * 0.0066], alt: 'ground', gs: 15, track: 90 });

/**
 * A flight from `from` to `to`. The last fix on the ground is at minute `off - 1`, the first in
 * the air at `off`, and the first back on the ground at `on`, at 120 kt. It climbs 2,000 ft a
 * minute to `cruise` and descends 1,500 ft a minute.
 */
export function flight(from, to, off, on, cruise) {
  const gs = (distanceKm(from, to) / 1.852 / (on - off + 1)) * 60;
  const track = bearing(from, to);
  return (m) => {
    const share = (m - off + 1) / (on - off + 1);
    const pos = [from[0] + (to[0] - from[0]) * share, from[1] + (to[1] - from[1]) * share];
    if (m >= on) return { pos: to, alt: 'ground', gs: 120, track };
    const up = (m - off + 1) * 2000;
    const down = (on - m) * 1500;
    const alt = Math.min(cruise, up, down);
    const rate = alt === cruise ? 0 : up < down ? 2000 : -1500;
    return { pos, alt, gs, track, rate };
  };
}

/**
 * One scripted aircraft: `phases` are `[fromMinute, toMinute, phase]`, both ends included, and
 * outside every phase the aircraft is not heard. `squawks` are `[fromMinute, toMinute, code]`.
 */
export function aircraft({ hex, callsign, reg, type, category = 'A3', phases, squawks = [] }) {
  return {
    hex,
    at(m) {
      const phase = phases.find(([a, b]) => m >= a && m <= b);
      if (!phase) return null;
      const squawk = squawks.find(([a, b]) => m >= a && m <= b)?.[2] ?? '2000';
      return { hex, callsign, reg, type, category, squawk, ...phase[2](m) };
    },
  };
}

/** A readsb row. `shift` moves the position by a few metres, as a second feed's would be. */
export function row(state, { seenPos = 0.4, shift = 0 } = {}) {
  const out = { hex: state.hex, type: 'adsb_icao' };
  if (state.callsign) out.flight = state.callsign.padEnd(8);
  if (state.reg) out.r = state.reg;
  if (state.type) out.t = state.type;
  out.alt_baro = state.alt;
  if (state.alt !== 'ground') {
    out.alt_geom = state.alt + 175;
    out.baro_rate = state.rate ?? 0;
  }
  out.gs = Number(state.gs.toFixed(1));
  out.track = Number(state.track.toFixed(2));
  if (state.squawk) {
    out.squawk = state.squawk;
    out.emergency = { 7700: 'general', 7600: 'nordo', 7500: 'unlawful' }[state.squawk] ?? 'none';
  }
  if (state.category) out.category = state.category;
  out.lat = Number((state.pos[0] + shift).toFixed(6));
  out.lon = Number(state.pos[1].toFixed(6));
  Object.assign(out, { nic: 8, rc: 186, seen_pos: seenPos, version: 2, nac_p: 10, nac_v: 2, sil: 3, alert: 0, spi: 0, mlat: [], tisb: [], messages: 1000, seen: 0.1, rssi: -12.5 });
  return out;
}

/** The replies of one tick at `nowMs`: adsb.fi's, and adsb.lol's of the same aircraft 20 m off. */
export function replies(states, nowMs) {
  const body = (opts) => JSON.stringify({ ac: states.map((s) => row(s, opts)), msg: 'No error', now: nowMs, total: states.length, ctime: nowMs, ptime: 3 });
  return { 'adsb.fi': body({ seenPos: 0.4 }), 'adsb.lol': body({ seenPos: 0.9, shift: 0.0002 }) };
}

/** A small deterministic generator, so a run can be repeated. */
export function random(seed) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
