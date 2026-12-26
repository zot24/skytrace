// A flight that leaves coverage at cruise is listed at an estimated position, replayed through the
// release Worker in workerd and read through the public routes only.
//
//   400773 BAW117  Heathrow to Kennedy, which VRS standing data publishes. Heard until minute 80,
//                  438 km west of Kerry at 38,000 ft, silent for 2 hours, then heard again. Ten
//                  minutes on it would be 522 km from every airport, where no feed hears.
//   a12ac8 UAL1053 to Newark, which VRS publishes too, from where it was heard over Georgia on
//                  26 December 2026. No reply holds it from minute 17 to 31, and no call is
//                  aimed near it: inside coverage, and only not polled. It is never estimated.
//
// An estimate is a row of `estimated` and nothing else: no track point, no leg change, no row written.
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { AIRPORTS, MIN, aircraft, distanceKm, flight, replies, taxi } from '../lib/feed.mjs';
import { fixture, sameShape } from '../lib/shape.mjs';
import { Backend } from '../lib/workerd.mjs';

const T0 = Date.UTC(2026, 10, 10, 8, 0, 0);
const HEX = '400773';
const KJFK = [40.6394, -73.7793];
const { EGLL } = AIRPORTS;
const OFF = 3;
const ON = OFF + 420;
const SILENT_FROM = 80;
const UAL = 'a12ac8';
const KEWR = [40.6925, -74.1687];
const UNPOLLED = [17, 31];
const hop = flight([31.89471, -81.81429], KEWR, 3, 73, 37000);
const HEARD_AGAIN = 200;
const crossing = flight(EGLL, KJFK, OFF, ON, 38000);
const fleet = [aircraft({
  hex: HEX, callsign: 'BAW117', reg: 'G-VIIV', type: 'B772', category: 'A5',
  phases: [[0, OFF - 1, taxi(EGLL, 0)], [OFF, SILENT_FROM, crossing], [HEARD_AGAIN, HEARD_AGAIN + 3, crossing]],
}), aircraft({
  hex: UAL, callsign: 'UAL1053', reg: 'N17428', type: 'B39M',
  phases: [[3, UNPOLLED[0] - 1, hop], [UNPOLLED[1] + 1, 73, hop], [74, 75, taxi(KEWR, 73)]],
})];

const dir = mkdtempSync(path.join(tmpdir(), 'skytrace-e2e-coast-'));
const backend = new Backend({ bundle: 'replay', dir, vars: { SKYTRACE_REPLAY: '1', SKYTRACE_REPLAY_START_MS: String(T0 - 5000), PERMITTED_FEEDS: 'adsb.fi,opensky' } });
let nowMs = T0;
/** Where each circle call of the ticks run so far was aimed, by minute. */
const aimed = new Map();

/** Runs one tick a minute from `from` to `to`, both included. Returns the rows the ticks wrote. */
async function run(from, to) {
  let rows = 0;
  for (let minute = from; minute <= to; minute++) {
    const states = fleet.map((a) => a.at(minute)).filter(Boolean);
    nowMs = T0 + minute * MIN + 1000;
    const tick = await backend.tick(nowMs, replies(states, nowMs));
    aimed.set(minute, Object.values(tick.polls).flatMap((p) => p.centres ?? []));
    rows += tick.rows_written;
  }
  return rows;
}

const lastFix = T0 + SILENT_FROM * MIN + 600;
const world = () => backend.get('/v1/aircraft');
/** An estimated row without what moves on between two requests: the place, its radius and the way left. */
const steady = ({ lat, lon, err_m, distance_remaining_km, ...rest }) => rest;
const leg = async () => (await backend.get(`/v1/aircraft/${HEX}/flights`)).flights[0];

describe('a flight that goes silent at cruise is estimated, and labelled as that', () => {
  before(() => backend.start());
  after(async () => {
    await backend.stop();
    if (process.exitCode) console.log(backend.log.join(''));
    rmSync(dir, { recursive: true, force: true });
  });

  it('is not estimated inside coverage, where no call covered it for 15 minutes', async () => {
    await run(0, UNPOLLED[0] - 1);
    const before = (await backend.get(`/v1/aircraft/${UAL}/flights`)).flights[0];
    assert.deepEqual([before.status, before.predicted.destination.icao, before.last.alt_ft], ['airborne', 'KEWR', 28000]);
    const [south, north] = [hop(UNPOLLED[0] - 1).pos, hop(UNPOLLED[1] + 1).pos];
    for (let minute = UNPOLLED[0]; minute <= UNPOLLED[1]; minute++) {
      await run(minute, minute);
      // Every tick made a call, and each was aimed far from the whole of the way it flew unheard.
      const nearest = Math.min(...aimed.get(minute).flatMap((c) => [distanceKm(c, south), distanceKm(c, north)]));
      assert.ok(aimed.get(minute).length > 0 && nearest > 2000, `minute ${minute}: a call ${nearest} km away`);
      // It is an aircraft for 3 minutes of silence, then nothing: never an estimate.
      const [silent, body] = [minute - UNPOLLED[0] + 1, await world()];
      assert.deepEqual([body.count, body.estimated], [silent >= 3 ? 1 : 2, []], `silent for ${silent} minutes`);
    }
    const silent = await backend.get(`/v2/hex/${UAL}`);
    assert.deepEqual([silent.total, silent.estimated], [0, []], 'neither heard nor estimated: it is listed nowhere');
    assert.equal((await backend.get('/v1/stats')).estimated, 0);
    await run(UNPOLLED[1] + 1, UNPOLLED[1] + 2);
    assert.deepEqual([(await world()).count, (await backend.get(`/v2/hex/${UAL}`)).total], [2, 1], 'heard again');
  });

  it('is an aircraft while it is heard, and neither for the first 10 minutes of silence', async () => {
    await run(UNPOLLED[1] + 3, SILENT_FROM);
    let body = await world();
    assert.deepEqual([body.count, body.estimated], [1, []]);
    assert.equal((await leg()).predicted.destination.icao, 'KJFK');
    await run(SILENT_FROM + 1, SILENT_FROM + 9);
    body = await world();
    assert.deepEqual([body.count, body.estimated], [0, []], 'silent for 9 minutes: fixes come minutes apart inside coverage too');
  });

  it('is listed at its estimated place from 10 minutes on, with its last fix and a radius', async () => {
    await run(SILENT_FROM + 10, SILENT_FROM + 12);
    const body = await world();
    sameShape(body, fixture('v1_aircraft_estimated'), 'the world with an estimated aircraft');
    assert.deepEqual([body.count, body.aircraft.length, body.estimated.length], [0, 0, 1]);
    const [row] = body.estimated;
    assert.deepEqual([row.icao, row.callsign, row.reg, row.type, row.estimated, row.alt_ft, row.last.fix_ms, row.destination.icao], [HEX, 'BAW117', 'G-VIIV', 'B772', true, 38000, lastFix, 'KJFK']);
    // 12 minutes and a second at its last ground speed, along the great circle.
    const flown = distanceKm([row.last.lat, row.last.lon], [row.lat, row.lon]);
    const expected = row.gs_kt * 1.852 * (nowMs - lastFix) / 3_600_000;
    assert.ok(Math.abs(flown - expected) < 0.5, `${flown} km on, expected ${expected}`);
    assert.ok(row.err_m > 0.1 * flown * 1000 && row.err_m < 0.25 * flown * 1000, `radius ${row.err_m} m after ${flown} km`);
    const point = await backend.get(`/v2/point/${row.lat.toFixed(3)}/${row.lon.toFixed(3)}/50`);
    sameShape(point, fixture('v2_point_estimated'), 'a point query with an estimated aircraft');
    assert.deepEqual([point.total, point.ac, point.estimated.map((r) => r.icao)], [0, [], [HEX]]);
    assert.deepEqual((await backend.get('/v2/point/51.47/-0.45/250')).estimated, [], 'not where it was heard');
    const stats = await backend.get('/v1/stats');
    assert.deepEqual([stats.live, stats.airborne, stats.estimated], [0, 0, 1]);
    // Looked up by its address and searched for by its flight number, it is found as estimated and as nothing else.
    const hex = await backend.get(`/v2/hex/${HEX}`);
    sameShape(hex, fixture('v2_hex_estimated'), 'a lookup of an estimated aircraft');
    assert.deepEqual([hex.total, hex.ac, hex.estimated.map(steady)], [0, [], [steady(row)]]);
    const found = await backend.get('/v1/search?q=ba+117&limit=8');
    sameShape(found, fixture('v1_search_estimated'), 'a search that finds an estimated aircraft');
    assert.deepEqual(found.estimated.map(steady), [{ ...steady(row), match: 'exact', field: 'callsign', via: 'BA' }]);
    // Silent for 12 minutes, the aircraft is still held: the quiet row an older client reads, at its last fix.
    assert.deepEqual(found.results.map((r) => [r.icao, r.state, r.fix_ms]), [[HEX, 'quiet', lastFix]]);
  });

  it('goes on being estimated after the leg is lost, and writes nothing for it', async () => {
    const closing = await run(SILENT_FROM + 13, SILENT_FROM + 31);
    const lost = await leg();
    assert.deepEqual([lost.status, lost.last_seen_ms, lost.destination, lost.predicted], ['lost', lastFix, null, null]);
    const quiet = await run(SILENT_FROM + 32, SILENT_FROM + 90);
    console.log(`coast: ${closing} rows in the 19 ticks that closed the leg and its track, ${quiet} in the 59 after`);
    const [row] = (await world()).estimated;
    assert.equal(row.last.fix_ms, lastFix);
    const flown = distanceKm([row.last.lat, row.last.lon], [row.lat, row.lon]);
    assert.ok(Math.abs(flown - row.gs_kt * 1.852 * (nowMs - lastFix) / 3_600_000) < 1, `${flown} km on`);
    // The stored track ends at the last fix, the leg is as the silence left it, and no board has it.
    const { segments } = await backend.get(`/v1/aircraft/${HEX}/history?from=${T0}&to=${nowMs}`);
    assert.equal(Math.max(...segments.flatMap((s) => s.points.map((p) => p[0]))), lastFix);
    assert.deepEqual(await leg(), lost);
    // The aircraft itself is dropped by now: search still finds the flight, by callsign and by registration.
    for (const q of ['BAW117', 'g-viiv', HEX]) {
      const found = await backend.get(`/v1/search?q=${q}`);
      assert.deepEqual([found.total, found.results, found.estimated.map((r) => [r.icao, r.estimated])], [0, [], [[HEX, true]]], q);
    }
    assert.deepEqual((await backend.get(`/v2/hex/${HEX}`)).estimated.map((r) => r.icao), [HEX]);
    const board = await backend.get('/v1/airports/JFK/board');
    assert.deepEqual([board.counts.arrivals, board.counts.inbound], [0, 0]);
    // Each tick writes adsb.fi's own counters, three rows, and nothing for the aircraft.
    assert.ok(quiet <= 59 * 4, `${quiet} rows in 59 silent ticks`);
  });

  it('is an aircraft again, on the same leg, the moment it is heard', async () => {
    await run(SILENT_FROM + 91, HEARD_AGAIN - 1);
    assert.equal((await world()).estimated.length, 1);
    await run(HEARD_AGAIN, HEARD_AGAIN + 2);
    const body = await world();
    assert.deepEqual([body.count, body.estimated], [1, []]);
    const found = await backend.get('/v1/search?q=BAW117');
    assert.deepEqual([found.results.map((r) => r.state), found.estimated], [['live'], []]);
    assert.deepEqual((await backend.get(`/v2/hex/${HEX}`)).estimated, []);
    const now = await leg();
    assert.deepEqual([now.status, now.first_seen_ms, now.predicted.destination.icao], ['airborne', T0 + (OFF - 1) * MIN + 600, 'KJFK']);
  });
});
