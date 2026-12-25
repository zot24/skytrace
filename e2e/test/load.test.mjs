// A measurement more than a test: 20,000 synthetic aircraft (SKYTRACE_E2E_LOAD_COUNT) through real ticks, then how long
// the public routes take and how much memory the Worker holds. The limits asserted are loose,
// to catch a route that went quadratic, not to pin a number.
import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { distanceKm, MIN, random, row } from '../lib/feed.mjs';
import { Backend } from '../lib/workerd.mjs';

const T0 = Date.UTC(2026, 10, 10, 12, 0, 0);
// 20,000 unless SKYTRACE_E2E_LOAD_COUNT says otherwise: the live backend tracked 32,000 on 25 December 2026.
const COUNT = Number(process.env.SKYTRACE_E2E_LOAD_COUNT || 20_000);
const PART = Math.ceil(COUNT / 8);
const TICKS = 6;
const dir = mkdtempSync(path.join(tmpdir(), 'skytrace-e2e-load-'));
const backend = new Backend({ bundle: 'replay', dir, vars: { SKYTRACE_REPLAY: '1', SKYTRACE_REPLAY_START_MS: String(T0 - 5000), PERMITTED_FEEDS: 'adsb.fi,opensky' } });

// Three in four fly, spread over the inhabited latitudes. The rest stand or taxi on the ground
// at an airport of the backend's table, within 1 km of its reference point, and crowd the
// airports near London: a quarter of them are at the 100 nearest, so the point query below
// is asked where the ground is busiest.
const rand = random(20_000);
const LONDON = [51.5, -0.1];
const FIELDS = readFileSync(new URL('../../backend/data/airports.tsv', import.meta.url), 'utf8').trim().split('\n')
  .map((line) => line.split('\t')).map(([ident, , lat, lon]) => ({ ident, pos: [Number(lat), Number(lon)] }))
  .filter((a) => Math.abs(a.pos[0]) < 70)
  .sort((a, b) => distanceKm(LONDON, a.pos) - distanceKm(LONDON, b.pos));
const TYPES = ['B738', 'A320', 'A21N', 'B77W', 'E190', 'C172', 'AT76', 'A359'];
const fleet = Array.from({ length: COUNT }, (_, i) => {
  const flying = rand() < 0.75;
  const field = FIELDS[Math.floor(FIELDS.length * rand() ** 3)];
  return {
    hex: (0x400000 + i * 7).toString(16).padStart(6, '0'),
    callsign: `${['BAW', 'RYR', 'DLH', 'AFR', 'UAL', 'EZY', 'KLM', 'SWA'][i % 8]}${1000 + (i % 9000)}`,
    reg: `G-${(i + 46656).toString(36).toUpperCase().padStart(4, 'A')}`,
    type: TYPES[i % TYPES.length],
    category: 'A3',
    squawk: i % 4000 === 17 ? '7700' : '2000',
    field: flying ? null : field.ident,
    lat: flying ? -45 + rand() * 110 : field.pos[0] + (rand() - 0.5) * 0.012,
    lon: flying ? -180 + rand() * 360 : field.pos[1] + (rand() - 0.5) * 0.012,
    track: rand() * 360,
    alt: flying ? 3000 + Math.round(rand() * 35) * 1000 : 'ground',
    gs: flying ? 250 + rand() * 250 : rand() < 0.5 ? 0 : 12,
  };
});

function reply(minute, nowMs, part = fleet) {
  const ac = part.map((a) => {
    const km = (a.gs * 1.852 * minute) / 60;
    const lat = a.lat + (km / 111) * Math.cos((a.track * Math.PI) / 180);
    const lon = a.lon + (km / (111 * Math.cos((a.lat * Math.PI) / 180))) * Math.sin((a.track * Math.PI) / 180);
    return row({ ...a, pos: [Math.max(-85, Math.min(85, lat)), ((lon + 540) % 360) - 180], rate: 0 });
  });
  return JSON.stringify({ ac, msg: 'No error', now: nowMs, total: ac.length, ctime: nowMs, ptime: 40 });
}

const quantile = (sorted, q) => sorted[Math.min(sorted.length - 1, Math.floor(q * sorted.length))];
const mb = (bytes) => `${(bytes / 1048576).toFixed(1)} MB`;

/** Where the Worker's memory is, from `/replay/stats`: each part in bytes an aircraft, largest first. */
function breakdown(stats) {
  const { aircraft, tracks, track_points: points, legs, sizes, bytes } = stats.tracker;
  const parts = Object.entries(bytes).filter(([name, n]) => name !== 'accounted' && n > 0).sort((a, b) => b[1] - a[1]);
  return [
    `  ${aircraft} aircraft, ${tracks} open segments with ${points} points, ${legs} legs`,
    `  the allocator holds ${mb(stats.heap.live_bytes)} in ${stats.heap.blocks} blocks, ${Math.round(stats.heap.live_bytes / aircraft)} bytes an aircraft; the parts below account for ${mb(bytes.accounted)}`,
    ...parts.map(([name, n]) => `  ${name.padEnd(18)} ${mb(n).padStart(8)}  ${String(Math.round(n / aircraft)).padStart(5)} bytes an aircraft`),
    `  sizes in bytes: ${Object.entries(sizes).map(([name, n]) => `${name} ${n}`).join(', ')}`,
  ].join('\n');
}

describe(`${COUNT} aircraft at once`, () => {
  before(() => backend.start());
  after(async () => {
    await backend.stop();
    rmSync(dir, { recursive: true, force: true });
  });

  it('takes them in through ticks and answers every route', async () => {
    const rssEmpty = backend.rssBytes();
    const wasmEmpty = (await backend.get('/replay/stats')).wasm_memory_bytes;
    // First in 8 replies of an eighth each, a second apart, as the feeds' regional replies arrive. The
    // Worker's memory never shrinks, so this is the reading closest to what the aircraft take:
    // a 7 MB reply parsed at once, as below, mostly measures the parse.
    const first = { rows: 0, legs: 0 };
    for (let i = 0; i < 8; i++) {
      const nowMs = T0 - 20_000 + i * 1000;
      const log = await backend.tick(nowMs, { 'adsb.fi': reply(0, nowMs, fleet.slice(i * PART, (i + 1) * PART)) });
      assert.equal(log.tracked, Math.min(COUNT, (i + 1) * PART));
      first.rows += log.rows_written;
      first.legs += log.flight_writes;
    }
    const heldStats = await backend.get('/replay/stats');
    const held = heldStats.wasm_memory_bytes;
    const rssHeld = backend.rssBytes();
    console.log(`load memory, ${COUNT} aircraft seen once, taken in ${PART} at a time:\n${breakdown(heldStats)}`);
    const logs = [];
    let bodyBytes = 0;
    for (let minute = 0; minute < TICKS; minute++) {
      const nowMs = T0 + minute * MIN + 1000;
      const body = reply(minute, nowMs);
      bodyBytes = body.length;
      const started = performance.now();
      const log = await backend.tick(nowMs, { 'adsb.fi': body });
      logs.push({ rows: log.rows_written, legs: log.flight_writes, tookMs: log.took_ms, wallMs: Math.round(performance.now() - started) });
      assert.equal(log.polls['adsb.fi'].fixes, COUNT, `tick ${minute} parsed every row`);
      assert.equal(log.tracked, COUNT);
    }
    const ticked = await backend.get('/replay/stats');
    console.log(`load: ${COUNT} aircraft, one adsb.fi reply of ${mb(bodyBytes)} a tick`);
    console.log(`load first sight of ${COUNT} aircraft: ${first.rows} rows written, ${first.legs} of them legs opened (each also writes its callsign index entry)`);
    console.log(`load ticks: rows written ${logs.map((l) => l.rows).join(' ')}; leg writes ${logs.map((l) => l.legs).join(' ')};`
      + ` tick took ${logs.map((l) => l.tookMs).join(' ')} ms in the Worker, ${logs.map((l) => l.wallMs).join(' ')} ms with the upload`);

    const stats = await backend.get('/v1/stats');
    assert.equal(stats.tracked, COUNT);
    assert.equal(stats.live, COUNT);
    assert.equal(stats.flights.airborne, stats.airborne, 'every aircraft in the air has a leg');
    assert.equal((await backend.get('/v1/emergencies')).count, fleet.filter((a) => a.squawk === '7700').length);

    // The ground of each airport is counted over every aircraft held. The fleet's ground
    // aircraft all stand or taxi within 3 km of an airport, so the world's summary has them all.
    const sum = (list, key) => list.reduce((n, a) => n + a[key], 0);
    const world = (await backend.get('/v1/aircraft')).airports;
    const grounded = fleet.filter((a) => a.field);
    assert.equal(sum(world, 'parked'), grounded.filter((a) => a.gs === 0).length, 'every standing aircraft is parked at an airport');
    assert.equal(sum(world, 'moving'), grounded.filter((a) => a.gs !== 0).length, 'every taxiing aircraft is at an airport');
    const point = await backend.get('/v2/point/51.5/-0.1/250');
    const byIdent = new Map(world.map((a) => [a.icao, a]));
    for (const a of point.airports) assert.deepEqual(a, byIdent.get(a.icao), `${a.icao} around London and in the world`);
    // Their transponders are on, so they are live rows here. A silent one is a parked row, cut at 200.
    const standing = point.ac.filter((r) => r.alt_baro === 'ground' && r.gs === 0).length;
    assert.ok(sum(point.airports, 'parked') >= standing && standing > 200, `${sum(point.airports, 'parked')} parked, ${standing} standing rows`);
    console.log(`load ground summary: ${world.length} airports with ${sum(world, 'parked')} parked and ${sum(world, 'moving')} moving in the world;`
      + ` 250 nm around London ${point.airports.length} airports with ${sum(point.airports, 'parked')} parked and ${sum(point.airports, 'moving')} moving, ${JSON.stringify(point.airports).length} bytes of the reply`);

    const one = fleet[4242];
    const routes = {
      '/health': '/health',
      '/v1/aircraft (world)': '/v1/aircraft',
      '/v1/aircraft?bbox (Europe)': '/v1/aircraft?bbox=-10,36,30,60',
      '/v1/aircraft?bbox (2° box)': '/v1/aircraft?bbox=-1,51,1,53',
      '/v2/point 250 nm': '/v2/point/51.5/-0.1/250',
      '/v1/stationary (world)': '/v1/stationary',
      '/v1/emergencies': '/v1/emergencies',
      '/v1/stats': '/v1/stats',
      '/v1/search?q=BAW1': '/v1/search?q=BAW1',
      '/v1/search?q=reg': `/v1/search?q=${one.reg}`,
      '/v1/aircraft/{icao}': `/v1/aircraft/${one.hex}`,
      '/v1/aircraft/{icao}/flights': `/v1/aircraft/${one.hex}/flights`,
      '/v1/callsign/{c}/flights': `/v1/callsign/${one.callsign}/flights`,
      '/v1/airports/LHR/board': '/v1/airports/LHR/board',
      '/v1/views': '/v1/views',
    };
    const lines = [];
    for (const [name, route] of Object.entries(routes)) {
      const times = [];
      let bytes = 0;
      for (let i = 0; i < 25; i++) {
        const started = performance.now();
        const res = await backend.fetch(route);
        bytes = (await res.arrayBuffer()).byteLength;
        times.push(performance.now() - started);
        assert.equal(res.status, 200, route);
      }
      times.sort((a, b) => a - b);
      const [p50, p95] = [quantile(times, 0.5), quantile(times, 0.95)];
      lines.push(`  ${name.padEnd(30)} p50 ${p50.toFixed(1).padStart(7)} ms   p95 ${p95.toFixed(1).padStart(7)} ms   ${String(bytes).padStart(9)} bytes`);
      assert.ok(p50 < 2000, `${name}: p50 ${p50.toFixed(0)} ms`);
    }
    console.log(`load route latency, 25 requests each, one at a time, on loopback:\n${lines.join('\n')}`);

    const after = await backend.get('/replay/stats');
    const tick = after.last_tick_heap;
    console.log(`load memory after ${TICKS} ticks a minute apart:\n${breakdown(after)}`);
    console.log(`load memory in a tick that parses one ${mb(bodyBytes)} reply: ${mb(tick.before_bytes)} held before with the reply, ${mb(tick.peak_bytes)} at the most, ${mb(tick.after_bytes)} after;`
      + ` the tick took ${mb(tick.peak_bytes - tick.before_bytes)} above what it began with`);
    // The replay route holds the request's text and the reply it carries besides, about
    // twice the reply, which a deployed tick does not. The allocator's most is with those.
    console.log(`load memory: wasm ${mb(wasmEmpty)} empty, ${mb(held)} with ${COUNT} aircraft taken in ${PART} at a time,`
      + ` ${mb(ticked.wasm_memory_bytes)} after ${TICKS} ticks of whole ${mb(bodyBytes)} replies (the allocator held ${mb(ticked.heap.high_bytes)} at the most),`
      + ` ${mb(after.wasm_memory_bytes)} after the routes (${mb(after.heap.high_bytes)} at the most);`
      + ` workerd RSS ${mb(rssEmpty)}, ${mb(rssHeld)}, ${mb(backend.rssBytes())}; database ${mb(after.database_bytes)}`);
  });

  it('comes back after a restart with every leg', async () => {
    const before = (await backend.get('/v1/stats')).flights;
    await backend.stop();
    const started = performance.now();
    await backend.start();
    const flights = (await backend.get('/v1/stats')).flights;
    console.log(`load restart: ${Math.round(performance.now() - started)} ms until ${flights.airborne} legs in the air were back`);
    assert.deepEqual(flights, before);
  });
});
