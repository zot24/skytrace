// The Worker is down for 15 minutes while aircraft fly, land and take off. What it says about
// them afterwards is what README's "Known limits" promise, and no more wrong than that.
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { AIRPORTS, MIN, aircraft, distanceKm, flight, park, replies, taxi } from '../lib/feed.mjs';
import { Backend } from '../lib/workerd.mjs';

const T0 = Date.UTC(2026, 10, 10, 9, 0, 0);
const { EGLL, EGKK, EGBB, EGSS } = AIRPORTS;
const EGPH = [55.95, -3.3725];
const [DOWN_FROM, UP_AT, LAST] = [10, 25, 75];
const STAND = { EGSS: [EGSS[0], EGSS[1] + 0.0198], EGBB1: [EGBB[0], EGBB[1] + 0.01], EGBB2: [EGBB[0], EGBB[1] + 0.02] };

const fleet = [
  // In the air before, during and after.
  aircraft({ hex: '400001', callsign: 'BAW1', reg: 'G-AAAA', type: 'A320', phases: [[0, 2, taxi(EGLL, 0)], [3, 40, flight(EGLL, EGPH, 3, 40, 30000)], [41, 43, taxi(EGPH, 40)]] }),
  // Lands at minute 16, unheard, and stands at Stansted when the Worker is back.
  aircraft({ hex: '400002', callsign: 'EZY2', reg: 'G-BBBB', type: 'A319', phases: [[0, 2, taxi(EGKK, 0)], [3, 16, flight(EGKK, EGSS, 3, 16, 8000)], [17, 19, taxi(EGSS, 16)], [20, 45, park(STAND.EGSS)]] }),
  // Parked and heard throughout.
  aircraft({ hex: '400003', callsign: 'RYR3', reg: 'EI-CCC', type: 'B738', phases: [[0, 45, park(STAND.EGBB1)]] }),
  // Parked before, takes off at minute 16, unheard.
  aircraft({ hex: '400004', callsign: 'DLH4', reg: 'D-DDDD', type: 'A320', phases: [[0, 13, park(STAND.EGBB2)], [14, 15, taxi(STAND.EGBB2, 14)], [16, 38, flight(EGBB, EGKK, 16, 38, 12000)], [39, 41, taxi(EGKK, 38)]] }),
];

const dir = mkdtempSync(path.join(tmpdir(), 'skytrace-e2e-down-'));
const backend = new Backend({ bundle: 'replay', dir, vars: { SKYTRACE_REPLAY: '1', SKYTRACE_REPLAY_START_MS: String(T0 - 5000), PERMITTED_FEEDS: 'adsb.fi,opensky' } });
const at = (m) => T0 + m * MIN + 600;
const legs = async (icao) => (await backend.get(`/v1/aircraft/${icao}/flights`)).flights;
const near = (actual, expected, slack, what) => assert.ok(Math.abs(actual - expected) <= slack, `${what}: ${actual}, expected ${expected} ± ${slack}`);

async function run(from, to) {
  for (let m = from; m <= to; m++) {
    const nowMs = T0 + m * MIN + 1000;
    await backend.tick(nowMs, replies(fleet.map((a) => a.at(m)).filter(Boolean), nowMs));
  }
}

describe('fifteen minutes down', () => {
  before(async () => {
    await backend.start();
    await run(0, DOWN_FROM);
    await backend.stop();
    await backend.start();
    await run(UP_AT, LAST);
  });
  after(async () => {
    await backend.stop();
    rmSync(dir, { recursive: true, force: true });
  });

  it('goes on with the leg of an aircraft still flying', async () => {
    const all = await legs('400001');
    assert.equal(all.length, 1);
    const [leg] = all;
    assert.deepEqual(
      { id: leg.id, status: leg.status, takeoff_ms: leg.takeoff_ms, landed_ms: leg.landed_ms, origin: leg.origin.icao, destination: leg.destination.icao },
      { id: `400001-${at(2)}`, status: 'landed', takeoff_ms: at(3), landed_ms: at(40), origin: 'EGLL', destination: 'EGPH' },
    );
    near(leg.distance_km, distanceKm(EGLL, EGPH), 8, 'distance, with the silence as a straight line');
  });

  it('ends the leg of an aircraft that landed unheard where it is found, and counts the way once', async () => {
    const all = await legs('400002');
    assert.equal(all.length, 1);
    const [leg] = all;
    assert.deepEqual(
      { status: leg.status, landing_observed: leg.landing_observed, landed_ms: leg.landed_ms, origin: leg.origin.icao, destination: leg.destination.icao, last_seen_ms: leg.last_seen_ms },
      { status: 'landed', landing_observed: false, landed_ms: null, origin: 'EGKK', destination: 'EGSS', last_seen_ms: at(3) },
    );
    near(leg.distance_km, distanceKm(EGKK, STAND.EGSS), 8, 'distance');
    const board = await backend.get('/v1/airports/STN/board');
    assert.deepEqual(board.arrivals.map((l) => l.id), [leg.id]);
    assert.deepEqual(board.ground.map((g) => [g.icao, g.state, g.flight?.id]), [['400002', 'parked', leg.id]]);
    // Silent for half an hour by now, it is still found by its address, with the row an area lists it with.
    const looked = await backend.get('/v2/hex/400002');
    assert.deepEqual(looked.ac.map((r) => [r.hex, r.alt_baro, r.lat, r.lastPosition.lat, r.parked_since, r.parked_at?.icao]), [['400002', 'ground', undefined, STAND.EGSS[0], at(UP_AT), 'EGSS']]);
  });

  it('keeps the stay of an aircraft parked throughout', async () => {
    const one = await backend.get('/v1/aircraft/400003');
    assert.deepEqual(one.stays.map((s) => [s.started_ms, s.ended_ms, s.reg]), [[at(0), null, 'EI-CCC']]);
    assert.equal((await legs('400003')).length, 0);
  });

  it('closes the stay of an aircraft that left unheard, and opens its leg where it is first heard', async () => {
    const one = await backend.get('/v1/aircraft/400004');
    assert.deepEqual(one.stays.map((s) => [s.started_ms, s.ended_ms]), [[at(0), at(UP_AT)]]);
    const [leg] = await legs('400004');
    // 78 km out of Birmingham when first heard: over the 50 km within which the stand it left names the origin.
    assert.deepEqual(
      { id: leg.id, status: leg.status, takeoff_observed: leg.takeoff_observed, origin: leg.origin, landed_ms: leg.landed_ms, destination: leg.destination.icao },
      { id: `400004-${at(UP_AT)}`, status: 'landed', takeoff_observed: false, origin: null, landed_ms: at(38), destination: 'EGKK' },
    );
  });

  it('counts three legs today', async () => {
    assert.deepEqual((await backend.get('/v1/stats')).flights, { today: 3, day_start_ms: Date.UTC(2026, 10, 10), airborne: 0 });
  });
});
