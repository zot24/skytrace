// A scripted hour around London, replayed tick by tick through the release Worker in workerd.
// Every assertion reads a public route. The replay route only feeds the ticks.
//
//   4ca6fb RYR922   taxis at Heathrow, flies to Birmingham, lands, parks
//   400a01 BAW12    parked at Heathrow in a database of the first schema, leaves, goes silent in the air
//   3c6444 DLH4TA   first heard in the air, squawks 7700, lands at Gatwick
//   406b2c EZY81RP  takes off at Gatwick, the Worker restarts while it flies, lands at Stansted
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { AIRPORTS, MIN, aircraft, distanceKm, flight, park, replies, taxi } from '../lib/feed.mjs';
import { inspect, makeOldDatabase } from '../lib/olddb.mjs';
import { fixture, sameShape } from '../lib/shape.mjs';
import { Backend } from '../lib/workerd.mjs';

const T0 = Date.UTC(2026, 10, 10, 8, 0, 0);
const HOUR = 60 * MIN;
const { EGLL, EGKK, EGBB, EGSS } = AIRPORTS;
const STAND = [51.472, -0.45];
const NORTH_SEA = [54.2, 4.0];
const LONDON = '-3,50.5,3,55';

const RYR = '4ca6fb';
const OLD = '400a01';
const DLH = '3c6444';
const EZY = '406b2c';
const RESTART_AFTER = 16;
const LAST = 56;

const fleet = [
  aircraft({
    hex: RYR, callsign: 'RYR922', reg: 'EI-DYX', type: 'B738',
    phases: [[0, 3, taxi(EGLL, 0)], [4, 24, flight(EGLL, EGBB, 4, 24, 14000)], [25, 27, taxi(EGBB, 24)], [28, 36, park([EGBB[0], EGBB[1] + 0.0198])]],
  }),
  aircraft({
    hex: OLD, callsign: 'BAW12', reg: 'G-OLDB', type: 'A320',
    phases: [[1, 4, park(STAND)], [5, 7, taxi(STAND, 4)], [8, 20, flight(EGLL, NORTH_SEA, 8, 80, 30000)]],
  }),
  aircraft({
    hex: DLH, callsign: 'DLH4TA', reg: 'D-AIZC', type: 'A320',
    phases: [[2, 22, flight([51.25, 1.9], EGKK, -4, 22, 12000)], [23, 25, taxi(EGKK, 22)]],
    squawks: [[6, 22, '7700']],
  }),
  aircraft({
    hex: EZY, callsign: 'EZY81RP', reg: 'G-EZTD', type: 'A319',
    phases: [[6, 8, taxi(EGKK, 6)], [9, 30, flight(EGKK, EGSS, 9, 30, 9000)], [31, 33, taxi(EGSS, 30)]],
  }),
];

const dir = mkdtempSync(path.join(tmpdir(), 'skytrace-e2e-'));
const backend = new Backend({ bundle: 'replay', dir, vars: { SKYTRACE_REPLAY: '1', SKYTRACE_REPLAY_START_MS: String(T0 - 5000), PERMITTED_FEEDS: 'adsb.fi,opensky' } });
const ticks = [];
let minute = -1;

/** Runs the ticks up to and including `to`, one a minute, each with that minute's replies. */
async function runTo(to) {
  for (minute += 1; minute <= to; minute++) {
    const states = fleet.map((a) => a.at(minute)).filter(Boolean);
    const nowMs = T0 + minute * MIN + 1000;
    const log = await backend.tick(nowMs, replies(states, nowMs));
    assert.deepEqual(log.polls['adsb.fi'], { calls: 1, fixes: states.length, errors: [], centres: log.polls['adsb.fi'].centres }, `tick ${minute}`);
    ticks.push({ minute, rows: log.rows_written, flightWrites: log.flight_writes, fixes: states.length, tookMs: log.took_ms });
  }
  minute = to;
}

const legs = async (icao) => (await backend.get(`/v1/aircraft/${icao}/flights`)).flights;
const live = async () => Object.fromEntries((await backend.get(`/v1/aircraft?bbox=${LONDON}`)).aircraft.map((a) => [a.icao, a]));
const near = (actual, expected, slack, what) => assert.ok(Math.abs(actual - expected) <= slack, `${what}: ${actual}, expected ${expected} ± ${slack}`);
const at = (m) => T0 + m * MIN + 600; // the adsb.fi fix of minute m: the tick's time less seen_pos

describe('a scripted hour, replayed through the Worker', () => {
  before(async () => {
    // A database of the first schema: start once so workerd makes the file, then rewrite it.
    await backend.start();
    await backend.stop();
    const columns = makeOldDatabase(backend.databaseFile(), [
      { icao: OLD, started_ms: T0 - 48 * HOUR, lat: STAND[0], lon: STAND[1], last_seen_ms: T0 - HOUR, ended_ms: null, callsign: 'BAW12' },
      { icao: OLD, started_ms: T0 - 96 * HOUR, lat: 55.95, lon: -3.3725, last_seen_ms: T0 - 60 * HOUR, ended_ms: T0 - 50 * HOUR, callsign: 'BAW1443' },
      { icao: '4b1801', started_ms: T0 - 30 * HOUR, lat: 47.4582, lon: 8.5555, last_seen_ms: T0 - 20 * HOUR, ended_ms: null, callsign: null },
    ]);
    assert.deepEqual(columns, ['icao', 'started_ms', 'lat', 'lon', 'ground', 'last_seen_ms', 'ended_ms', 'callsign']);
    await backend.start();
  });

  after(async () => {
    await backend.stop();
    if (process.exitCode) console.log(backend.log.join(''));
    rmSync(dir, { recursive: true, force: true });
    const rows = ticks.map((t) => t.rows);
    const sum = (xs) => xs.reduce((a, b) => a + b, 0);
    console.log(`scenario: ${ticks.length} ticks, ${sum(ticks.map((t) => t.fixes))} adsb.fi fixes, ${sum(rows)} rows written`
      + ` (${(sum(rows) / ticks.length).toFixed(2)} a tick, most ${Math.max(...rows)}), of them ${sum(ticks.map((t) => t.flightWrites))} leg writes;`
      + ` slowest tick ${Math.max(...ticks.map((t) => t.tookMs))} ms`);
    console.log(`scenario rows by tick: ${rows.join(' ')}`);
  });

  it('migrates a database of the first schema and serves its stays', async () => {
    const health = await backend.get('/health');
    assert.equal(health.stationary, 2, 'both open stays are back in memory');
    near(health.now_ms, T0, 60_000, 'the replayed clock');
    const parked = (await backend.get(`/v1/stationary?bbox=${LONDON}`)).stays;
    assert.equal(parked.length, 1);
    assert.deepEqual(
      { icao: parked[0].icao, callsign: parked[0].callsign, reg: parked[0].reg, since_ms: parked[0].since_ms, last_seen_ms: parked[0].last_seen_ms },
      { icao: OLD, callsign: 'BAW12', reg: null, since_ms: T0 - 48 * HOUR, last_seen_ms: T0 - HOUR },
    );
    // This route selects every column of today's schema, so it fails on an unmigrated table.
    const one = await backend.get(`/v1/aircraft/${OLD}`);
    assert.deepEqual(one.stays.map((s) => [s.started_ms, s.ended_ms, s.reg, s.expired]), [[T0 - 48 * HOUR, null, null, false], [T0 - 96 * HOUR, T0 - 50 * HOUR, null, false]]);
    assert.equal(one.live, null);
    assert.equal((await backend.get(`/v1/aircraft/${OLD}/flights`)).count, 0, 'the flights table was created');
  });

  it('opens a leg at an observed take-off, with its airport', async () => {
    await runTo(5);
    const [leg] = await legs(RYR);
    assert.deepEqual(
      { id: leg.id, status: leg.status, callsign: leg.callsign, reg: leg.reg, type: leg.type, takeoff_observed: leg.takeoff_observed, origin: leg.origin?.icao, destination: leg.destination },
      { id: `${RYR}-${at(3)}`, status: 'airborne', callsign: 'RYR922', reg: 'EI-DYX', type: 'B738', takeoff_observed: true, origin: 'EGLL', destination: null },
    );
    assert.equal(leg.takeoff_ms, at(4));
    const now = await live();
    assert.deepEqual(Object.keys(now).sort(), [DLH, OLD, RYR].sort());
    assert.equal(now[RYR].ground, false);
    assert.equal(now[RYR].alt_ft, 4000);
    assert.equal(now[OLD].ground, true);
  });

  it('keeps the old stay until the aircraft leaves, and fills in its registration', async () => {
    const before = await backend.get(`/v1/aircraft/${OLD}`);
    assert.equal(before.motion.state, 'moving', 'it taxied away at minute 5');
    assert.deepEqual(
      { started_ms: before.stays[0].started_ms, ended_ms: before.stays[0].ended_ms, last_seen_ms: before.stays[0].last_seen_ms, reg: before.stays[0].reg, type: before.stays[0].type },
      { started_ms: T0 - 48 * HOUR, ended_ms: at(5), last_seen_ms: at(4), reg: 'G-OLDB', type: 'A320' },
    );
    assert.equal((await backend.get(`/v1/stationary?bbox=${LONDON}`)).count, 0);
  });

  it('lists an aircraft that squawks 7700', async () => {
    assert.equal((await backend.get('/v1/emergencies')).count, 0);
    await runTo(10);
    const reply = await backend.get('/v1/emergencies');
    assert.deepEqual(reply.aircraft.map((a) => [a.icao, a.squawk, a.emergency, a.ground]), [[DLH, '7700', 'general', false]]);
    sameShape(reply, fixture('v1_emergencies'), 'emergencies');
    // First heard level at 12,000 ft: nothing says where it came from.
    const [leg] = await legs(DLH);
    assert.deepEqual([leg.status, leg.takeoff_observed, leg.origin], ['airborne', false, null]);
  });

  it('shows the departures of Heathrow while they fly', async () => {
    const board = await backend.get('/v1/airports/LHR/board');
    assert.equal(board.airport.icao, 'EGLL');
    assert.deepEqual(board.departures.map((l) => [l.icao, l.status]).sort(), [[OLD, 'airborne'], [RYR, 'airborne']]);
    assert.deepEqual(board.counts, { arrivals: 0, arrivals_found: 0, arrivals_inferred: 0, inbound: 0, departures: 2, ground: 0, ground_inferred: 0 });
    const stats = await backend.get('/v1/stats');
    assert.deepEqual({ live: stats.live, airborne: stats.airborne, on_ground: stats.on_ground, flights: stats.flights },
      { live: 4, airborne: 4, on_ground: 0, flights: { today: 4, day_start_ms: Date.UTC(2026, 10, 10), airborne: 4 } });
  });

  let beforeRestart;
  it('restarts in mid-flight and goes on with the same legs', async () => {
    await runTo(RESTART_AFTER);
    beforeRestart = { ezy: (await legs(EZY))[0], ryr: (await legs(RYR))[0], stats: await backend.get('/v1/stats') };
    assert.equal(beforeRestart.ezy.status, 'airborne');
    assert.equal(beforeRestart.ezy.origin.icao, 'EGKK');

    await backend.stop();
    assert.equal(inspect(backend.databaseFile(), 'flights').rows, 4, 'every open leg is on disk');
    await backend.start();

    // Before any tick: the legs come back from the database, still in the air.
    const restored = (await legs(EZY))[0];
    assert.deepEqual(
      { id: restored.id, status: restored.status, takeoff_ms: restored.takeoff_ms, origin: restored.origin },
      { id: beforeRestart.ezy.id, status: 'airborne', takeoff_ms: beforeRestart.ezy.takeoff_ms, origin: beforeRestart.ezy.origin },
    );
    const stats = await backend.get('/v1/stats');
    assert.deepEqual(stats.flights, { ...beforeRestart.stats.flights }, 'today\'s count and the legs in the air survive');
    assert.equal(stats.live, 0, 'no position is served before a feed is heard again');

    await runTo(RESTART_AFTER + 1);
    const now = await live();
    assert.deepEqual(Object.keys(now).sort(), [DLH, EZY, OLD, RYR].sort());
    assert.equal((await legs(EZY)).length, 1, 'no second leg');
    assert.equal((await backend.get('/v1/emergencies')).count, 1, 'the emergency is listed again');
  });

  it('closes a leg at an observed landing, with its track', async () => {
    await runTo(26);
    const [leg] = await legs(RYR);
    assert.deepEqual(
      { id: leg.id, status: leg.status, landing_observed: leg.landing_observed, landed_ms: leg.landed_ms, origin: leg.origin.icao, destination: leg.destination?.icao, touch_and_goes: leg.touch_and_goes },
      { id: beforeRestart.ryr.id, status: 'landed', landing_observed: true, landed_ms: at(24), origin: 'EGLL', destination: 'EGBB', touch_and_goes: 0 },
    );
    near(leg.distance_km, distanceKm(EGLL, EGBB), 8, 'distance flown');
    // It cruised at 14,000 ft before the restart. A leg in the air is only in memory, so the
    // highest altitude is the highest heard since the restart: a documented limit.
    assert.equal(leg.max_alt_ft, 10500);

    const one = await backend.get(`/v1/flights/${leg.id}`);
    sameShape(one, fixture('v1_flight'), 'flight');
    const points = one.points;
    assert.equal(points.at(-1)[0], at(24));
    assert.equal(points.at(-1)[3], 0, 'it ends on the ground');
    assert.ok(points.every((p, i) => i === 0 || p[0] > points[i - 1][0]), 'points are in order, each once');
    // The restart at minute 16 lost the part of the track that was only in memory.
    const lostMs = Math.max(...points.slice(1).map((p, i) => p[0] - points[i][0]));
    console.log(`track of ${leg.id}: ${points.length} points, first at minute ${(points[0][0] - T0) / MIN | 0}, widest gap ${(lostMs / MIN).toFixed(1)} min`);

    const board = await backend.get('/v1/airports/EGBB/board');
    sameShape(board, fixture('v1_board'), 'board');
    assert.deepEqual(board.arrivals.map((l) => l.id), [leg.id]);
    assert.deepEqual(board.ground.map((g) => [g.icao, g.state, g.flight?.id]), [[RYR, 'active', leg.id]]);
  });

  it('lands the emergency at Gatwick and drops it from the list', async () => {
    const [leg] = await legs(DLH);
    assert.deepEqual([leg.status, leg.landing_observed, leg.landed_ms, leg.origin, leg.destination.icao], ['landed', true, at(22), null, 'EGKK']);
    assert.equal((await backend.get('/v1/emergencies')).count, 0);
  });

  it('lands the leg that flew through the restart', async () => {
    await runTo(34);
    const all = await legs(EZY);
    assert.equal(all.length, 1);
    const leg = all[0];
    assert.deepEqual(
      { id: leg.id, status: leg.status, takeoff_ms: leg.takeoff_ms, landed_ms: leg.landed_ms, origin: leg.origin.icao, destination: leg.destination.icao },
      { id: beforeRestart.ezy.id, status: 'landed', takeoff_ms: at(9), landed_ms: at(30), origin: 'EGKK', destination: 'EGSS' },
    );
    near(leg.distance_km, distanceKm(EGKK, EGSS), 8, 'distance flown, across the restart');
    assert.equal(leg.max_alt_ft, 9000);
    const gatwick = await backend.get('/v1/airports/LGW/board');
    assert.deepEqual(gatwick.departures.map((l) => l.id), [leg.id]);
    assert.deepEqual(gatwick.arrivals.map((l) => l.icao), [DLH]);
  });

  it('parks the aircraft that stood still for five minutes', async () => {
    const parked = (await backend.get(`/v1/stationary?bbox=${LONDON}`)).stays;
    assert.deepEqual(parked.map((p) => [p.icao, p.reg, p.type, p.since_ms]), [[RYR, 'EI-DYX', 'B738', at(28)]]);
    const board = await backend.get('/v1/airports/BHX/board?kind=ground');
    assert.deepEqual(board.ground.map((g) => [g.icao, g.state, g.since_ms]), [[RYR, 'parked', at(28)]]);
    // Both area replies count it on Birmingham's ground, wherever in the area they are centred.
    const birmingham = { icao: 'EGBB', lat: 52.4539, lon: -1.748, parked: 1, moving: 0 };
    for (const route of ['/v2/point/52.45/-1.75/20', '/v2/point/51.5/-0.1/120', `/v1/aircraft?bbox=${LONDON}`]) {
      const reply = await backend.get(route);
      assert.deepEqual(reply.airports.find((a) => a.icao === 'EGBB'), birmingham, route);
    }
    sameShape(await backend.get('/v2/point/52.45/-1.75/20'), fixture('v2_point_parked'), 'point');
    const history = await backend.get(`/v1/aircraft/${RYR}/history?from=${T0 - HOUR}&to=${T0 + 2 * HOUR}`);
    sameShape(history, fixture('v1_history'), 'history');
    assert.equal(history.stays.length, 1);
    assert.ok(history.segments.length >= 1);
  });

  it('closes the leg of the aircraft that went silent as lost', async () => {
    await runTo(49);
    assert.equal((await legs(OLD))[0].status, 'airborne', 'silent for 29 minutes');
    await runTo(LAST);
    const [leg] = await legs(OLD);
    assert.deepEqual(
      { status: leg.status, landing_observed: leg.landing_observed, destination: leg.destination, origin: leg.origin.icao, last_seen_ms: leg.last_seen_ms, takeoff_ms: leg.takeoff_ms },
      { status: 'lost', landing_observed: false, destination: null, origin: 'EGLL', last_seen_ms: at(20), takeoff_ms: at(8) },
    );
    assert.equal(leg.last.alt_ft, 26000);
    assert.equal((await backend.get(`/v1/aircraft?bbox=${LONDON}`)).count, 0, 'nobody has been heard for 20 minutes');
  });

  it('answers the lookups, the statistics and the feeds from what the hour left', async () => {
    const byNumber = await backend.get('/v1/callsign/FR922/flights');
    assert.ok(byNumber.tried.includes('RYR922'));
    assert.deepEqual(byNumber.flights.map((l) => l.icao), [RYR]);
    sameShape(await backend.get(`/v1/aircraft/${RYR}/flights`), fixture('v1_flights'), 'flights');

    const found = await backend.get('/v1/search?q=EI-DYX');
    sameShape(found, fixture('v1_search'), 'search');
    assert.deepEqual(found.results.map((r) => [r.icao, r.state, r.field]), [[RYR, 'parked', 'reg']]);

    const stats = await backend.get('/v1/stats');
    sameShape(stats, fixture('v1_stats'), 'stats');
    assert.deepEqual(stats.flights, { today: 4, day_start_ms: Date.UTC(2026, 10, 10), airborne: 0 });
    assert.deepEqual({ live: stats.live, parked: stats.parked }, { live: 0, parked: 2 });
    const fi = stats.feeds.find((f) => f.src === 'adsb.fi');
    assert.deepEqual({ ok: fi.ok, failures: fi.failures }, { ok: true, failures: 0 });
    // The replayed clock runs on from the tick's start, so the call lands a few real milliseconds after it.
    const sinceTick = fi.last_ok_ms - (T0 + LAST * MIN + 1000);
    assert.ok(sinceTick >= 0 && sinceTick < 1000, `adsb.fi last answered ${sinceTick} ms after the last tick began`);
    assert.deepEqual(
      stats.busiest_airports.map((a) => [a.icao, a.departures, a.arrivals]).sort(),
      [['EGBB', 0, 1], ['EGKK', 1, 1], ['EGLL', 2, 0], ['EGSS', 0, 1]],
    );

    const sources = await backend.get('/v1/sources');
    const hour = sources.hours.find((h) => h.source === 'adsb.fi' && h.hour_ms === T0);
    assert.equal(hour.polls, LAST + 1, 'one adsb.fi poll a tick, counted across the restart');
    assert.equal(hour.errors, 0);

    // The weather route is there, and this build asks no one, the weather service included: nothing is held, so 503.
    const weather = await backend.get('/v1/airports/LHR/weather', 503);
    assert.match(weather.error, /^the weather source did not answer for EGLL/);
    assert.match((await backend.get('/v1/airports/ZZZZ/weather', 404)).error, /^no airport ZZZZ/);
  });

  it('still has all of it after a second restart', async () => {
    await backend.stop();
    await backend.start();
    assert.deepEqual((await backend.get('/v1/stats')).flights, { today: 4, day_start_ms: Date.UTC(2026, 10, 10), airborne: 0 });
    assert.deepEqual((await backend.get(`/v1/stationary?bbox=${LONDON}`)).stays.map((p) => p.icao), [RYR]);
    assert.deepEqual((await backend.get('/v1/airports/EGSS/board')).arrivals.map((l) => l.icao), [EZY]);
    assert.equal((await legs(OLD))[0].status, 'lost');
  });
});
