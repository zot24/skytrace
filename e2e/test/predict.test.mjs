// A flight number flown once is predicted the next day, and every landing is scored against
// what was predicted, replayed through the release Worker in workerd and read through the
// public routes only.
//
//   406b2c EZY81RP  Gatwick to Birmingham on day 1 and day 2: predicted on day 2 from day 1
//   4ca6fb EZY81RP  the same number on day 3, flown by another aircraft: predicted from the two before
//   400a02 AWC15W   Gatwick to Stansted on day 3, never seen before: VRS standing data publishes that route
//
// The Worker restarts between day 2 and day 3, so what it learned and what it scored come
// back from SQLite.
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { AIRPORTS, MIN, aircraft, distanceKm, flight, replies, taxi } from '../lib/feed.mjs';
import { inspect } from '../lib/olddb.mjs';
import { fixture, sameShape } from '../lib/shape.mjs';
import { Backend } from '../lib/workerd.mjs';

const T0 = Date.UTC(2026, 10, 10, 8, 0, 0); // a Tuesday
const DAY = 24 * 60;
const { EGKK, EGBB, EGSS } = AIRPORTS;
const FIRST = '406b2c';
const THIRD = '4ca6fb';
const AWC = '400a02';
const OFF = 3;
const ON = 23;

/** One flight of `ON - OFF` minutes that takes off at minute `OFF` of day `d`, with the taxiing either side. */
const trip = (d, hex, callsign, reg, to) => aircraft({
  hex, callsign, reg, type: 'A320',
  phases: [[d * DAY, d * DAY + OFF - 1, taxi(EGKK, d * DAY)], [d * DAY + OFF, d * DAY + ON, flight(EGKK, to, d * DAY + OFF, d * DAY + ON, 12000)], [d * DAY + ON + 1, d * DAY + ON + 3, taxi(to, d * DAY + ON)]],
});

const fleet = [
  trip(0, FIRST, 'EZY81RP', 'G-EZTD', EGBB),
  trip(1, FIRST, 'EZY81RP', 'G-EZTD', EGBB),
  trip(2, THIRD, 'EZY81RP', 'G-EZWA', EGBB),
  trip(2, AWC, 'AWC15W', 'G-TTNA', EGSS),
];

const dir = mkdtempSync(path.join(tmpdir(), 'skytrace-e2e-predict-'));
const backend = new Backend({ bundle: 'replay', dir, vars: { SKYTRACE_REPLAY: '1', SKYTRACE_REPLAY_START_MS: String(T0 - 5000), PERMITTED_FEEDS: 'adsb.fi,opensky' } });
const written = { rows: 0, routes: 0, ticks: 0 };

/** Runs one tick a minute from `from` to `to`, both included, each with that minute's replies. */
async function run(from, to) {
  for (let minute = from; minute <= to; minute++) {
    const states = fleet.map((a) => a.at(minute)).filter(Boolean);
    const nowMs = T0 + minute * MIN + 1000;
    const log = await backend.tick(nowMs, replies(states, nowMs));
    written.rows += log.rows_written;
    written.routes += log.route_writes;
    written.ticks += 1;
  }
}

const at = (m) => T0 + m * MIN + 600; // the adsb.fi fix of minute m
const legs = async (icao) => (await backend.get(`/v1/aircraft/${icao}/flights`)).flights;
/** `/v1/stats/predictions` in short: the week's counts, each source's buckets as `[bucket, flights, right]`, and each day as `[unpredicted, flights]`, oldest first. */
async function scores() {
  const s = await backend.get('/v1/stats/predictions');
  const buckets = (source) => s.week.sources.find((x) => x.source === source).buckets.map((b) => [b.bucket, b.first.flights, b.first.right]);
  return {
    unpredicted: s.week.unpredicted,
    first: [s.week.first.flights, s.week.first.right],
    half_hour: [s.week.half_hour.flights, s.week.half_hour.right],
    learned: buckets('learned'),
    standing: buckets('standing'),
    days: s.days.map((d) => [d.unpredicted, d.first.flights]).reverse(),
    misses: s.misses.length,
  };
}
const near = (actual, expected, slack, what) => assert.ok(Math.abs(actual - expected) <= slack, `${what}: ${actual}, expected ${expected} ± ${slack}`);

describe('a flight number flown once is predicted the next time, and each landing is scored', () => {
  before(() => backend.start());
  after(async () => {
    await backend.stop();
    if (process.exitCode) console.log(backend.log.join(''));
    rmSync(dir, { recursive: true, force: true });
    console.log(`predict: ${written.ticks} ticks wrote ${written.rows} rows, ${written.routes} of them learned routes (one for each leg that landed with both airports)`);
  });

  it('says nothing on the first day, and learns the route when the leg lands', async () => {
    await run(0, 12);
    const [leg] = await legs(FIRST);
    assert.deepEqual([leg.status, leg.origin.icao, leg.destination, leg.predicted], ['airborne', 'EGKK', null, null]);
    assert.equal((await backend.get('/v1/airports/BHX/board')).counts.inbound, 0);
    assert.equal((await backend.get('/v1/routes/EZY81RP')).count, 0);
    await run(13, ON + 3);
    assert.equal(written.routes, 1);
    const routes = await backend.get('/v1/routes/EZY81RP');
    assert.deepEqual(
      routes.routes.map((r) => [r.callsign, r.origin.icao, r.destination.icao, r.observations, r.predicts, r.last_seen_ms, r.days_utc]),
      [['EZY81RP', 'EGKK', 'EGBB', 1, true, T0 + OFF * MIN, [2]]],
    );
    assert.deepEqual(routes.standing, [], 'VRS publishes nothing for this callsign');
  });

  it('predicts Birmingham on the second day, from the one flight before', async () => {
    // Nobody predicted the first day's flight: it counts as a flight with no prediction.
    const scored = await backend.get('/v1/stats/predictions');
    assert.deepEqual([scored.today.unpredicted, scored.today.first.flights], [1, 0]);
    await run(DAY, DAY + 12);
    const p = (await legs(FIRST))[0].predicted;
    // One flight is not certainty: (1 + 1) / (1 + 2), and too few for a percentage.
    assert.deepEqual([p.destination.icao, p.source, p.confidence, p.observations, p.few_observations], ['EGBB', 'learned', 0.67, 1, true]);
    await run(DAY + 13, DAY + ON + 3);
    assert.equal(written.routes, 2);
    const [route] = (await backend.get('/v1/routes/EZY81RP')).routes;
    assert.deepEqual([route.observations, route.predicts, route.share, route.days_utc], [2, true, 1, [2, 3]]);
    // 08:03 UTC, and 20 minutes from the first fix in the air to the first on the ground.
    assert.deepEqual([route.typical_departure_utc_min, route.typical_duration_s], [8 * 60 + OFF, (ON - OFF) * 60]);
    near(route.distance_km, distanceKm(EGKK, EGBB), 1, 'the route\'s length');
  });

  it('keeps what it learned over a restart', async () => {
    const before = await scores();
    await backend.stop();
    const table = inspect(backend.databaseFile(), 'routes');
    assert.equal(table.rows, 1, 'one row for the route, written twice');
    assert.deepEqual(table.columns, ['callsign', 'origin', 'dest', 'seen', 'weight', 'last_ms', 'prev_ms', 'dur_s', 'dur_n', 'dep_min', 'days', 'departures']);
    await backend.start();
    // And what it scored: the first day's flight with no prediction, the second day's right.
    assert.deepEqual(await scores(), before);
    assert.deepEqual(before, { unpredicted: 1, first: [1, 1], half_hour: [0, 0], learned: [['once', 1, 1]], standing: [], days: [[1, 0], [0, 1]], misses: 0 });
    const routes = await backend.get('/v1/routes/EZY81RP');
    sameShape(routes, fixture('v1_routes'), 'routes');
    assert.deepEqual(routes.routes.map((r) => [r.destination.icao, r.observations, r.predicts]), [['EGBB', 2, true]]);
    const map = await backend.get('/v1/airports/LGW/routes');
    sameShape(map, fixture('v1_airport_routes'), 'airport routes');
    assert.deepEqual([map.count, map.observations], [1, 2]);
    assert.deepEqual(map.routes.map((r) => [r.destination.icao, r.observations, r.callsigns]), [['EGBB', 2, 1]]);
  });

  let third;
  it('predicts Birmingham on the third day, from the first fix in the air, under another aircraft', async () => {
    await run(2 * DAY, 2 * DAY + OFF);
    const [first] = await legs(THIRD);
    assert.deepEqual([first.status, first.destination, first.predicted?.destination.icao], ['airborne', null, 'EGBB']);

    await run(2 * DAY + OFF + 1, 2 * DAY + 12);
    const reply = await backend.get(`/v1/aircraft/${THIRD}/flights`);
    sameShape(reply, fixture('v1_flights_predicted'), 'flights');
    [third] = reply.flights;
    // The observed destination stays empty. The prediction is a field of its own.
    assert.equal(third.destination, null);
    assert.deepEqual(
      { to: third.predicted.destination, source: third.predicted.source, confidence: third.predicted.confidence, observations: third.predicted.observations },
      { to: { icao: 'EGBB', iata: 'BHX', lat: EGBB[0], lon: EGBB[1] }, source: 'learned', confidence: 0.75, observations: 2 },
    );
    // 10 of the 21 steps are flown, so 11 of 21 parts of the way are left.
    near(third.predicted.distance_remaining_km, (distanceKm(EGKK, EGBB) * 11) / 21, 3, 'distance remaining');
    // It lands at minute 23. The scripted aircraft keeps its speed to the runway, so the estimate
    // is late by the allowance for the descent and the approach: 8 minutes, and 1 more for
    // each 8,000 ft.
    const late = (third.predicted.eta_ms - at(2 * DAY + ON)) / MIN;
    assert.ok(late >= 0 && late <= 10, `the ETA is ${late.toFixed(1)} min after the landing`);
    assert.equal(third.predicted.eta_ms % MIN, 0, 'to the minute');
  });

  it('shows the prediction on the aircraft\'s row and on both airports\' boards', async () => {
    const list = await backend.get('/v1/aircraft?bbox=-3,50.5,3,55');
    sameShape(list, fixture('v1_aircraft_predicted'), 'aircraft');
    const row = list.aircraft.find((a) => a.icao === THIRD);
    assert.deepEqual(row.predicted, third.predicted);
    assert.deepEqual((await backend.get(`/v1/aircraft/${THIRD}`)).live.predicted, third.predicted);

    const bhx = await backend.get('/v1/airports/BHX/board');
    sameShape(bhx, fixture('v1_board_inbound'), 'board');
    assert.deepEqual(bhx.counts, { arrivals: 0, arrivals_found: 0, arrivals_inferred: 0, inbound: 1, departures: 0, ground: 0, ground_inferred: 0 });
    assert.deepEqual(bhx.inbound, [third], 'inbound, with its ETA and confidence, and not among the arrivals');
    const arrivals = await backend.get('/v1/airports/BHX/board?kind=arrivals');
    assert.deepEqual([arrivals.arrivals.length, arrivals.inbound.length, 'departures' in arrivals], [0, 1, false]);
    const lgw = await backend.get('/v1/airports/LGW/board?kind=departures');
    assert.deepEqual(lgw.departures.map((l) => [l.icao, l.predicted?.destination.icao, l.predicted?.source]).sort(), [[AWC, 'EGSS', 'standing'], [THIRD, 'EGBB', 'learned']]);
  });

  it('predicts a published route for a flight it never saw, and claims no confidence for it', async () => {
    const [leg] = await legs(AWC);
    assert.deepEqual(
      { to: leg.predicted.destination.icao, source: leg.predicted.source, confidence: leg.predicted.confidence, observations: leg.predicted.observations, destination: leg.destination },
      { to: 'EGSS', source: 'standing', confidence: null, observations: 0, destination: null },
    );
    const stn = await backend.get('/v1/airports/STN/board?kind=arrivals');
    assert.deepEqual(stn.inbound.map((l) => l.icao), [AWC]);
    const routes = await backend.get('/v1/routes/AWC15W');
    assert.deepEqual(routes.standing.map((r) => [r.callsign, r.origin.icao, r.destination.icao]), [['AWC15W', 'EGKK', 'EGSS']]);
    assert.match(routes.standing_as_of, /^20\d\d-\d\d-\d\d$/);
    const stats = await backend.get('/v1/stats');
    assert.deepEqual(stats.predictions.airborne, { learned: 1, standing: 1, none: 0 });
  });

  it('moves the leg from inbound to arrivals when it lands, and counts the prediction as right', async () => {
    await run(2 * DAY + 13, 2 * DAY + ON + 3);
    const [leg] = await legs(THIRD);
    assert.deepEqual([leg.status, leg.destination.icao, leg.predicted, leg.landed_ms], ['landed', 'EGBB', null, at(2 * DAY + ON)]);
    const bhx = await backend.get('/v1/airports/BHX/board');
    assert.deepEqual(bhx.counts, { arrivals: 1, arrivals_found: 0, arrivals_inferred: 0, inbound: 0, departures: 0, ground: 1, ground_inferred: 0 });
    assert.deepEqual(bhx.arrivals.map((l) => l.id), [leg.id]);
    const live = await backend.get('/v1/aircraft?bbox=-3,50.5,3,55');
    assert.ok(live.aircraft.every((a) => !('predicted' in a)), 'nothing is predicted for an aircraft on the ground');

    const stats = await backend.get('/v1/stats');
    sameShape(stats, fixture('v1_stats'), 'stats');
    const { accuracy, ...predictions } = stats.predictions;
    assert.deepEqual(predictions, {
      routes: 2,
      airborne: { learned: 0, standing: 0, none: 0 },
      since_start: { learned: { right: 1, wrong: 0, dropped: 0 }, standing: { right: 1, wrong: 0, dropped: 0 } },
    });
    // Three predicted flights were heard to land, all where their first prediction said: two
    // from what the number flew before, one from its published route. Each is 20 minutes
    // long, so none has a prediction of half an hour before. The tallies of the first two
    // days were read back from SQLite at the restart.
    const scored = await backend.get('/v1/stats/predictions');
    sameShape(scored, fixture('v1_stats_predictions'), 'prediction statistics');
    assert.deepEqual(await scores(), {
      unpredicted: 1, first: [3, 3], half_hour: [0, 0], learned: [['once', 1, 1], ['0.7', 1, 1]], standing: [['unseen', 1, 1]], days: [[0, 2], [0, 1], [1, 0]].reverse(), misses: 0,
    });
    assert.deepEqual([accuracy.unpredicted, accuracy.first.flights, accuracy.first.right, accuracy.first.share], [1, 3, 3, 1]);
    assert.deepEqual(accuracy.first, scored.week.first);
    assert.ok(scored.week.first.eta.flights >= 2, 'the learned route gives an arrival time from the take-off on');
    const [route] = (await backend.get('/v1/routes/EZY81RP')).routes;
    assert.deepEqual([route.observations, route.days_utc], [3, [2, 3, 4]]);
    // One row for each of the four legs that landed, and no other write for the routes.
    assert.equal(written.routes, 4);
  });
});
