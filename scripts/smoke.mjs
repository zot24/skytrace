// Headless end-to-end check of the built web app. Nothing leaves this machine: the backend, the map
// styles and the tiles are all answered here, so the live backend and the feeds are never touched.
// Run `npm run build` first, or `npm run check` for everything.
import { spawn } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { inflateSync } from 'node:zlib';
import { launch } from './chromium.mjs';
import { checkPlayback, playbackBackend } from './smoke-playback.mjs';

// Another checkout's run can hold the usual port: SKYTRACE_SMOKE_PORT picks another.
const port = Number(process.env.SKYTRACE_SMOKE_PORT) || 4173;
const base = `http://127.0.0.1:${port}`;
const OLD_API = 'http://old-backend.test'; // answers 404 for /v1/search and the flight routes, as a backend from before them does
const NEW_API = 'http://new-backend.test';
// The backend deployed before predictions: it has the flight routes, but no `predicted`, `inbound`, `bridged` or route lists.
const MID_API = 'http://mid-backend.test';
// The newer backend with a sky the favourites' step changes as it goes.
const STAR_API = 'http://star-backend.test';
const shots = process.env.SKYTRACE_SMOKE_SHOTS || join(tmpdir(), 'skytrace-smoke');

const server = spawn(process.execPath, ['node_modules/vite/bin/vite.js', 'preview', '--host', '127.0.0.1', '--port', String(port), '--strictPort'], {
  stdio: 'inherit',
  detached: true,
});

let done = false;
function finish(code) {
  if (done) return;
  done = true;
  try {
    process.kill(-server.pid, 'SIGTERM');
  } catch {
    server.kill('SIGTERM');
  }
  setTimeout(() => process.exit(code), 300);
}
server.on('exit', (code) => {
  if (!done) {
    console.error(`preview server exited early (${code})`);
    process.exit(code || 1);
  }
});

// ---------- a pretend backend

const LIVE = [
  { hex: 'aaa002', flight: 'POLICE1 ', r: 'EC-HEL', t: 'EC35', category: 'A7', alt_baro: 1200, gs: 90, track: 270, lat: 41.36, lon: 2.1 },
  { hex: '344099', flight: 'VLG1075 ', r: 'EC-LLJ', t: 'A320', category: 'A3', alt_baro: 1825, gs: 168, track: 19, lat: 41.22, lon: 2.05 },
  { hex: 'aaa001', flight: 'RYR6TL  ', r: 'EI-DAC', t: 'B738', category: 'A3', alt_baro: 36000, gs: 450, track: 80, lat: 41.37, lon: 1.95 },
  { hex: 'aaa003', flight: '', r: 'EC-ZZZ', category: 'A1', alt_baro: 3500, gs: 105, track: 140, lat: 41.25, lon: 1.93 },
  { hex: 'aaa004', flight: 'QTR146  ', r: 'A7-ALA', t: 'A359', category: 'A5', alt_baro: 38000, gs: 480, track: 255, lat: 41.23, lon: 2.18 },
  { hex: 'aaa005', flight: 'DEP123  ', r: 'EC-DEP', t: 'B738', category: 'A3', alt_baro: 6000, gs: 250, track: 5, lat: 41.39, lon: 2.085 },
  { hex: 'aaa006', flight: 'OLD45   ', r: 'EC-OLD', t: 'AT76', alt_baro: 9000, gs: 230, track: 200, lat: 41.33, lon: 1.9, seen_pos: 45 },
  { hex: 'aaa007', flight: 'TAXI7   ', r: 'EC-TAX', t: 'A21N', category: 'A3', alt_baro: 'ground', gs: 12, track: 70, lat: 41.3, lon: 2.078 },
];
const PARKED = { hex: '3420cc', flight: 'IBE04FR', r: 'EC-IZR', t: 'A320', category: 'A3', alt_baro: 'ground', track: 154.7 };

// A backend that counts each airport's ground says so in `airports`. An older one, and adsb.lol, do not.
function pointBody(counted = false) {
  const now = Date.now();
  return {
    ...(counted ? { airports: [{ icao: 'LEBL', lat: 41.2971, lon: 2.0785, parked: 87, moving: 4 }, { icao: 'LELL', lat: 41.5209, lon: 2.1051, parked: 0, moving: 0 }] } : {}),
    now,
    msg: 'No error',
    total: LIVE.length + 1,
    ac: [
      ...LIVE.map((row) => ({ seen_pos: 2.5, ...row })),
      { ...PARKED, lastPosition: { lat: 41.2898, lon: 2.0692, seen_pos: 14_400 }, parked_since: now - 4 * 3_600_000 },
    ],
  };
}

function historyBody(hex) {
  const now = Date.now();
  const min = 60_000;
  if (hex === '344099') {
    const t0 = now - 50 * min;
    const leg = [[0, 0, 8], [2, 0, 30], [3, 1800, 160], [8, 12000, 290], [15, 30000, 420], [22, 36000, 450], [34, 36000, 452], [40, 21000, 380], [45, 9000, 250], [49, 1825, 168]];
    return {
      icao: hex,
      stays: [{ started_ms: t0 - 300 * min, ended_ms: t0, last_seen_ms: t0, lat: 40.49, lon: -3.57, ground: true, callsign: 'VLG1074' }],
      segments: [{ started_ms: t0, ended_ms: null, open: true, points: leg.map(([m, alt, gs]) => [t0 + m * min, 40.49 + (m / 49) * 0.73, -3.57 + (m / 49) * 5.62, alt, gs, 70]) }],
    };
  }
  if (hex === '3420cc') {
    const t0 = now - 5 * 60 * min;
    const leg = [[0, 0, 20], [1, 2000, 160], [20, 34000, 440], [45, 3000, 180], [50, 0, 90]];
    return {
      icao: hex,
      stays: [{ started_ms: now - 4 * 60 * min, ended_ms: null, last_seen_ms: now - 4 * 60 * min, lat: 41.2898, lon: 2.0692, ground: true, callsign: 'IBE04FR' }],
      segments: [{ started_ms: t0, ended_ms: t0 + 50 * min, open: false, points: leg.map(([m, alt, gs]) => [t0 + m * min, 40.49 + (m / 50) * 0.8, -3.57 + (m / 50) * 5.64, alt, gs, 70]) }],
    };
  }
  return null;
}

// ---------- the flight routes, which only the newer pretend backend has

const START = Date.now();
const MIN = 60_000;
const place = { LEMD: { icao: 'LEMD', iata: 'MAD', lat: 40.4719, lon: -3.5626 }, LEBL: { icao: 'LEBL', iata: 'BCN', lat: 41.2971, lon: 2.0785 }, EGLL: { icao: 'EGLL', iata: 'LHR', lat: 51.4707, lon: -0.4599 }, LIRF: { icao: 'LIRF', iata: 'FCO', lat: 41.8003, lon: 12.2389 } };
const predicted = (to, over = {}) => ({ destination: to, source: 'learned', confidence: 0.86, observations: 12, distance_remaining_km: 9.4, eta_ms: START + 6 * MIN, ...over });
const VLG_T0 = START - 50 * MIN;
const VLG_TRACK = [[0, 0, 8], [2, 0, 30], [3, 1800, 160], [8, 12000, 290], [15, 30000, 420], [22, 36000, 450], [34, 36000, 452], [40, 21000, 380], [45, 9000, 250], [49, 1825, 168]];
function leg(over) {
  const first = over.first_seen_ms;
  return {
    id: `${over.icao}-${first}`, callsign: null, reg: null, type: null, status: 'landed', takeoff_ms: first + MIN, takeoff_observed: true,
    landed_ms: first + 80 * MIN, landing_observed: true, last_seen_ms: first + 80 * MIN, origin: null, destination: null, predicted: null, max_alt_ft: 36000,
    distance_km: 506.3, touch_and_goes: 0, last: { lat: 41.2971, lon: 2.0785, alt_ft: 0 }, ...over,
  };
}
const VLG = { icao: '344099', callsign: 'VLG1075', reg: 'EC-LLJ', type: 'A320' };
const LEGS = [
  leg({ ...VLG, first_seen_ms: VLG_T0, takeoff_ms: VLG_T0 + 3 * MIN, status: 'airborne', landed_ms: null, landing_observed: false, last_seen_ms: START, origin: place.LEMD, predicted: predicted(place.LEBL), last: { lat: 41.22, lon: 2.05, alt_ft: 1825 } }),
  leg({ ...VLG, callsign: 'VLG1074', first_seen_ms: VLG_T0 - 6 * 60 * MIN, origin: place.LEBL, destination: place.LEMD }),
  leg({ ...VLG, first_seen_ms: VLG_T0 - 24 * 60 * MIN, origin: place.LEMD, destination: place.LEBL }),
  leg({ ...VLG, first_seen_ms: VLG_T0 - 48 * 60 * MIN, takeoff_ms: null, takeoff_observed: false, status: 'lost', landed_ms: null, landing_observed: false, destination: null }),
];
// The page before LEGS: two flights of the same aircraft that the backend did not hear, from adsb.lol's archive.
const ARCHIVE = { source: 'adsb.lol archive', licence: 'ODbL-1.0', licence_url: 'https://opendatacommons.org/licenses/odbl/1-0/', url: 'https://github.com/adsblol', notice: 'Contains information from adsb.lol globe_history, which is made available here under the Open Database License (ODbL).' };
const OLDER = [
  leg({ ...VLG, callsign: 'VLG2204', first_seen_ms: VLG_T0 - 40 * 24 * 60 * MIN, origin: place.LEBL, destination: place.LIRF, source: ARCHIVE.source }),
  leg({ ...VLG, callsign: 'VLG2203', first_seen_ms: VLG_T0 - 41 * 24 * 60 * MIN, origin: place.LIRF, destination: place.LEBL, source: ARCHIVE.source }),
];
const RYR = leg({ icao: '4ca6fb', callsign: 'RYR922', reg: 'EI-DYX', type: 'B738', first_seen_ms: START - 150 * MIN, landed_ms: START - 22 * MIN, last_seen_ms: START - 22 * MIN, origin: place.EGLL, destination: place.LEBL, distance_km: 1147.9 });
const DEP = leg({ icao: 'aaa005', callsign: 'DEP123', reg: 'EC-DEP', type: 'B738', first_seen_ms: START - 4 * MIN, takeoff_ms: START - 3 * MIN, status: 'airborne', landed_ms: null, landing_observed: false, last_seen_ms: START, origin: place.LEBL, predicted: predicted(place.LEMD, { confidence: 0.9, observations: 21, distance_remaining_km: 471.2, eta_ms: START + 52 * MIN }) });
// Expected at Barcelona only because VRS publishes that route for its flight number: no confidence, and too slow a report for a time.
const INB = leg({ icao: 'ccc001', callsign: 'BAW478', reg: 'G-EUUA', type: 'A320', first_seen_ms: START - 100 * MIN, takeoff_ms: START - 99 * MIN, status: 'airborne', landed_ms: null, landing_observed: false, last_seen_ms: START, origin: place.EGLL, predicted: predicted(place.LEBL, { source: 'standing', confidence: null, observations: 0, distance_remaining_km: 412.3, eta_ms: null }), distance_km: 760 });
// A track as the older code stored it: level stretches of 20 minutes kept as their two ends.
const SPARSE = [[0, 0, 12], [1, 1500, 150], [10, 30000, 420], [20, 36000, 450], [40, 36000, 452], [60, 36000, 450], [68, 14000, 300], [74, 6000, 220], [78, 2000, 160], [80, 0, 120]];
const IBE = leg({ icao: '3420cc', callsign: 'IBE04FR', reg: 'EC-IZR', type: 'A320', first_seen_ms: START - 5 * 60 * MIN, landed_ms: START - 250 * MIN, last_seen_ms: START - 250 * MIN, origin: place.LEMD, destination: place.LEBL });

const PLAYBACK = playbackBackend(START, LEGS[2], ARCHIVE);

function legBody(id) {
  const found = [...LEGS, RYR, DEP, IBE, INB].find((l) => l.id === id);
  if (!found) return null;
  const from = found.origin ?? place.LEMD;
  const to = found.destination ?? place.LEBL;
  const first = found.first_seen_ms;
  const track = found === LEGS[0] ? VLG_TRACK : found === LEGS[1] ? SPARSE : [[0, 0, 12], [1, 1500, 150], [6, 16000, 330], [12, 30000, 420], [20, 36000, 450], [28, 36000, 452], [36, 36000, 455], [44, 36000, 455], [52, 36000, 452], [60, 36000, 450], [68, 14000, 300], [74, 6000, 220], [78, 2000, 160], [80, 0, 120]];
  const end = track[track.length - 1][0];
  // The backend marks the two long steps as flown: the aircraft was heard all the way along them.
  const bridged = track === SPARSE ? [first + 20 * MIN, first + 40 * MIN] : [];
  return { now_ms: Date.now(), flight: found, points: track.map(([m, alt, gs]) => [first + m * MIN, from.lat + (m / end) * (to.lat - from.lat), from.lon + (m / end) * (to.lon - from.lon), alt, gs, 70]), bridged };
}

/** A reply as the backend before predictions sent it: none of the keys that came with them. */
function older(v) {
  if (Array.isArray(v)) return v.map(older);
  if (!v || typeof v !== 'object') return v;
  const out = {};
  for (const [k, x] of Object.entries(v)) if (!['predicted', 'inbound', 'bridged', 'predictions'].includes(k)) out[k] = older(x);
  return out;
}

function flightRoutes(url) {
  const path = url.pathname;
  const now = Date.now();
  let m;
  if (path === '/v1/emergencies') {
    const row = { reg: null, type: null, ground: false, track: 95, fix_ms: now - 4000, src: 'adsb.fi', kind: 'adsb', err_m: 100, sources: 1, agree: 1, conflict: false, state: 'moving' };
    return { now_ms: now, count: 2, aircraft: [
      { ...row, icao: 'eee001', callsign: 'MAYDAY1', reg: 'EC-EMG', type: 'A320', lat: 41.42, lon: 2.3, alt_ft: 9000, gs_kt: 250, squawk: '7700', emergency: 'general', vert_rate_fpm: -2500 },
      { ...row, icao: 'eee002', callsign: 'MEDIC2', lat: 48.1, lon: 11.5, alt_ft: 4000, gs_kt: 130, squawk: '1000', emergency: 'lifeguard' },
    ] };
  }
  if (path === '/v1/stats') {
    const feed = (src, ok, live, extra = {}) => ({ src, ok, last_ok_ms: ok ? now - 9000 : null, failures: 0, last_error: null, last_error_ms: null, next_due_ms: now, live, hour: { hour_ms: now - 20 * MIN, polls: ok ? 88 : 0, errors: 0, fixes: live * 3 }, ...extra });
    return {
      now_ms: now, tracked: 30781, live: 7314, airborne: 6064, on_ground: 1250, parked: 17530, flights: { today: 41250, day_start_ms: now - 600 * MIN, airborne: 6040 },
      predictions: { routes: 61200, airborne: { learned: 2950, standing: 2100, none: 990 }, since_start: { learned: { right: 8120, wrong: 310, dropped: 95 }, standing: { right: 0, wrong: 0, dropped: 0 } } },
      feeds: [feed('opensky', true, 810), feed('adsb.fi', true, 6419), feed('adsb.lol', false, 85, { failures: 3, last_error: 'HTTP 429', last_error_ms: now - 30_000, last_ok_ms: now - 12 * MIN, hour: { hour_ms: now, polls: 9, errors: 3, fixes: 700 } }), feed('flyitaly', false, 0)],
      busiest_window_ms: 3_600_000,
      busiest_airports: [{ ...place.EGLL, departures: 38, arrivals: 41, movements: 79 }, { ...place.LEMD, departures: 30, arrivals: 22, movements: 52 }, { ...place.LEBL, departures: 12, arrivals: 19, movements: 31 }],
    };
  }
  if ((m = path.match(/^\/v1\/aircraft\/([0-9a-f]{6})\/flights$/))) {
    // The first page of the one aircraft with more says where the next begins, and before_ms brings it.
    if (m[1] === '344099' && url.searchParams.get('before_ms') === String(LEGS[3].first_seen_ms)) {
      return { icao: m[1], now_ms: now, count: 2, next_before_ms: null, flights: OLDER, archive: { ...ARCHIVE, count: 2 } };
    }
    const flights = m[1] === '344099' ? LEGS : m[1] === '3420cc' ? [IBE] : [];
    return { icao: m[1], now_ms: now, count: flights.length, next_before_ms: m[1] === '344099' ? LEGS[3].first_seen_ms : null, flights };
  }
  if ((m = path.match(/^\/v1\/flights\/([0-9a-f]{6}-\d+)$/))) return legBody(m[1]);
  if ((m = path.match(/^\/v1\/callsign\/([A-Z0-9]+)\/flights$/))) {
    const tried = m[1] === 'VY1075' ? ['VY1075', 'VLG1075'] : [m[1]];
    const flights = LEGS.filter((l) => tried.includes(l.callsign));
    return { callsign: m[1], tried, now_ms: now, count: flights.length, flights };
  }
  if ((m = path.match(/^\/v1\/airports\/([A-Z0-9]+)\/weather$/))) {
    if (m[1] !== 'LEBL') return null;
    return {
      now_ms: now, airport: place.LEBL, fetched_ms: now - 2 * MIN, observed_ms: now - 20 * MIN,
      raw: 'METAR LEBL 271400Z 05012G25KT 9999 FEW020 14/08 Q1021 NOSIG', conditions: 'Few clouds', temp_c: 14, dewpoint_c: 8, humidity_pct: 67,
      wind: { dir_deg: 50, variable: false, speed: 12, gust: 25, unit: 'kt' }, pressure: { value: 1021, unit: 'hPa' },
      source: 'NOAA Aviation Weather Center', source_url: 'https://aviationweather.gov/',
    };
  }
  if ((m = path.match(/^\/v1\/airports\/([A-Z0-9]+)\/board$/))) {
    if (m[1] !== 'LEBL') return null;
    return {
      now_ms: now, airport: place.LEBL, window_ms: 43_200_000, counts: { arrivals: 53, inbound: 7, departures: 2, ground: 2 },
      arrivals: [RYR, LEGS[2]], inbound: [LEGS[0], INB], departures: [DEP, LEGS[1]],
      ground: [
        { icao: 'aaa007', callsign: 'TAXI7', reg: 'EC-TAX', type: 'A21N', category: 'A3', state: 'active', lat: 41.3, lon: 2.078, last_seen_ms: now - 3000, gs_kt: 12 },
        { icao: '3420cc', callsign: 'IBE04FR', reg: 'EC-IZR', type: 'A320', category: 'A3', state: 'parked', lat: 41.2898, lon: 2.0692, since_ms: now - 240 * MIN, last_seen_ms: now - 240 * MIN, flight: IBE },
      ],
    };
  }
  if ((m = path.match(/^\/v1\/airports\/([A-Z0-9]+)\/routes$/))) {
    if (m[1] !== 'LEBL') return null;
    const to = (p, observations, callsigns, distance_km) => ({ destination: p, observations, callsigns, last_seen_ms: now - 90 * MIN, distance_km });
    return { now_ms: now, airport: place.LEBL, window_ms: 2_592_000_000, count: 14, observations: 96, routes: [to(place.LEMD, 41, 9, 483.4), to(place.EGLL, 18, 4, 1147.9), to(place.LIRF, 12, 3, 846.2)] };
  }
  if ((m = path.match(/^\/v1\/routes\/([A-Z0-9]+)$/))) {
    const tried = m[1] === 'VY1075' ? ['VY1075', 'VLG1075'] : [m[1]];
    if (!tried.includes('VLG1075')) return { callsign: m[1], tried, now_ms: now, window_ms: 2_592_000_000, count: 0, routes: [], standing_as_of: '2026-10-24', standing: [] };
    const flown = (origin, destination, over) => ({ callsign: 'VLG1075', origin, destination, last_seen_ms: now - 50 * MIN, typical_duration_s: 4500, typical_departure_utc_min: 615, days_utc: [1, 2, 3, 4, 5], distance_km: 483.4, ...over });
    return {
      callsign: m[1], tried, now_ms: now, window_ms: 2_592_000_000, count: 2,
      routes: [flown(place.LEMD, place.LEBL, { observations: 12, share: 0.86, predicts: true }), flown(place.LEMD, place.LIRF, { observations: 2, share: 0.14, predicts: false, distance_km: 1360.5, typical_duration_s: null })],
      standing_as_of: '2026-10-24',
      standing: [{ callsign: 'VLG1075', origin: place.LEMD, destination: place.LEBL, distance_km: 483.4 }, { callsign: 'VLG1075', origin: place.LEBL, destination: place.EGLL, distance_km: 1147.9 }],
    };
  }
  return undefined;
}

// ---------- the sky over the favourites: what each aircraft does now, and its flights

const lastAir = {};
const inTheAir = (row) => (now) => {
  lastAir[row.hex] = now - 2500;
  return { ac: { seen_pos: 2.5, ...row } };
};
const sky = {
  344099: inTheAir({ ...LIVE[1], alt_baro: 24000, gs: 431.6 }),
  '3420cc': (now) => ({ ac: { ...PARKED, lastPosition: { lat: 41.2898, lon: 2.0692, seen_pos: 14_400 }, parked_since: now - 4 * 3_600_000, parked_at: { ...place.LEBL, kind: 'airport' } } }),
};
const skyLegs = { 344099: LEGS, '3420cc': [IBE], '4ca6fb': [leg({ ...RYR, status: 'lost', landed_ms: null, landing_observed: false, destination: null })] };

function starRoutes(url) {
  const now = Date.now();
  let m;
  if ((m = url.pathname.match(/^\/v2\/hex\/(.+)$/))) {
    const found = m[1].split(',').map((hex) => sky[hex]?.(now) ?? {});
    const all = (key) => found.map((x) => x[key]).filter(Boolean);
    return { now, msg: 'No error', total: all('ac').length, ac: all('ac'), estimated: all('estimated'), inferred: all('inferred') };
  }
  if ((m = url.pathname.match(/^\/v1\/aircraft\/([0-9a-f]{6})\/flights$/))) return { icao: m[1], now_ms: now, count: 1, next_before_ms: null, flights: skyLegs[m[1]] ?? [] };
  return flightRoutes(url);
}

const calls = [];
let failPoint = false;

function answer(url) {
  const path = url.pathname;
  const json = (status, body) => ({ status, contentType: 'application/json', headers: { 'access-control-allow-origin': '*', 'cache-control': 'no-store' }, body: JSON.stringify(body) });
  const now = Date.now();
  let m;
  if (path.startsWith('/v2/point/')) return failPoint ? json(500, { error: 'boom' }) : json(200, pointBody(url.origin === NEW_API));
  if (path === '/v1/aircraft') {
    return json(200, { now_ms: now, count: 2, aircraft: [
      { icao: 'bbb001', callsign: 'WIDE1', reg: 'D-AAAA', type: 'A320', lat: 48, lon: 9, alt_ft: 35000, ground: false, gs_kt: 430, track: 90, fix_ms: now - 20_000, state: 'moving' },
      { icao: 'bbb002', callsign: 'WIDE2', reg: 'F-BBBB', type: 'B77W', lat: 45, lon: 3, alt_ft: 39000, ground: false, gs_kt: 480, track: 200, fix_ms: now - 40_000, state: 'moving' },
    ] });
  }
  if ((m = path.match(/^\/v1\/aircraft\/([0-9a-f]{6})\/history$/))) {
    const body = historyBody(m[1]);
    return body ? json(200, body) : json(404, { error: 'not found' });
  }
  if (path === '/v1/search') {
    if (url.origin === OLD_API) return json(404, { error: 'not found' });
    const q = (url.searchParams.get('q') || '').toUpperCase();
    const results = [];
    if ('IBE04FR'.includes(q) || q === '3420CC') {
      results.push({ icao: '3420cc', callsign: 'IBE04FR', reg: 'EC-IZR', type: 'A320', category: 'A3', state: 'parked', lat: 41.2898, lon: 2.0692, alt_ft: null, ground: true, gs_kt: null, track: 154.7, fix_ms: now - 14_400_000, age_s: 14_400, parked_since_ms: now - 14_400_000, match: 'prefix', field: 'callsign' });
    }
    return json(200, { now_ms: now, q, tried: [q], airlines: [], total: results.length, results });
  }
  if (url.origin === STAR_API) {
    const body = starRoutes(url);
    if (body) return json(200, body);
  }
  if ((m = path.match(/^\/v2\/(callsign|reg|hex)\/(.+)$/))) {
    const want = decodeURIComponent(m[2]).toUpperCase();
    const key = m[1] === 'callsign' ? 'flight' : m[1] === 'reg' ? 'r' : 'hex';
    const ac = LIVE.filter((row) => String(row[key] || '').trim().toUpperCase() === want).map((row) => ({ seen_pos: 2.5, ...row }));
    return json(200, { now, msg: 'No error', total: ac.length, ac });
  }
  // One flight number's usual routes never load.
  if (url.origin === NEW_API && path === '/v1/routes/RYR922') return json(500, { error: 'failed' });
  if (url.origin === NEW_API && path.startsWith('/v1/playback')) {
    const body = PLAYBACK.answer(url);
    if (body?.status === 429) return { ...json(429, { error: 'too many playback requests: try again' }), headers: { 'access-control-allow-origin': '*', 'retry-after': '1' } };
    if (body) return json(200, body);
  }
  if (url.origin === NEW_API) {
    const body = flightRoutes(url);
    if (body) return json(200, body);
  }
  if (url.origin === MID_API && !/\/routes/.test(path)) {
    const body = flightRoutes(url);
    if (body) return json(200, older(body));
  }
  return json(404, { error: 'not found' });
}

const blankStyle = (background) => JSON.stringify({ version: 8, glyphs: 'https://tiles.openfreemap.org/fonts/{fontstack}/{range}.pbf', sources: {}, layers: [{ id: 'bg', type: 'background', paint: { 'background-color': background } }] });

let slowLeg = null;
/** While set, the request for several favourites waits for it. */
let heldBatch = null;
const steps = [];
function ok(name, detail = '') {
  steps.push(name);
  console.log(`ok  ${name}${detail ? `  (${detail})` : ''}`);
}
function must(cond, message) {
  if (!cond) throw new Error(message);
}

try {
  await waitForServer(base);
  const browser = await launch();
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  const outside = [];
  const serve = (route) => {
    const url = new URL(route.request().url());
    if (url.origin === base) return route.continue();
    if (url.origin === OLD_API || url.origin === NEW_API || url.origin === MID_API || url.origin === STAR_API) {
      calls.push({ at: Date.now(), origin: url.origin, path: url.pathname + url.search });
      // One leg loads slowly, so what its panel shows meanwhile can be read.
      if (slowLeg && url.pathname === `/v1/flights/${slowLeg}`) return void setTimeout(() => void route.fulfill(answer(url)).catch(() => {}), 2500);
      if (heldBatch && /^\/v2\/hex\/.*,/.test(url.pathname)) return void heldBatch.then(() => route.fulfill(answer(url))).catch(() => {});
      return route.fulfill(answer(url));
    }
    if (url.href === 'https://tiles.openfreemap.org/styles/dark') return route.fulfill({ contentType: 'application/json', headers: { 'access-control-allow-origin': '*' }, body: blankStyle('#0b1016') });
    if (url.href === 'https://tiles.openfreemap.org/styles/positron') return route.fulfill({ contentType: 'application/json', headers: { 'access-control-allow-origin': '*' }, body: blankStyle('#e9edf0') });
    if (url.hostname === 'tiles.openfreemap.org' || url.hostname === 'tiles.maps.eox.at') return route.abort();
    outside.push(url.href);
    return route.abort();
  };
  await context.route('**/*', serve);
  const errors = [];
  const open = async (path, viewport, from = context) => {
    const page = await from.newPage();
    if (viewport) await page.setViewportSize(viewport);
    page.on('pageerror', (error) => errors.push(String(error)));
    await page.goto(base + path, { waitUntil: 'domcontentloaded', timeout: 60_000 });
    await page.waitForFunction(() => window.__skytrace && window.__skytrace.ready === true, null, { timeout: 45_000 });
    return page;
  };
  const pointCalls = () => calls.filter((c) => c.path.startsWith('/v2/point/'));
  const shot = async (page, name) => {
    mkdirSync(shots, { recursive: true });
    const png = await page.screenshot({ type: 'png' });
    writeFileSync(join(shots, `${name}.png`), png);
    return png;
  };
  const clickPlane = async (page, hex) => {
    const point = await page.evaluate((h) => window.__samplePlane(h), hex);
    must(point, `aircraft ${hex} is not drawn where it can be clicked`);
    await page.mouse.click(point.x, point.y);
    return point;
  };
  const panelText = async (page) => (await page.textContent('#panel')) || '';

  // --- 1. Live map on a backend without /v1/search
  const page = await open(`/?api=${encodeURIComponent(OLD_API)}#11.00/41.3000/2.0800`);
  await page.waitForFunction(() => window.__skytrace.count >= 9, null, { timeout: 15_000 });
  const first = pointCalls()[0];
  must(first && /^\/v2\/point\/41\.30\/2\.08\/\d+$/.test(first.path), `first request was ${first?.path}`);
  must(await page.evaluate(() => window.__skytrace.api) === OLD_API, '?api= was not used');
  ok('map loads and asks the backend for the view', first.path);
  must(await page.evaluate(() => window.__skytrace.ground === 0 && window.__map.querySourceFeatures('ground').length === 0), 'an airport shows a ground count the old backend never sent');

  const sample = await page.evaluate(() => window.__samplePlane('aaa002'));
  const world = await shot(page, 'map');
  const icon = iconAt(world, sample.x, sample.y);
  must(icon.ok, `no aircraft drawn at ${Math.round(sample.x)},${Math.round(sample.y)} (peak ${icon.peak}, background ${icon.bg})`);
  ok('aircraft are drawn on the map', `peak ${icon.peak} over ${icon.bg}`);

  // --- 2. Select a flying aircraft: details, track, profile, link
  await clickPlane(page, '344099');
  await page.waitForSelector('#v-aircraft:not([hidden])', { timeout: 5000 });
  await page.waitForSelector('#p-profile svg.plot', { timeout: 10_000 });
  let text = await panelText(page);
  for (const want of ['VLG1075', 'EC-LLJ', 'A320', '1,825 ft', '168 kt', '019°', 'Took off', 'Time flying', '47 min', 'Vertical rate']) {
    must(text.includes(want), `aircraft panel lacks "${want}": ${text.slice(0, 400)}`);
  }
  must((await page.locator('#p-profile svg.plot').count()) === 2, 'expected an altitude chart and a speed chart');
  const trail = await page.evaluate(async () => (await window.__map.getSource('trail').getData()).features.length);
  must(trail >= 5, `trail has ${trail} lines`);
  must(page.url().endsWith('/ac/344099'), `link is ${page.url()}`);
  must(!(await page.isVisible('#p-legs-box')) && !(await page.isVisible('#a-history')) && !(await page.isVisible('#p-squawk-cell')), 'an older backend shows recent flights, flight history or a squawk');
  await page.focus('#p-profile .plots');
  await page.keyboard.press('Home');
  must(((await page.textContent('#p-profile .readout')) || '').includes('On ground'), 'chart cursor did not move to the take-off');
  // The track is read again once a minute. That must not take the chart away from someone reading it.
  await page.evaluate(() => (document.querySelector('#p-profile details').open = true));
  const firstChart = await page.evaluateHandle(() => document.querySelector('#p-profile .plots'));
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await page.waitForFunction((old) => document.querySelector('#p-profile .plots') !== old, firstChart, { timeout: 10_000 });
  const reading = await page.evaluate(() => ({
    focus: document.activeElement?.className,
    table: document.querySelector('#p-profile details').open,
    cursor: !document.querySelector('#p-profile .cursor').hasAttribute('hidden'),
    readout: document.querySelector('#p-profile .readout').textContent,
  }));
  must(reading.focus === 'plots' && reading.table && reading.cursor && reading.readout.includes('On ground'), `a track refresh lost the chart's focus, cursor or table: ${JSON.stringify(reading)}`);
  await shot(page, 'aircraft');
  ok('selecting an aircraft shows details, take-off time, track and profile', `${trail} track lines`);

  // --- 3. Parked aircraft
  await clickPlane(page, '3420cc');
  await page.waitForFunction(() => (document.querySelector('#p-facts')?.textContent || '').includes('Landed'), null, { timeout: 10_000 });
  text = await panelText(page);
  for (const want of ['IBE04FR', 'Parked', 'Parked since', '4 h 0 min', 'On ground', 'Last flight']) must(text.includes(want), `parked panel lacks "${want}": ${text.slice(0, 400)}`);
  ok('a parked aircraft says since when and shows its last flight');

  // --- 4. Keyboard: Escape closes, / focuses search, arrows and Enter pick an airport
  await page.keyboard.press('Escape');
  await page.waitForSelector('#panel', { state: 'hidden' });
  await page.keyboard.press('/');
  must(await page.evaluate(() => document.activeElement?.id === 'q'), '/ did not focus the search box');
  await page.keyboard.type('bcn');
  await page.waitForSelector('#hits [role="option"]');
  await page.keyboard.press('ArrowDown');
  must(await page.getAttribute('#q', 'aria-activedescendant'), 'no active option after ArrowDown');
  await page.keyboard.press('Enter');
  await page.waitForSelector('#v-airport:not([hidden])');
  text = await panelText(page);
  for (const want of ['Barcelona', 'BCN / LEBL', 'Likely arriving', 'VLG1075', 'Likely departing', 'DEP123', 'On the ground', 'TAXI7', 'IBE04FR']) {
    must(text.includes(want), `airport panel lacks "${want}": ${text.slice(0, 600)}`);
  }
  must(page.url().includes('/apt/LEBL'), `airport link is ${page.url()}`);
  must(!(await page.isVisible('#ap-tabs')), 'an older backend shows the tabs of the recorded board');
  must(!(await page.isVisible('#ap-weather')), 'an older backend shows a weather block');
  await page.waitForFunction(() => (document.querySelector('#ap-note')?.textContent || '').startsWith('Arriving and departing are read'), null, { timeout: 10_000 });
  must(pointCalls().some((c) => Number(c.path.split('/').pop()) >= 40), 'the airport did not widen the request to cover its approaches');
  await shot(page, 'airport');
  ok('search by keyboard opens an airport with arriving, departing and ground lists');

  // --- 5. Aircraft search is the backend's /v1/search and nothing else: no exact lookup stands in for it
  await page.fill('#q', 'vlg1075');
  await page.waitForFunction(() => (document.querySelector('#hits')?.textContent || '').includes('Nothing found'), null, { timeout: 10_000 });
  must(calls.some((c) => c.path.startsWith('/v1/search')), '/v1/search was not asked');
  must(!calls.some((c) => /^\/v2\/(callsign|reg)\//.test(c.path)), 'an exact lookup was made in place of /v1/search');
  must(!((await page.textContent('#hits')) || '').includes('Flight number'), 'an older backend offers a flight number history');
  await page.keyboard.press('Escape');
  await page.keyboard.press('Escape');
  ok('aircraft search asks /v1/search only, and a backend without it finds no aircraft');

  // --- 6. Filters
  await page.click('#close');
  await page.evaluate(() => window.__map.jumpTo({ center: [2.08, 41.3], zoom: 11 }));
  await page.waitForFunction(() => window.__skytrace.count >= 9, null, { timeout: 10_000 });
  await page.click('#b-filter');
  await page.getByText('Helicopters', { exact: true }).click();
  await page.waitForFunction(() => window.__skytrace.count === 1, null, { timeout: 5000 });
  must(await page.isVisible('#filter-dot'), 'no mark that a filter is on');
  await page.click('#f-reset');
  await page.waitForFunction(() => window.__skytrace.count >= 9, null, { timeout: 5000 });
  await page.getByText('Above 30,000 ft', { exact: true }).click();
  await page.waitForFunction(() => window.__skytrace.count === 2, null, { timeout: 5000 });
  await page.click('#f-reset');
  await page.uncheck('#f-parked');
  await page.waitForFunction(() => window.__skytrace.count === 8, null, { timeout: 5000 });
  await page.click('#f-reset');
  await page.click('#b-filter');
  ok('filters by kind, altitude band and parked');

  // --- 7. List of aircraft in view, for people without a pointer
  await page.click('#b-list');
  await page.waitForFunction(() => document.querySelectorAll('#l-rows button').length === 9 && !!document.querySelector('#l-rows button[data-hex="3420cc"]'), null, { timeout: 5000 });
  await page.click('#l-rows button[data-hex="aaa005"]');
  await page.waitForFunction(() => document.querySelector('#p-title')?.textContent === 'DEP123');
  await page.click('#close');
  ok('aircraft in view, the parked one too, are listed and selectable');

  // --- 8. Style switch keeps the aircraft
  await page.click('#b-map');
  must((await page.locator('#legend li').count()) >= 10, 'legend is missing');
  await page.getByText('Light', { exact: true }).click();
  await page.waitForFunction(() => document.documentElement.dataset.map === 'light' && !!window.__map.getLayer('planes') && !!window.__map.getSource('airports'), null, { timeout: 10_000 });
  await page.waitForFunction(() => window.__skytrace.count >= 9, null, { timeout: 10_000 });
  must(((await page.textContent('#map-credit')) || '').includes('OpenFreeMap'), 'map credit missing');
  await shot(page, 'light');
  await page.getByText('Satellite', { exact: true }).click();
  await page.waitForFunction(() => (document.querySelector('#map-credit')?.textContent || '').includes('EOX IT Services GmbH') && !!window.__map.getLayer('planes'), null, { timeout: 10_000 });
  await page.getByText('Dark', { exact: true }).click();
  await page.waitForFunction(() => document.documentElement.dataset.map === 'dark' && !!window.__map.getLayer('planes'), null, { timeout: 10_000 });
  await page.click('#b-map');
  ok('dark, light and satellite styles switch and keep the aircraft and credits');

  // --- 9. Polling: about every 5 s, paused when hidden, backing off on errors
  const gaps = (list) => list.slice(1).map((c, i) => c.at - list[i].at);
  const t0 = Date.now();
  await page.waitForTimeout(11_000);
  const steady = pointCalls().filter((c) => c.at >= t0);
  must(steady.length >= 2 && steady.length <= 3, `${steady.length} polls in 11 s`);
  must(gaps(steady).every((g) => g > 4500 && g < 6500), `poll gaps ${gaps(steady)}`);
  await page.evaluate(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => true });
    document.dispatchEvent(new Event('visibilitychange'));
  });
  const hiddenAt = Date.now();
  await page.waitForTimeout(7000);
  const whileHidden = pointCalls().filter((c) => c.at > hiddenAt + 200).length;
  must(whileHidden === 0, `${whileHidden} polls while the tab was hidden`);
  await page.evaluate(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => false });
    document.dispatchEvent(new Event('visibilitychange'));
  });
  await page.waitForFunction((n) => window.__skytrace.polls > n, await page.evaluate(() => window.__skytrace.polls), { timeout: 5000 });
  const failFrom = Date.now();
  failPoint = true;
  await page.waitForFunction(() => (document.querySelector('#stat')?.textContent || '').includes('Server answered 500'), null, { timeout: 10_000 });
  await page.waitForTimeout(12_000);
  const failed = pointCalls().filter((c) => c.at >= failFrom);
  const failGaps = gaps(failed);
  must(failed.length >= 3 && failed.length <= 4, `${failed.length} attempts in the first seconds of errors`);
  must(failGaps[0] > 2500 && failGaps.every((g, i) => i === 0 || g > failGaps[i - 1] * 1.5), `error gaps did not grow: ${failGaps}`);
  failPoint = false;
  await page.waitForFunction(() => (document.querySelector('#stat')?.textContent || '').includes('aircraft in view'), null, { timeout: 30_000 });
  ok('polls every 5 s, stops while hidden, backs off on errors and recovers', `steady gaps ${gaps(steady)} ms, error gaps ${failGaps} ms`);

  // --- 10. Moving the map asks for the new place, once it settles
  const before = pointCalls().length;
  await page.evaluate(() => window.__map.jumpTo({ center: [-3.56, 40.47], zoom: 10 }));
  await page.waitForFunction(() => location.hash.startsWith('#10.00/40.47'), null, { timeout: 5000 });
  await page.waitForTimeout(2500);
  const moved = pointCalls().slice(before);
  const there = moved.filter((c) => c.path.startsWith('/v2/point/40.47/-3.56/'));
  must(there.length === 1 && moved.length <= 2, `after the move: ${moved.map((c) => c.path)}`);
  // This page has been open for over a minute on the older backend. Each route it lacks was asked once at most.
  const asked = (re) => calls.filter((c) => c.origin === OLD_API && re.test(c.path)).map((c) => c.path);
  must(asked(/^\/v1\/emergencies/).length === 1, `emergencies asked ${asked(/^\/v1\/emergencies/).length} times of a backend without them`);
  must(asked(/\/flights/).length === 1, `flights asked of a backend without them: ${asked(/\/flights/)}`);
  must(asked(/\/board|\/v1\/stats|\/v1\/callsign/).length === 0, `asked of a backend without them: ${asked(/\/board|\/v1\/stats|\/v1\/callsign/)}`);
  must(!(await page.isVisible('#alert')) && !(await page.isVisible('#b-stats')), 'an older backend shows the emergencies mark or the statistics button');
  await page.close();
  ok('a new view is fetched once after the map settles', there[0].path);
  ok('a backend without the flight routes is asked for each once at most, and their controls stay hidden');

  // --- 11. A shared link reopens the aircraft; a wide view asks for a box
  const linked = await open(`/?api=${encodeURIComponent(OLD_API)}#11.00/41.3000/2.0800/ac/344099`);
  await linked.waitForFunction(() => document.querySelector('#p-title')?.textContent === 'VLG1075', null, { timeout: 15_000 });
  await linked.waitForSelector('#p-profile svg.plot', { timeout: 10_000 });
  await linked.close();
  const wide = await open(`/?api=${encodeURIComponent(OLD_API)}#3.50/47.0000/8.0000`);
  await wide.waitForFunction(() => window.__skytrace.count === 2, null, { timeout: 15_000 });
  must(calls.some((c) => c.path.startsWith('/v1/aircraft?bbox=')), 'a wide view did not ask for a bbox');
  await wide.close();
  ok('deep links reopen an aircraft, and a wide view uses /v1/aircraft?bbox=');

  // --- 12. Phone: bottom sheet, and search on a backend with /v1/search finds a parked aircraft
  const phone = await open(`/?api=${encodeURIComponent(NEW_API)}#11.00/41.3000/2.0800`, { width: 390, height: 800 });
  await phone.waitForFunction(() => window.__skytrace.count >= 5, null, { timeout: 15_000 });
  // This backend counts the ground: Barcelona's 87 parked and 4 moving stand beside its dot, though the reply lists one parked row.
  await phone.waitForFunction(() => window.__skytrace.ground === 1 && window.__map.queryRenderedFeatures({ layers: ['airport-ground'] }).length === 1, null, { timeout: 10_000 });
  const badge = await phone.evaluate(() => window.__map.queryRenderedFeatures({ layers: ['airport-ground'] })[0].properties);
  must(badge.icao === 'LEBL' && badge.n === 91, `the airport's ground count is ${JSON.stringify(badge)}`);
  ok('an airport shows the backend\'s count of the aircraft on its ground', 'LEBL 91');
  await phone.fill('#q', 'ibe04');
  await phone.waitForFunction(() => [...document.querySelectorAll('#hits [role="option"]')].some((li) => li.textContent.includes('IBE04FR') && li.textContent.includes('parked')), null, { timeout: 10_000 });
  await phone.click('#hits [role="option"]');
  await phone.waitForFunction(() => (document.querySelector('#p-facts')?.textContent || '').includes('Parked since'), null, { timeout: 10_000 });
  // The sheet rises 6px over 0.18 s when it opens: measure it once it has settled.
  await phone.evaluate(() => Promise.all(document.querySelector('#panel').getAnimations().map((a) => a.finished)));
  const sheet = await phone.evaluate(() => {
    const r = document.querySelector('#panel').getBoundingClientRect();
    const foot = document.querySelector('#credits').getBoundingClientRect();
    return { left: r.left, width: r.width, top: r.top, gap: Math.abs(r.bottom - foot.top), overflow: document.documentElement.scrollWidth - innerWidth };
  });
  must(sheet.left === 0 && sheet.width === 390 && sheet.top > 350 && sheet.gap < 2, `panel is not a bottom sheet: ${JSON.stringify(sheet)}`);
  must(sheet.overflow <= 0, `page scrolls sideways by ${sheet.overflow}px`);
  await phone.click('#grip');
  must(await phone.evaluate(() => document.querySelector('#panel').getBoundingClientRect().height > 500), 'the sheet did not grow');
  await shot(phone, 'phone');
  await phone.close();
  ok('on a phone the panel is a bottom sheet; /v1/search finds a parked aircraft', JSON.stringify(sheet));

  // --- 13. Installable: manifest, and a service worker that keeps the shell and nothing from the API
  const pwa = await open(`/?api=${encodeURIComponent(OLD_API)}#11.00/41.3000/2.0800`);
  await pwa.waitForFunction(() => window.__skytrace.polls >= 1, null, { timeout: 15_000 });
  await pwa.waitForFunction(async () => !!(await navigator.serviceWorker.getRegistration())?.active, null, { timeout: 15_000 });
  await pwa.waitForFunction(async () => {
    const names = (await caches.keys()).filter((name) => name.startsWith('skytrace-shell-'));
    return names.length === 1 && (await (await caches.open(names[0])).keys()).some((r) => r.url.includes('/assets/'));
  }, null, { timeout: 15_000 });
  const kept = await pwa.evaluate(async () => {
    const out = [];
    for (const name of await caches.keys()) for (const req of await (await caches.open(name)).keys()) out.push(req.url);
    const manifest = await (await fetch(document.querySelector('link[rel=manifest]').href)).json();
    return { urls: out, icons: manifest.icons.length, display: manifest.display };
  });
  must(kept.urls.every((url) => url.startsWith(base)), `cache holds another origin: ${kept.urls.filter((u) => !u.startsWith(base))}`);
  must(!kept.urls.some((url) => /\/v[12]\//.test(url)), 'cache holds API data');
  must(kept.display === 'standalone' && kept.icons >= 3, 'manifest is incomplete');
  await context.setOffline(true);
  await pwa.reload({ waitUntil: 'domcontentloaded' });
  await pwa.waitForSelector('#q', { timeout: 10_000 });
  await context.setOffline(false);
  await pwa.close();
  ok('manifest and service worker: shell kept, no API data, opens offline', `${kept.urls.length} files kept`);

  // --- 14. Reduced motion: aircraft sit on their fix
  const calm = await context.newPage();
  await calm.emulateMedia({ reducedMotion: 'reduce' });
  await calm.goto(`${base}/?api=${encodeURIComponent(OLD_API)}#11.00/41.3000/2.0800`);
  await calm.waitForFunction(() => window.__skytrace?.count >= 9, null, { timeout: 30_000 });
  const a = await calm.evaluate(() => window.__samplePlane('aaa002'));
  await calm.waitForTimeout(3000);
  const b = await calm.evaluate(() => window.__samplePlane('aaa002'));
  must(Math.abs(a.x - b.x) < 0.5 && Math.abs(a.y - b.y) < 0.5, `aircraft moved ${a.x - b.x},${a.y - b.y} under reduced motion`);
  await calm.close();
  const moving = await open(`/?api=${encodeURIComponent(OLD_API)}#11.00/41.3000/2.0800`);
  await moving.waitForFunction(() => window.__skytrace.count >= 9, null, { timeout: 15_000 });
  const c = await moving.evaluate(() => window.__samplePlane('aaa002'));
  // Every reply here puts it back at the same fix, so where it is after a set time depends on when the last one came.
  // Only the glide can take it away from where it was, and does within one poll.
  const glided = await moving
    .waitForFunction((from) => { const p = window.__samplePlane('aaa002'); const px = p ? Math.hypot(p.x - from.x, p.y - from.y) : 0; return px > 3 && px; }, c, { timeout: 15_000 })
    .then((h) => h.jsonValue(), () => 0);
  must(glided > 3, 'aircraft did not move between polls');
  await moving.close();
  ok('aircraft glide between polls, and hold still under prefers-reduced-motion', `${glided.toFixed(1)} px`);

  // --- 15. A backend with the flight routes: emergencies and statistics
  const NEW = `/?api=${encodeURIComponent(NEW_API)}`;
  const DESK = { width: 1440, height: 900 };
  const urlEnds = async (p, end) => must(p.url().endsWith(end), `link is ${p.url()}, not …${end}`);
  const has = (text, wants, where) => {
    for (const want of wants) must(text.includes(want), `${where} lacks "${want}": ${text.slice(0, 700)}`);
  };
  const desk = await open(`${NEW}#11.00/41.3000/2.0800`, DESK);
  await desk.waitForFunction(() => window.__skytrace.count >= 9, null, { timeout: 15_000 });
  await desk.waitForSelector('#alert:not([hidden])', { timeout: 10_000 });
  must((await desk.textContent('#alert')) === '1 emergency', `the mark says "${await desk.textContent('#alert')}"`);
  must(await desk.isVisible('#b-stats'), 'no statistics button');
  await desk.click('#alert');
  await desk.waitForFunction(() => document.querySelectorAll('#e-rows button').length === 2, null, { timeout: 5000 });
  has(await panelText(desk), ['Emergencies', 'MAYDAY1', 'General emergency', '7700', 'Asking for priority', 'MEDIC2', 'Medical flight'], 'emergencies panel');
  await urlEnds(desk, '/alerts');
  await shot(desk, 'alerts');
  await desk.click('#e-rows button[data-hex="eee001"]');
  await desk.waitForFunction(() => document.querySelector('#p-title')?.textContent === 'MAYDAY1', null, { timeout: 5000 });
  text = await panelText(desk);
  has(text, ['General emergency · squawk 7700', 'Squawk', '7700', 'Vertical rate', '↓ 2,500 ft/min'], 'aircraft in an emergency');
  must(!text.includes('(est.)'), 'the vertical rate the backend sent is marked as estimated');
  await desk.waitForTimeout(1600);
  await shot(desk, 'emergency');
  ok('emergencies: a mark on the map, a list, and the squawk, emergency and reported vertical rate on the aircraft');

  await desk.click('#b-stats');
  await desk.waitForSelector('#s-body .cells', { timeout: 5000 });
  has(await panelText(desk), ['Statistics', 'In the air', '6,064', 'Parked', '17,530', 'Flights today', '41,250', 'Emergencies now: 2', '2 of 3 working', 'OpenSky Network', '6,419 aircraft shown from it', 'failing: HTTP 429', 'last worked 12 min ago', 'not in use', 'Busiest airports, last hour', 'LHR', 'London', '38 left, 41 landed', '79'], 'statistics');
  // How far to trust "expected": the share of predicted flights that landed where they were expected.
  has(await panelText(desk), ['Expected destinations', '5,050 of 6,040 flights', 'Usual route', '2,950 in the air now', '96% landed where expected (8,120 of 8,430), 95 dropped on the way', 'Published route', 'none has landed yet', '61,200 routes heard'], 'statistics of the predictions');
  await urlEnds(desk, '/stats');
  await shot(desk, 'stats');
  ok('statistics: aircraft now, flights today, each feed and the busiest airports');

  // A reading that fails leaves the numbers, dated by the reading that gave them.
  await desk.route(/\/v1\/stats/, (route) => route.abort());
  await desk.waitForTimeout(3200);
  await desk.click('#b-stats');
  await desk.click('#b-stats');
  await desk.waitForSelector('#s-body .cells', { timeout: 5000 });
  await desk.waitForTimeout(1500);
  let age = await desk.textContent('#s-age');
  must(/^read ([4-9]|1\d) s ago · could not be read again$/.test(age), `after a failed reading the statistics say "${age}"`);
  has(await panelText(desk), ['6,064', '2 of 3 working'], 'statistics after a failed reading');
  await desk.unroute(/\/v1\/stats/);
  await desk.click('#b-stats');
  await desk.click('#b-stats');
  await desk.waitForFunction(() => /^read [0-2] s ago$/.test(document.querySelector('#s-age')?.textContent || ''), null, { timeout: 5000 }).catch(() => undefined);
  age = await desk.textContent('#s-age');
  must(/^read [0-2] s ago$/.test(age), `after a reading that worked the statistics say "${age}"`);
  ok('statistics: a reading that fails keeps the numbers and the time they were read');

  // --- 16. The airport board the backend recorded
  await desk.click('#s-body button[data-key="LEBL"]');
  await desk.waitForSelector('#ap-tabs:not([hidden])', { timeout: 10_000 });
  await desk.waitForFunction(() => (document.querySelector('#ap-board')?.textContent || '').includes('Expected'), null, { timeout: 15_000 });
  await desk.waitForSelector('#ap-tab-routes:not([hidden])', { timeout: 10_000 });
  text = await panelText(desk);
  has(text, ['Arrivals 53', 'Departures 2', 'Ground 2', 'Routes 14', 'Expected7', 'VLG1075', 'usually flies here, 86% · from MAD · Madrid · A320', 'about ', 'BAW478', 'published route · from LHR · London · A320', '412 km out', 'and 5 more', 'is a prediction, not a schedule', 'Landed', 'RYR922', 'B738', 'and 51 more'], 'arrivals');
  // The weather is the backend's report, decoded there, with the METAR whole and whose it is. The weather service is not asked.
  await desk.waitForSelector('#ap-weather:not([hidden])', { timeout: 10_000 });
  has(await panelText(desk), ['14°C', 'Few clouds', 'Report 20 min ago', '050° 12 kt, gusts 25', '1021 hPa', '8°C · 67% humidity', 'METAR LEBL 271400Z', 'NOAA Aviation Weather Center'], 'weather');
  must(calls.some((c) => c.origin === NEW_API && c.path === '/v1/airports/LEBL/weather'), 'the weather was not asked of the backend');
  must(!calls.some((c) => /aviationweather/.test(c.origin)), 'the weather service was asked by the page');
  // VLG1075 is low and pointed at the field too. It is listed once, as expected, not again as likely.
  must(!text.includes('Likely on approach') && (await desk.locator('#ap-board button[data-hex="344099"]').count()) === 0, 'an expected arrival is listed twice');
  must((await desk.locator('#ap-board .swatch.ring').count()) === 2, 'the expected rows are not marked apart from the landed ones');
  await desk.waitForTimeout(1500);
  await shot(desk, 'board');
  await desk.locator('#ap-tabs label', { hasText: 'Departures' }).click();
  await desk.waitForFunction(() => (document.querySelector('#ap-board')?.textContent || '').includes('DEP123'), null, { timeout: 5000 });
  has(await panelText(desk), ['Departed', 'DEP123', 'expected MAD · Madrid, 90%', 'VLG1074', 'to MAD · Madrid', '"expected" is a prediction'], 'departures');
  must(!(await panelText(desk)).includes('RYR922'), 'the departures tab still lists an arrival');
  await desk.locator('#ap-tabs label', { hasText: 'Ground' }).click();
  await desk.waitForFunction(() => (document.querySelector('#ap-board')?.textContent || '').includes('TAXI7'), null, { timeout: 5000 });
  has(await panelText(desk), ['On the ground', 'TAXI7', 'taxiing', 'IBE04FR', 'parked 4 h 0 min', 'from MAD'], 'ground');
  await shot(desk, 'board-ground');
  await desk.click('#ap-board button[data-hex="3420cc"]');
  await desk.waitForFunction(() => document.querySelectorAll('#p-legs button').length === 1, null, { timeout: 10_000 });
  has(await panelText(desk), ['IBE04FR', 'Parked since', 'From', 'MAD · Madrid', 'To', 'BCN · Barcelona', 'Took off', 'Landed', 'Recent flights', 'MAD → BCN'], 'parked aircraft with its last flight');
  ok('airport board: expected arrivals with their basis, landings, departures and aircraft on the ground');

  // --- 16b. The airport's route map: where its departures were heard to land
  await desk.click('#close');
  const routeLines = (p) => p.evaluate(async () => (await window.__map.getSource('routes').getData()).features.map((f) => [f.properties.w, f.properties.pub]));
  await desk.evaluate(() => (location.hash = '#11.00/41.3000/2.0800/apt/LEBL'));
  await desk.waitForSelector('#ap-tab-routes:not([hidden])', { timeout: 10_000 });
  must((await routeLines(desk)).length === 0, 'route lines are drawn before the Routes tab is opened');
  await desk.locator('#ap-tabs label', { hasText: 'Routes' }).click();
  await desk.waitForFunction(() => (document.querySelector('#ap-board')?.textContent || '').includes('Destinations heard'), null, { timeout: 5000 });
  has(await panelText(desk), ['Destinations heard14', 'MAD', 'Madrid · 9 flight numbers · 483 km', '41', 'LHR', 'London · 4 flight numbers · 1,148 km', 'FCO', 'and 11 more', '96 flights to 14 airports', 'not a timetable', 'Show routes on map'], 'airport routes');
  const drawn = await routeLines(desk);
  // The most flown last and at full weight, the others by the root of their share.
  must(JSON.stringify(drawn) === JSON.stringify([[0.541, 0], [0.663, 0], [1, 0]]), `the route lines are ${JSON.stringify(drawn)}`);
  await desk.waitForFunction(() => !window.__map.isMoving() && window.__map.getZoom() < 7, null, { timeout: 10_000 });
  const ends = await desk.evaluate(async () => {
    const points = (await window.__map.getSource('routeEnds').getData()).features;
    return points.map((f) => ({ code: f.properties.code, ...window.__map.project(f.geometry.coordinates) }));
  });
  must(ends.length === 4 && ends.every((e) => e.x > 40 && e.x < 1440 - 420 && e.y > 60 && e.y < 860), `the routes do not fit the map beside the panel: ${JSON.stringify(ends)}`);
  await desk.waitForTimeout(1200);
  await shot(desk, 'routes');
  await desk.click('#ap-board button[data-key="LEMD"]');
  await desk.waitForFunction(() => document.querySelector('#ap-codes')?.textContent === 'MAD / LEMD', null, { timeout: 5000 });
  // Madrid has no board on this backend: the tab and the lines of Barcelona's routes are gone.
  must(!(await desk.isVisible('#ap-tabs')) && !(await desk.isVisible('#ap-fit')) && (await routeLines(desk)).length === 0, 'another airport kept the routes of the last one');
  ok('an airport lists where its departures landed and draws the routes, weighted by how often', JSON.stringify(drawn));

  // --- 17. Recent flights, one leg, and its replay
  await desk.click('#close');
  await desk.evaluate(() => window.__map.jumpTo({ center: [2.08, 41.3], zoom: 11 }));
  await desk.waitForFunction(() => window.__skytrace.count >= 9 && !!window.__samplePlane('344099'), null, { timeout: 10_000 });
  await clickPlane(desk, '344099');
  await desk.waitForFunction(() => document.querySelectorAll('#p-legs button').length === 4, null, { timeout: 10_000 });
  has(await panelText(desk), ['VLG1075', 'From', 'MAD · Madrid', 'Took off', 'Time flying', 'Recent flights', 'MAD → —', 'in the air', 'BCN → MAD', 'VLG1074', 'contact lost', 'Flight history'], 'aircraft with recent flights');
  await desk.waitForSelector('#p-profile svg.plot', { timeout: 10_000 });
  // Where it is expected to land is in a box of its own, worded as a prediction, with how sure and how far along.
  await desk.waitForSelector('#p-expect:not([hidden])', { timeout: 5000 });
  has((await desk.textContent('#p-expect')) || '', ['Expected', 'a prediction, not a schedule', 'MAD', 'BCN', '% of the way, if it lands at BCN', 'Expected to', 'BCN · Barcelona', 'Expected landing', 'about ', 'Still to fly', ' km · ', 'Usually flies to BCN: heard 12 times · 86% confidence'], 'expected box');
  const meter = Number(await desk.getAttribute('#p-expect [role="progressbar"]', 'aria-valuenow'));
  must(meter >= 95 && meter <= 100, `an aircraft 9 km from its expected airport is ${meter}% of the way`);
  // The observed facts name no destination: the flight has not landed.
  must(!((await desk.textContent('#p-facts')) || '').includes('BCN'), 'the expected airport is among the observed facts');
  has((await desk.textContent('#p-legs')) || '', ['MAD → —', 'in the air, expected BCN, 86%'], 'recent flights');
  // Every flight's row wraps, so neither a confidence nor a registration is cut off.
  must((await desk.locator('#p-legs button.wrap').count()) === 4, 'a recent flight\'s row does not wrap');
  await shot(desk, 'aircraft-flights');
  // Earlier flights: the page before these joins the list, its archive flights marked, with the licence notice.
  must((await desk.isVisible('#p-legs-earlier')) && !(await desk.isVisible('#p-legs-archive')), 'a list with a page before it offers no earlier flights, or shows the archive notice with no archive flight');
  await desk.click('#p-legs-earlier');
  await desk.waitForFunction(() => document.querySelectorAll('#p-legs button').length === 6, null, { timeout: 10_000 });
  has((await desk.textContent('#p-legs')) || '', ['MAD → —', 'contact lost', 'BCN → FCO', 'VLG2204 · adsb.lol archive', 'FCO → BCN', 'VLG2203 · adsb.lol archive'], 'earlier flights');
  has((await desk.textContent('#p-legs-archive')) || '', ['were not heard by Skytrace', 'Open Database License (ODbL)', 'Database', 'ODbL-1.0'], 'archive notice');
  must(!(await desk.isVisible('#p-legs-more')), 'the last page still offers earlier flights');
  // The mark of an archive flight is the end of its row, so the row wraps and the mark is never cut off.
  must((await desk.locator('#p-legs button.wrap').count()) === 6, 'an archive flight\'s row does not wrap');
  const pages = calls.filter((c) => /before_ms=/.test(c.path)).length;
  must(pages === 1, `earlier flights asked ${pages} times`);
  await shot(desk, 'aircraft-earlier-flights');
  ok('Show earlier flights adds the page before, marks its archive flights and shows the notice');
  const legId = LEGS[2].id;
  await desk.click(`#p-legs button[data-leg="${legId}"]`);
  await desk.waitForSelector('#g-body:not([hidden])', { timeout: 10_000 });
  await desk.waitForSelector('.ghost', { timeout: 5000 });
  await urlEnds(desk, `/flight/${legId}`);
  has(await panelText(desk), ['Landed', 'VLG1075', 'EC-LLJ', 'MAD', 'Madrid', 'BCN', 'Barcelona', 'Took off', '1 h 19 min', '506 km · 273 nm', '36,000 ft', 'Replay', 'Flight profile'], 'flight leg');
  const legTrail = await desk.evaluate(async () => (await window.__map.getSource('trail').getData()).features.length);
  must(legTrail >= 5, `the leg's track has ${legTrail} lines`);
  must((await desk.locator('#g-profile svg.plot').count()) === 2, 'the leg has no altitude and speed charts');
  const scrubAt = () => desk.evaluate(() => Number(document.querySelector('#r-scrub').value));
  const ghostAt = () => desk.evaluate(() => {
    const r = document.querySelector('.ghost svg').getBoundingClientRect();
    return { x: r.left + r.width / 2, y: r.top + r.height / 2, tag: document.querySelector('.ghost-tag').textContent };
  });
  must((await scrubAt()) === 0 && ((await desk.textContent('#r-read')) || '').includes('On ground'), 'the replay does not start at the take-off');
  await desk.waitForTimeout(1200);
  const g0 = await ghostAt();
  must(g0.x > 40 && g0.x < 1440 - 420 && g0.y > 60 && g0.y < 860, `the whole track is not in view: the ghost is at ${JSON.stringify(g0)}`);
  await desk.click('#r-play');
  must((await desk.textContent('#r-play')) === 'Pause', 'play did not start');
  await desk.waitForTimeout(3000);
  await desk.click('#r-play');
  const s1 = await scrubAt();
  // 3 s at 60× is 3 minutes of an 80 minute leg: about 37 of 1000 steps.
  must(s1 >= 20 && s1 <= 60, `after 3 s of replay at 60× the scrubber is at ${s1}`);
  const g1 = await ghostAt();
  must(Math.hypot(g1.x - g0.x, g1.y - g0.y) > 5, 'the ghost aircraft did not move');
  await desk.waitForTimeout(600);
  must((await scrubAt()) === s1, 'pause did not stop the replay');
  await desk.locator('#r-speeds label', { hasText: '240×' }).click();
  await desk.click('#r-play');
  await desk.waitForTimeout(2000);
  await desk.click('#r-play');
  const s2 = await scrubAt();
  must(s2 - s1 >= 60 && s2 - s1 <= 140, `2 s at 240× moved the scrubber by ${s2 - s1}`);
  await desk.evaluate(() => {
    const scrub = document.querySelector('#r-scrub');
    scrub.value = '500';
    scrub.dispatchEvent(new Event('input', { bubbles: true }));
  });
  const mid = await ghostAt();
  must(mid.tag.includes('36,000 ft') && mid.tag.includes('kt'), `the ghost's label at the middle is "${mid.tag}"`);
  must(((await desk.getAttribute('#r-scrub', 'aria-valuetext')) || '').includes('36,000 ft'), 'the scrubber does not say where it is');
  await desk.focus('#r-scrub');
  await desk.keyboard.press('ArrowRight');
  must((await scrubAt()) === 501, 'the arrow keys do not move the scrubber');
  await shot(desk, 'leg');
  await desk.evaluate(() => {
    const scrub = document.querySelector('#r-scrub');
    scrub.value = '1000';
    scrub.dispatchEvent(new Event('input', { bubbles: true }));
  });
  must(((await desk.textContent('#r-read')) || '').includes('On ground'), 'the end of the leg is not on the ground');
  await desk.click('#r-play');
  await desk.waitForTimeout(500);
  await desk.click('#r-play');
  must((await scrubAt()) < 100, 'play at the end did not start over');
  ok('recent flights open a leg with its airports, track and profile; replay plays, pauses, changes speed and scrubs', `${legTrail} track lines, steps ${s1} then ${s2}`);

  // --- 18. A flight number across days, from the leg, the aircraft panel and search
  await desk.click('#g-history');
  await desk.waitForFunction(() => document.querySelectorAll('#c-rows button').length === 3, null, { timeout: 10_000 });
  has(await panelText(desk), ['Flight number', 'VLG1075', '3 flights in 30 days', 'MAD → —', 'in the air', 'MAD → BCN', '1 h 19 min', 'EC-LLJ', 'contact lost', 'Open the aircraft flying it now'], 'flight number');
  must((await desk.locator('#c-rows h3').count()) === 3, 'the flights are not grouped by day');
  await desk.waitForSelector('#c-routes:not([hidden])', { timeout: 10_000 });
  has((await desk.textContent('#c-routes')) || '', ['Usual routes2', 'MAD → BCN', 'heard 12 times · leaves about ', ' · about 1 h 15 min · Mon to Fri (UTC) · expected for its next flight from MAD', '86%', 'MAD → FCO', 'heard 2 times', '14%', 'Published, not heard here1', 'BCN → LHR', 'VRS standing data as of 2026-10-24 · 1,148 km', 'Show routes on map'], 'usual routes');
  must(!((await desk.textContent('#c-routes')) || '').includes('MAD → FCO · expected'), 'a route that does not predict is said to');
  // Two routes heard, the more flown on top, and the published one nobody heard, apart.
  must(JSON.stringify(await routeLines(desk)) === JSON.stringify([[0, 1], [0.408, 0], [1, 0]]), `a flight number's route lines are ${JSON.stringify(await routeLines(desk))}`);
  await desk.click('#c-fit');
  await desk.waitForFunction(() => !window.__map.isMoving() && window.__map.getZoom() < 7, null, { timeout: 10_000 });
  await desk.waitForTimeout(1200);
  await urlEnds(desk, '/cs/VLG1075');
  await shot(desk, 'callsign');
  await desk.click('#c-live');
  await desk.waitForFunction(() => document.querySelector('#p-title')?.textContent === 'VLG1075' && !document.querySelector('#v-aircraft').hidden, null, { timeout: 10_000 });
  await desk.click('#a-history');
  await desk.waitForFunction(() => document.querySelectorAll('#c-rows button').length === 3, null, { timeout: 10_000 });
  await desk.fill('#q', 'vy 1075');
  await desk.waitForFunction(() => [...document.querySelectorAll('#hits [role="option"]')].some((li) => li.textContent.includes('VY1075') && li.textContent.includes('history')), null, { timeout: 10_000 });
  await shot(desk, 'search-flight-number');
  await desk.keyboard.press('Enter');
  await desk.waitForFunction(() => document.querySelector('#c-title')?.textContent === 'VY1075' && document.querySelectorAll('#c-rows button').length === 3, null, { timeout: 10_000 });
  has(await panelText(desk), ['Also looked up as VLG1075'], 'flight number from search');
  // Another flight number, whose usual routes fail to load: the last one's are not left under it.
  // The routes come in a reply of their own, which can be later than the flights.
  await desk.waitForSelector('#c-routes', { state: 'visible', timeout: 10_000 });
  await desk.evaluate(() => (location.hash = '#/cs/RYR922'));
  await desk.waitForFunction(() => document.querySelector('#c-title')?.textContent === 'RYR922' && (document.querySelector('#c-rows')?.textContent || '').includes('No flight was heard as RYR922'), null, { timeout: 10_000 });
  await desk.waitForTimeout(600);
  must(calls.some((c) => c.path === '/v1/routes/RYR922'), 'the usual routes of RYR922 were not asked for');
  must(!(await desk.isVisible('#c-routes')), `the usual routes of the last flight number are shown under RYR922: ${((await desk.textContent('#c-routes')) || '').slice(0, 80)}`);
  await desk.close();
  ok('a flight number lists its flights by day and its usual and published routes, from a leg, an aircraft and the search box');

  // --- 19. Deep links to a leg, a flight number, statistics and emergencies
  const byLeg = await open(`${NEW}#/flight/${legId}`, DESK);
  await byLeg.waitForSelector('#g-body:not([hidden])', { timeout: 15_000 });
  await byLeg.waitForSelector('.ghost', { timeout: 5000 });
  await byLeg.waitForFunction(() => !window.__map.isMoving() && window.__map.getZoom() > 5, null, { timeout: 10_000 });
  const fitted = await byLeg.evaluate(() => ({ lat: window.__map.getCenter().lat, zoom: window.__map.getZoom() }));
  must(fitted.lat > 39 && fitted.lat < 43, `a leg link without a map position did not show the track: ${JSON.stringify(fitted)}`);
  await shot(byLeg, 'leg-link');
  await byLeg.evaluate(() => (location.hash = '#/cs/vlg1075'));
  await byLeg.waitForFunction(() => document.querySelectorAll('#c-rows button').length === 3 && !document.querySelector('.ghost'), null, { timeout: 10_000 });
  await byLeg.evaluate(() => (location.hash = '#/stats'));
  await byLeg.waitForSelector('#s-body .cells', { timeout: 10_000 });
  await byLeg.close();
  const placed = await open(`${NEW}#6.00/41.0000/0.0000/flight/${legId}`, DESK);
  await placed.waitForSelector('.ghost', { timeout: 15_000 });
  must(Math.abs((await placed.evaluate(() => window.__map.getZoom())) - 6) < 0.01, 'a leg link with a map position moved the map');
  await placed.close();
  const byAlerts = await open(`${NEW}#/alerts`, DESK);
  await byAlerts.waitForFunction(() => document.querySelectorAll('#e-rows button').length === 2, null, { timeout: 10_000 });
  await byAlerts.close();
  const gone = await open(`${NEW}#/flight/344099-1234567890123`, DESK);
  await gone.waitForFunction(() => (document.querySelector('#toast')?.textContent || '').includes('not on the server'), null, { timeout: 10_000 });
  must(!(await gone.isVisible('#panel')), 'a leg the server does not have left its panel open');
  await gone.close();
  const oldLink = await open(`/?api=${encodeURIComponent(OLD_API)}#/stats`, DESK);
  await oldLink.waitForFunction(() => (document.querySelector('#toast')?.textContent || '').includes('no statistics'), null, { timeout: 10_000 });
  must(!(await oldLink.isVisible('#panel')) && !(await oldLink.isVisible('#b-stats')), 'a statistics link on an older backend left something open');
  await oldLink.evaluate(() => (location.hash = '#/cs/VLG1075'));
  await oldLink.waitForFunction(() => (document.querySelector('#toast')?.textContent || '').includes('does not keep flight history'), null, { timeout: 10_000 });
  must(!(await oldLink.isVisible('#panel')), 'a flight number link on an older backend left its panel open');
  await oldLink.close();
  ok('deep links open a leg, a flight number, statistics and emergencies; an older backend says what it lacks');

  // --- 19b. A flight expected only from its published route, and a track the older code simplified
  const byBoard = await open(`${NEW}#11.00/41.3000/2.0800/apt/LEBL`, DESK);
  await byBoard.waitForFunction(() => (document.querySelector('#ap-board')?.textContent || '').includes('BAW478'), null, { timeout: 15_000 });
  await byBoard.click(`#ap-board button[data-leg="${INB.id}"]`);
  await byBoard.waitForSelector('#g-expect:not([hidden])', { timeout: 10_000 });
  has((await byBoard.textContent('#g-expect')) || '', ['Expected', 'LHR', 'BCN', 'Expected landing', 'no estimate', '412 km · 223 nm', 'Route published for this flight number (VRS standing data), not heard here before · confidence not measured'], 'a published route');
  has((await byBoard.textContent('#g-route')) || '', ['LHR', '—', 'Still in the air, expected BCN'], 'the ends of a flight in the air');
  must(!((await byBoard.textContent('#g-expect')) || '').includes('%  confidence') && !/\d+% confidence/.test((await byBoard.textContent('#g-expect')) || ''), 'a published route is given a confidence');
  await byBoard.waitForTimeout(1200);
  await shot(byBoard, 'expected-published');
  // Another leg, slow to load: the expected box of the last one is not left above "Loading".
  slowLeg = RYR.id;
  await byBoard.evaluate((id) => (location.hash = `#/flight/${id}`), RYR.id);
  await byBoard.waitForFunction(() => !document.querySelector('#g-wait').hidden && document.querySelector('#g-title')?.textContent === '4CA6FB', null, { timeout: 10_000 });
  must(!(await byBoard.isVisible('#g-expect')), 'the expected box of the last leg is shown while another loads');
  await byBoard.waitForSelector('#g-body:not([hidden])', { timeout: 10_000 });
  must(!(await byBoard.isVisible('#g-expect')), 'a landed leg has an expected box');
  slowLeg = null;
  await byBoard.close();

  const gapLines = (p) => p.evaluate(async () => (await window.__map.getSource('trail').getData()).features.filter((f) => f.properties.gap === 1).length);
  const scrubTo = (p, step) => p.evaluate((value) => {
    const scrub = document.querySelector('#r-scrub');
    scrub.value = String(value);
    scrub.dispatchEvent(new Event('input', { bubbles: true }));
  }, step);
  const sparse = await open(`${NEW}#/flight/${LEGS[1].id}`, DESK);
  await sparse.waitForSelector('.ghost', { timeout: 15_000 });
  must((await gapLines(sparse)) === 0, `a simplified stretch is drawn as ${await gapLines(sparse)} silences`);
  await scrubTo(sparse, 375);
  let read = (await sparse.textContent('#r-read')) || '';
  must(read.includes('36,000 ft') && !read.includes('Not heard'), `half way along a simplified stretch the replay says "${read}"`);
  must((await sparse.locator('#g-profile path.gap').count()) === 0, 'the profile draws a simplified stretch as a silence');
  await sparse.waitForFunction(() => !window.__map.isMoving(), null, { timeout: 10_000 });
  await sparse.waitForTimeout(800);
  await shot(sparse, 'leg-simplified');
  await sparse.close();
  ok('a flight expected from its published route says so, with no confidence and no time; simplified stretches are drawn as flown');

  // --- 19c. The backend deployed before predictions: the same panels with nothing expected, and nothing asked twice
  const MID = `/?api=${encodeURIComponent(MID_API)}`;
  const midPage = await open(`${MID}#/flight/${LEGS[1].id}`, DESK);
  await midPage.waitForSelector('.ghost', { timeout: 15_000 });
  // Without the backend's marks the two long steps cannot be told from silences, and are drawn as before.
  must((await gapLines(midPage)) === 2, `without marks the long steps are ${await gapLines(midPage)} silences`);
  await scrubTo(midPage, 375);
  read = (await midPage.textContent('#r-read')) || '';
  must(read.includes('Not heard here'), `without marks the replay says "${read}"`);
  await midPage.evaluate(() => (location.hash = '#11.00/41.3000/2.0800/apt/LEBL'));
  await midPage.waitForFunction(() => (document.querySelector('#ap-board')?.textContent || '').includes('Likely on approach'), null, { timeout: 15_000 });
  text = await panelText(midPage);
  has(text, ['Arrivals 53', 'Likely on approach', 'VLG1075', 'Landed', 'RYR922', 'Nothing says where a flight in the air is going'], 'arrivals on the backend before predictions');
  must(!/Expected|expected|prediction/.test(text), `a backend that predicts nothing shows something expected: ${text.slice(0, 500)}`);
  await midPage.locator('#ap-tabs label', { hasText: 'Departures' }).click();
  await midPage.waitForFunction(() => (document.querySelector('#ap-board')?.textContent || '').includes('DEP123'), null, { timeout: 5000 });
  has(await panelText(midPage), ['DEP123', 'in the air'], 'departures on the backend before predictions');
  must(!(await midPage.isVisible('#ap-tab-routes')) && !(await midPage.isVisible('#ap-fit')), 'a backend without route lists shows the Routes tab');
  await midPage.click('#close');
  await midPage.waitForFunction(() => !!window.__samplePlane('344099'), null, { timeout: 10_000 });
  await clickPlane(midPage, '344099');
  await midPage.waitForFunction(() => document.querySelectorAll('#p-legs button').length === 4, null, { timeout: 10_000 });
  text = await panelText(midPage);
  must(!(await midPage.isVisible('#p-expect')) && !/Expected|expected/.test(text), 'a backend that predicts nothing shows an expected destination');
  await midPage.click('#a-history');
  await midPage.waitForFunction(() => document.querySelectorAll('#c-rows button').length === 3, null, { timeout: 10_000 });
  await midPage.waitForTimeout(800);
  must(!(await midPage.isVisible('#c-routes')) && !(await midPage.isVisible('#c-fit')), 'a backend without route lists shows usual routes');
  await midPage.click('#b-stats');
  await midPage.waitForSelector('#s-body .cells', { timeout: 5000 });
  must(!(await panelText(midPage)).includes('Expected destinations'), 'statistics show predictions the backend does not make');
  // Each route list was asked for once, answered 404, and not again.
  await midPage.evaluate(() => (location.hash = '#11.00/41.3000/2.0800/apt/LEBL'));
  await midPage.waitForSelector('#ap-tabs:not([hidden])', { timeout: 10_000 });
  await midPage.evaluate(() => (location.hash = '#/cs/VLG1075'));
  await midPage.waitForFunction(() => document.querySelectorAll('#c-rows button').length === 3, null, { timeout: 10_000 });
  await midPage.waitForTimeout(500);
  const askedMid = calls.filter((c) => c.origin === MID_API && /\/routes/.test(c.path)).map((c) => c.path);
  must(askedMid.length === 2 && askedMid.some((p) => p.startsWith('/v1/airports/LEBL/routes')) && askedMid.some((p) => p === '/v1/routes/VLG1075'), `route lists asked of a backend without them: ${askedMid}`);
  await midPage.close();
  ok('the backend before predictions shows no expected box, arrivals, routes tab or usual routes, and each route list is asked once');

  // --- 20. The new panels on a phone
  const PHONE = { width: 390, height: 844 };
  const sideways = (p) => p.evaluate(() => document.documentElement.scrollWidth - innerWidth);
  const pLeg = await open(`${NEW}#/flight/${legId}`, PHONE);
  await pLeg.waitForSelector('.ghost', { timeout: 15_000 });
  await pLeg.waitForFunction(() => !window.__map.isMoving(), null, { timeout: 10_000 });
  await pLeg.waitForTimeout(600);
  must((await sideways(pLeg)) <= 0, 'the leg panel scrolls sideways on a phone');
  await shot(pLeg, 'phone-leg');
  await pLeg.click('#grip');
  await pLeg.evaluate(() => document.querySelector('#g-replay-h').scrollIntoView());
  await shot(pLeg, 'phone-replay');
  must(await pLeg.isVisible('#r-play') && await pLeg.isVisible('#r-scrub'), 'the replay controls are not reachable on a phone');
  await pLeg.close();
  const pBoard = await open(`${NEW}#11.00/41.3000/2.0800/apt/LEBL`, PHONE);
  await pBoard.waitForSelector('#ap-tabs:not([hidden])', { timeout: 15_000 });
  await pBoard.click('#grip');
  await pBoard.waitForFunction(() => (document.querySelector('#ap-board')?.textContent || '').includes('BAW478'), null, { timeout: 10_000 });
  must((await sideways(pBoard)) <= 0, 'the board scrolls sideways on a phone');
  await shot(pBoard, 'phone-board');
  await pBoard.waitForSelector('#ap-tab-routes:not([hidden])', { timeout: 10_000 });
  const tabs = await pBoard.evaluate(() => {
    const box = document.querySelector('#ap-tabs').getBoundingClientRect();
    return [...document.querySelectorAll('#ap-tabs label')].map((l) => l.getBoundingClientRect()).every((r) => r.left >= box.left - 1 && r.right <= box.right + 1 && r.right <= innerWidth);
  });
  must(tabs, 'four tabs do not fit the sheet on a phone');
  await pBoard.locator('#ap-tabs label', { hasText: 'Routes' }).click();
  await pBoard.waitForFunction(() => (document.querySelector('#ap-board')?.textContent || '').includes('Destinations heard') && !window.__map.isMoving(), null, { timeout: 10_000 });
  await pBoard.waitForTimeout(1200);
  must((await sideways(pBoard)) <= 0, 'the routes scroll sideways on a phone');
  await shot(pBoard, 'phone-routes');
  await pBoard.evaluate(() => (location.hash = '#11.00/41.3000/2.0800/ac/344099'));
  await pBoard.waitForSelector('#p-expect:not([hidden])', { timeout: 15_000 });
  await pBoard.evaluate(() => document.querySelector('#p-expect').scrollIntoView({ block: 'center' }));
  const box = await pBoard.evaluate(() => {
    const r = document.querySelector('#p-expect').getBoundingClientRect();
    const dd = [...document.querySelectorAll('#p-expect dd')].map((d) => d.getBoundingClientRect());
    return { left: r.left, right: r.right, inside: dd.every((d) => d.left >= r.left && d.right <= r.right) };
  });
  must(box.left >= 0 && box.right <= 390 && box.inside && (await sideways(pBoard)) <= 0, `the expected box does not fit a phone: ${JSON.stringify(box)}`);
  await shot(pBoard, 'phone-expected');
  await pBoard.evaluate(() => (location.hash = '#/stats'));
  await pBoard.waitForSelector('#s-body .cells', { timeout: 10_000 });
  await pBoard.click('#grip');
  await pBoard.click('#grip');
  await shot(pBoard, 'phone-stats');
  must((await sideways(pBoard)) <= 0, 'the statistics scroll sideways on a phone');
  await pBoard.close();
  ok('on a phone the leg, the board, the routes, the expected box and the statistics fit the sheet');

  // --- 20a. The map at a past moment
  await checkPlayback({ open, shot, must, ok, calls, clickPlane, backend: PLAYBACK, old: OLD_API, api: NEW_API });

  // --- 20b. The basemap's server does not answer: the aircraft are drawn on a plain map, and the basemap joins them when it does
  const slowStyles = [];
  await context.route('https://tiles.openfreemap.org/styles/dark', (route) => void slowStyles.push(route));
  const bare = await open(`/?api=${encodeURIComponent(OLD_API)}#11.00/41.3000/2.0800`);
  await bare.waitForFunction(() => window.__skytrace.count >= 9 && !!window.__samplePlane(), null, { timeout: 10_000 });
  must(slowStyles.length === 1, `the basemap was asked for ${slowStyles.length} times`);
  must(await bare.evaluate(() => window.__map.getStyle().layers[0].id === 'background' && !!window.__map.getLayer('planes')), 'the aircraft are not drawn on the plain map');
  await slowStyles[0].fulfill({ contentType: 'application/json', headers: { 'access-control-allow-origin': '*' }, body: blankStyle('#0b1016') });
  await bare.waitForFunction(() => window.__map.getStyle()?.layers[0].id === 'bg' && !!window.__map.getLayer('planes') && !!window.__samplePlane(), null, { timeout: 10_000 });
  await context.unroute('https://tiles.openfreemap.org/styles/dark');
  await bare.close();
  ok('aircraft are drawn before the basemap answers, and stay when it does');

  // --- 20c. Favourites: a star on each panel, one list with what each is doing, and alerts
  /** Waits for something outside the page, as a request that arrived. */
  const until = async (what, test) => {
    for (const end = Date.now() + 15_000; ; await new Promise((resolve) => setTimeout(resolve, 50))) {
      const got = await test();
      if (got) return got;
      must(Date.now() < end, `waited 15 s for ${what}`);
    }
  };
  const starCalls = () => calls.filter((c) => c.origin === STAR_API && /^\/v2\/hex\/.*/.test(c.path));
  const own = async (permission, setup) => {
    const made = await browser.newContext({ viewport: DESK, deviceScaleFactor: 1, reducedMotion: 'reduce' });
    await made.route('**/*', serve);
    // A browser's notifications, kept in a list. The real ones would go to a desktop this machine may not have.
    await made.addInitScript((start) => {
      window.__asked = 0;
      window.__told = [];
      if (start === 'none') return void delete window.Notification;
      window.Notification = class {
        static permission = start;
        static async requestPermission() {
          window.__asked++;
          return (window.Notification.permission = 'granted');
        }
        constructor(title, options) {
          window.__told.push(`${title} | ${options.body} | ${options.tag}`);
        }
        close() {}
      };
    }, permission);
    if (setup) await made.addInitScript(setup);
    return made;
  };
  /** The next check, now instead of in a minute: the page asks at once when it comes back online. */
  const nextCheck = async (p) => {
    const before = starCalls().length;
    await p.evaluate(() => window.dispatchEvent(new Event('online')));
    await until('the next check', () => starCalls().length > before);
  };
  const STARS = `/?api=${encodeURIComponent(STAR_API)}`;
  const favRow = (p, key) => p.locator(`#fv-rows li[data-key="${key}"]`);
  const rowSays = (p, key, wants) => p.waitForFunction(([k, all]) => {
    const said = document.querySelector(`#fv-rows li[data-key="${k}"]`)?.textContent || '';
    return all.every((want) => said.includes(want));
  }, [key, wants], { timeout: 15_000 }).catch(async () => {
    throw new Error(`the favourite ${key} says "${await favRow(p, key).textContent().catch(() => 'nothing')}", not ${wants}`);
  });

  const mine = await own('default');
  const favs = await open(`${STARS}#11.00/41.3000/2.0800/ac/344099`, DESK, mine);
  await favs.waitForSelector('#v-aircraft:not([hidden])', { timeout: 15_000 });
  must((await favs.getAttribute('#star', 'aria-pressed')) === 'false', 'the star is pressed before anything was starred');
  await favs.click('#star');
  must((await favs.getAttribute('#star', 'aria-pressed')) === 'true' && (await favs.getAttribute('#star', 'aria-label')) === 'Favourite: EC-LLJ', 'the star did not take the aircraft');
  has((await favs.textContent('#toast')) || '', ['EC-LLJ added to favourites'], 'the message after starring');
  await favs.evaluate(() => (location.hash = '#11.00/41.3000/2.0800/apt/LEBL'));
  await favs.waitForSelector('#v-airport:not([hidden])', { timeout: 10_000 });
  must((await favs.getAttribute('#star', 'aria-pressed')) === 'false', 'the star of the aircraft is on the airport');
  await favs.focus('#star');
  await favs.keyboard.press('Enter');
  await favs.evaluate(() => (location.hash = '#11.00/41.3000/2.0800/cs/VLG1075'));
  await favs.waitForSelector('#v-callsign:not([hidden])', { timeout: 10_000 });
  await favs.click('#star');
  must(starCalls().filter((c) => c.path.includes(',')).length === 0, 'all favourites were asked about with the list closed and no alerts');
  await favs.click('#b-favs');
  await favs.waitForSelector('#v-favourites:not([hidden])', { timeout: 5000 });
  await rowSays(favs, 'aircraft/344099', ['EC-LLJ', 'A320', 'In the air as VLG1075', '24,000 ft', '432 kt', 'from MAD', 'expected BCN, 86%']);
  await rowSays(favs, 'flight/VLG1075', ['VLG1075', 'In the air', 'from MAD', 'expected BCN, 86%', '24,000 ft']);
  await rowSays(favs, 'airport/LEBL', ['BCN · Barcelona', 'LEBL', '2 on the ground', '53 landed and 2 left in the last 12 hours']);
  has(await panelText(favs), ['Kept in this browser only', 'no accounts', 'Off. Switch on to be told when', 'while Skytrace is open in a tab', 'every 3 minutes in a background tab, and never when it is closed'], 'the list of favourites');
  must((await favs.evaluate(() => window.__asked)) === 0, 'the page asked for notifications by itself');

  // Another tab of the same browser stars two more: a parked aircraft, and one nobody hears.
  const second = await open(`${STARS}#11.00/41.3000/2.0800/ac/3420cc`, DESK, mine);
  await second.waitForSelector('#star:not([hidden])', { timeout: 15_000 });
  await second.click('#star');
  await rowSays(favs, 'aircraft/3420cc', ['EC-IZR', 'On the ground at BCN · Barcelona', 'parked since', '4 h 0 min']);
  // The second is starred while the page waits for an answer about the others: it is asked about next, not in a minute.
  let release;
  heldBatch = new Promise((resolve) => (release = resolve));
  await nextCheck(favs);
  await second.evaluate(() => {
    const kept = JSON.parse(localStorage.getItem('skytrace.favourites'));
    kept.stars.push({ kind: 'aircraft', id: '4ca6fb', name: 'EI-DYX', at: Date.now() });
    localStorage.setItem('skytrace.favourites', JSON.stringify(kept));
  });
  await favRow(favs, 'aircraft/4ca6fb').waitFor({ timeout: 5000 });
  release();
  heldBatch = null;
  await rowSays(favs, 'aircraft/4ca6fb', ['EI-DYX', 'Contact lost', 'last heard']);
  must(starCalls().some((c) => c.path === '/v2/hex/344099,3420cc,4ca6fb'), `the starred aircraft were not asked about in one request: ${starCalls().map((c) => c.path)}`);
  await shot(favs, 'favourites');
  ok('aircraft, airports and flight numbers are starred on their panels and listed with what they do now, in every tab');

  // A favourite carries a star on the map, up and to the right of the aircraft.
  await favs.click('#close');
  await favs.evaluate(() => window.__map.jumpTo({ center: [2.08, 41.3], zoom: 11 }));
  await favs.waitForFunction(() => !!window.__samplePlane('344099') && !!window.__samplePlane('aaa001'), null, { timeout: 10_000 });
  const goldAt = async (hex) => {
    const at = await favs.evaluate((x) => window.__samplePlane(x), hex);
    const img = decodePng(await shot(favs, 'favourites-map'));
    let n = 0;
    for (let y = Math.round(at.y) - 20; y < at.y; y++) for (let x = Math.round(at.x); x < at.x + 20; x++) {
      const i = (y * img.width + x) * 4;
      if (img.rgba[i] > 230 && img.rgba[i + 1] > 180 && img.rgba[i + 1] < 230 && img.rgba[i + 2] < 130) n++;
    }
    return n;
  };
  const [marked, plain] = [await goldAt('344099'), await goldAt('aaa001')];
  must(marked >= 20 && plain === 0, `the star covers ${marked} pixels at a favourite and ${plain} at another aircraft`);
  ok('a favourite carries a star on the map', `${marked} pixels`);

  // Removing leaves a way back in its place, by keyboard too, and a click opens the favourite.
  await favs.click('#b-favs');
  await favs.focus('#fv-rows li[data-key="airport/LEBL"] .fav-drop');
  await favs.keyboard.press('Enter');
  must((await favs.evaluate(() => document.activeElement?.textContent)) === 'Undo', 'the focus is not on Undo after a removal');
  must(!(await favs.evaluate(() => localStorage.getItem('skytrace.favourites').includes('LEBL'))), 'the removed airport is still stored');
  await favs.keyboard.press('Enter');
  await favs.waitForFunction(() => document.activeElement?.closest('li')?.dataset.key === 'airport/LEBL' && localStorage.getItem('skytrace.favourites').includes('LEBL'), null, { timeout: 5000 });
  await favs.click('#fv-rows li[data-key="airport/LEBL"] .fav-open');
  await favs.waitForSelector('#v-airport:not([hidden])', { timeout: 5000 });
  must((await favs.getAttribute('#star', 'aria-pressed')) === 'true', 'the star of a favourite airport is not pressed');
  await favs.click('#b-favs');
  await favs.click('#fv-rows li[data-key="aircraft/4ca6fb"] .fav-open');
  await favs.waitForSelector('#v-leg:not([hidden])', { timeout: 10_000 });
  ok('a favourite opens on a click, a silent aircraft on its last flight, and a removal can be undone');

  // Alerts: off until switched on, then each event once, whatever the number of tabs.
  await favs.click('#b-favs');
  await favs.click('#fv-switch');
  must((await favs.evaluate(() => window.__asked)) === 1 && (await favs.getAttribute('#fv-switch', 'aria-checked')) === 'true', 'switching alerts on did not ask for the permission once');
  await favs.waitForFunction(() => (document.querySelector('#fv-alerts-note')?.textContent || '').startsWith('On, as notifications of this browser'), null, { timeout: 5000 });
  await second.evaluate(() => (window.Notification.permission = 'granted'));
  const seenBy = (p) => p.evaluate(() => Object.keys(JSON.parse(localStorage.getItem('skytrace.favourites.seen') || '{}').aircraft || {}).length);
  await until('the first check to be kept', async () => (await seenBy(favs)) === 3);
  const told = async () => [...(await favs.evaluate(() => window.__told)), ...(await second.evaluate(() => window.__told))];
  must((await told()).length === 0, `something was announced at the switch: ${await told()}`);
  // The parked one takes off, and nobody hears the flying one any more.
  sky['3420cc'] = inTheAir({ hex: '3420cc', flight: 'IBE05FR', r: 'EC-IZR', t: 'A320', category: 'A3', alt_baro: 3000, gs: 210, track: 70, lat: 41.32, lon: 2.2 });
  skyLegs['3420cc'] = [leg({ icao: '3420cc', callsign: 'IBE05FR', reg: 'EC-IZR', type: 'A320', first_seen_ms: Date.now() - 90_000, takeoff_ms: Date.now() - 60_000, status: 'airborne', landed_ms: null, landing_observed: false, last_seen_ms: Date.now(), origin: place.LEBL }), IBE];
  const flown = sky[344099];
  delete sky[344099];
  await Promise.all([nextCheck(favs), nextCheck(second)]);
  await until('the take-off to be told', async () => (await told()).length > 0);
  await nextCheck(favs);
  await rowSays(favs, 'aircraft/3420cc', ['In the air as IBE05FR', '3,000 ft', 'from BCN']);
  await rowSays(favs, 'aircraft/344099', ['Not heard now']);
  // The silent one is taken to have landed.
  sky[344099] = () => ({ inferred: { icao: '344099', callsign: 'VLG1075', reg: 'EC-LLJ', type: 'A320', category: 'A3', inferred: true, basis: 'approach', airport: place.LEBL, lat: 41.2971, lon: 2.0785, position: 'airport', since_ms: lastAir[344099], last_heard: { lat: 41.31, lon: 2.1, alt_ft: 600, km: 2.1 }, flight_id: LEGS[0].id } });
  skyLegs[344099] = [{ ...LEGS[0], status: 'landed', landing: 'inferred', landing_basis: 'approach', last_seen_ms: lastAir[344099], destination: place.LEBL, predicted: null }, ...LEGS.slice(1)];
  await Promise.all([nextCheck(favs), nextCheck(second)]);
  await until('the landing to be told', async () => (await told()).length > 1);
  await nextCheck(second);
  await nextCheck(favs);
  await rowSays(favs, 'aircraft/344099', ['Last seen landing at BCN · Barcelona, not heard on the ground']);
  const said = await told();
  must(said.length === 2, `${said.length} alerts for two events: ${said.join(' / ')}`);
  must(/^IBE05FR \(EC-IZR\) took off \| From Barcelona \(BCN\) at \d\d:\d\d \| skytrace-3420cc$/.test(said[0]), `the take-off reads "${said[0]}"`);
  must(/^VLG1075 \(EC-LLJ\) is on the ground \| At Barcelona \(BCN\)\. The landing itself was not heard; last heard in the air at \d\d:\d\d\. \| skytrace-344099$/.test(said[1]), `the landing reads "${said[1]}"`);
  ok('alerts ask for the permission at the switch only, and tell a take-off and a landing once across two tabs', said[0]);
  sky[344099] = flown;
  skyLegs[344099] = LEGS;
  // In the background without alerts nothing is asked, not even by a page that comes back online.
  await second.close();
  await favs.click('#fv-switch');
  must((await favs.evaluate(() => localStorage.getItem('skytrace.favourites.seen'))) === '{"v":1,"checkedAt":0,"aircraft":{}}', 'switching off kept what the alerts knew');
  // Counted in the page, as each request starts: the one the switch sends just before can arrive here just after.
  await favs.evaluate(() => {
    window.__askedHidden = [];
    const real = window.fetch;
    window.fetch = (...args) => {
      const url = String(args[0]?.url ?? args[0]);
      if (document.hidden && url.includes('/v2/hex/')) window.__askedHidden.push(url);
      return real(...args);
    };
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => true });
    document.dispatchEvent(new Event('visibilitychange'));
    window.dispatchEvent(new Event('online'));
  });
  await favs.waitForTimeout(2500);
  const askedHidden = await favs.evaluate(() => window.__askedHidden);
  must(!askedHidden.length, `a hidden tab with alerts off asked about the favourites: ${askedHidden}`);
  await mine.close();

  // Notifications blocked: the event is shown inside the page, with the reason.
  const blocked = await own('denied');
  const inPage = await open(`${STARS}#11.00/41.3000/2.0800/ac/344099`, DESK, blocked);
  await inPage.waitForSelector('#star:not([hidden])', { timeout: 15_000 });
  await inPage.click('#star');
  await inPage.click('#b-favs');
  await inPage.click('#fv-switch');
  has((await inPage.textContent('#fv-alerts-note')) || '', ['shown only inside this page', 'blocked for this site in the browser'], 'the switch with notifications blocked');
  await until('the first check to be kept', async () => (await seenBy(inPage)) === 1);
  const down = Date.now();
  sky[344099] = () => ({ ac: { ...LIVE[1], alt_baro: 'ground', gs: 9, seen_pos: 0 } });
  skyLegs[344099] = [{ ...LEGS[0], status: 'landed', landing: 'observed', landed_ms: down, last_seen_ms: down, destination: place.LEBL, predicted: null }, ...LEGS.slice(1)];
  await nextCheck(inPage);
  await inPage.waitForSelector('.star-card', { timeout: 10_000 });
  must(/^VLG1075 \(EC-LLJ\) landedAt Barcelona \(BCN\) at \d\d:\d\d from Madrid \(MAD\) · flew \d+ minShown here because notifications are blocked for this site in the browser\./.test((await inPage.textContent('.star-card')) || ''), `the alert in the page reads "${await inPage.textContent('.star-card')}"`);
  await rowSays(inPage, 'aircraft/344099', ['Taxiing at BCN · Barcelona', 'landed ']);
  await shot(inPage, 'favourites-card');
  await inPage.click('.star-card .dismiss');
  must((await inPage.locator('.star-card').count()) === 0, 'an alert in the page cannot be dismissed');
  sky[344099] = flown;
  skyLegs[344099] = LEGS;
  await blocked.close();
  ok('with notifications blocked an alert is shown inside the page and says why');

  // Damaged data, storage that is blocked, and a phone.
  const damaged = await own('none', () => localStorage.setItem('skytrace.favourites', '{"v":1,"stars":[{"kind"'));
  const torn = await open(`${STARS}#11.00/41.3000/2.0800`, PHONE, damaged);
  await torn.click('#b-favs');
  has(await panelText(torn), ['No favourites yet', 'press the star at the top right'], 'the empty list');
  must(!(await torn.isVisible('#fv-switch')), 'an empty list offers alerts');
  await shot(torn, 'favourites-empty');
  await damaged.close();
  const noStore = await own('none', () => Object.defineProperty(window, 'localStorage', { get() { throw new DOMException('blocked', 'SecurityError'); } }));
  const small = await open(`${STARS}#11.00/41.3000/2.0800/ac/344099`, PHONE, noStore);
  await small.waitForSelector('#star:not([hidden])', { timeout: 15_000 });
  await small.click('#star');
  has((await small.textContent('#toast')) || '', ['until this page is closed'], 'the message with storage blocked');
  await small.evaluate(() => (location.hash = '#11.00/41.3000/2.0800/ac/3420cc'));
  await small.waitForFunction(() => document.querySelector('#star').getAttribute('aria-label') === 'Favourite: EC-IZR', null, { timeout: 10_000 });
  await small.click('#star');
  await small.click('#b-favs');
  await rowSays(small, 'aircraft/344099', ['In the air as VLG1075']);
  await small.click('#fv-switch');
  has(await panelText(small), ['lets the page store nothing', 'no notifications for web pages'], 'the list with storage blocked');
  await small.click('#grip');
  const fit = await small.evaluate(() => {
    const cut = [...document.querySelectorAll('#v-favourites *, #b-favs')].filter((e) => e.scrollWidth > e.clientWidth + 1 && e.clientWidth > 0 && getComputedStyle(e).display !== 'inline');
    const small = [...document.querySelectorAll('#star, #b-favs, .fav-drop, #fv-switch')].filter((e) => !e.hidden && Math.min(e.getBoundingClientRect().width, e.getBoundingClientRect().height) < 40);
    return [...cut, ...small].map((e) => `${e.tagName}#${e.id}.${e.className}`);
  });
  must(!fit.length && (await sideways(small)) <= 0, `cut or too small on a phone: ${fit}`);
  await shot(small, 'phone-favourites');
  await noStore.close();
  ok('damaged data is an empty list, blocked storage is said, and the list fits a phone');

  // --- 21. Speed with 10,000 simulated aircraft
  const perf = await open('/?synthetic=10000#1.80/24.0000/12.0000');
  await perf.waitForFunction(() => window.__skytrace.fps > 0, null, { timeout: 15_000 });
  const measured = await perf.evaluate(() => new Promise((resolve) => {
    const start = performance.now();
    let frames = 0;
    function loop(now) {
      frames += 1;
      if (now - start < 5000) requestAnimationFrame(loop);
      else resolve({ fps: frames / ((now - start) / 1000), load: window.__skytrace.firstMapLoadMs, count: window.__skytrace.count });
    }
    requestAnimationFrame(loop);
  }));
  must(measured.count > 3000, `only ${measured.count} simulated aircraft drawn`);
  await shot(perf, 'world');
  await perf.close();
  console.log(`first-load ms: ${Math.round(measured.load)}`);
  console.log(`fps over 5s with ${measured.count} aircraft: ${measured.fps.toFixed(1)} (software GL)`);

  must(!outside.length, `requests left this machine: ${[...new Set(outside)].slice(0, 5)}`);
  must(!errors.length, `page errors:\n${errors.join('\n')}`);
  console.log(`\n${steps.length} checks passed. Screenshots are in ${shots}`);
  await browser.close();
  finish(0);
} catch (error) {
  console.error(error);
  finish(1);
}

function iconAt(png, x, y) {
  const img = decodePng(png);
  const cx = Math.round(x);
  const cy = Math.round(y);
  let peak = 0;
  for (let dy = -8; dy <= 8; dy++) {
    for (let dx = -8; dx <= 8; dx++) {
      if (dx * dx + dy * dy > 64) continue;
      peak = Math.max(peak, lum(img, cx + dx, cy + dy));
    }
  }
  const ring = [];
  for (let i = 0; i < 12; i++) {
    const angle = (i / 12) * Math.PI * 2;
    ring.push(lum(img, Math.round(cx + Math.cos(angle) * 36), Math.round(cy + Math.sin(angle) * 36)));
  }
  ring.sort((p, q) => p - q);
  const bg = ring[Math.floor(ring.length / 2)];
  return { ok: peak > 140 && peak > bg + 40, peak: Math.round(peak), bg: Math.round(bg) };
}

function lum(img, x, y) {
  if (x < 0 || y < 0 || x >= img.width || y >= img.height) return 0;
  const i = (y * img.width + x) * 4;
  return img.rgba[i] * 0.2126 + img.rgba[i + 1] * 0.7152 + img.rgba[i + 2] * 0.0722;
}

function decodePng(buf) {
  let p = 8;
  let width = 0;
  let height = 0;
  let colorType = 0;
  const idat = [];
  while (p + 8 <= buf.length) {
    const len = buf.readUInt32BE(p);
    const type = buf.toString('ascii', p + 4, p + 8);
    const data = buf.subarray(p + 8, p + 8 + len);
    if (type === 'IHDR') {
      width = data.readUInt32BE(0);
      height = data.readUInt32BE(4);
      colorType = data[9];
    } else if (type === 'IDAT') idat.push(data);
    else if (type === 'IEND') break;
    p += 12 + len;
  }
  const bpp = colorType === 6 ? 4 : colorType === 2 ? 3 : 0;
  if (!bpp) throw new Error(`unsupported png color type ${colorType}`);
  const raw = inflateSync(Buffer.concat(idat));
  const stride = width * bpp;
  const rgba = Buffer.alloc(width * height * 4);
  let s = 0;
  let prev = Buffer.alloc(stride);
  for (let y = 0; y < height; y++) {
    const filter = raw[s++];
    const row = Buffer.from(raw.subarray(s, s + stride));
    s += stride;
    for (let i = 0; i < stride; i++) {
      const left = i >= bpp ? row[i - bpp] : 0;
      const up = prev[i];
      const ul = i >= bpp ? prev[i - bpp] : 0;
      if (filter === 1) row[i] = (row[i] + left) & 255;
      else if (filter === 2) row[i] = (row[i] + up) & 255;
      else if (filter === 3) row[i] = (row[i] + ((left + up) >> 1)) & 255;
      else if (filter === 4) {
        const pa = Math.abs(up - ul);
        const pb = Math.abs(left - ul);
        const pc = Math.abs(left + up - 2 * ul);
        const pr = pa <= pb && pa <= pc ? left : pb <= pc ? up : ul;
        row[i] = (row[i] + pr) & 255;
      }
    }
    prev = row;
    for (let x = 0; x < width; x++) {
      const di = (y * width + x) * 4;
      const si = x * bpp;
      rgba[di] = row[si];
      rgba[di + 1] = row[si + 1];
      rgba[di + 2] = row[si + 2];
      rgba[di + 3] = bpp === 4 ? row[si + 3] : 255;
    }
  }
  return { width, height, rgba };
}

async function waitForServer(url) {
  for (let i = 0; i < 80; i++) {
    try {
      const res = await fetch(url);
      if (res.ok) return;
    } catch {
      // preview is still booting
    }
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
  throw new Error('preview server did not start');
}
