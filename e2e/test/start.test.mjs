// What a start does with the legs it finds stored, replayed through the release Worker in
// workerd and read through the public routes.
//
//   400010 BAW10   Heathrow to Edinburgh. The Worker restarts 43 minutes into the flight, and the
//                  aircraft is next heard on the ground at Edinburgh. Its leg's row was written at
//                  the take-off, and its track was stored up to a few minutes before the restart:
//                  the leg ends at the last stored point of its track, not at its first fix. On
//                  27 December 2026 G-JZHS's leg to Leeds ended at its first fix this way, a
//                  flight of 0 minutes.
//   400020 EXS20   Two rows put in the stopped database as an older build left them: a leg lost
//                  at 6,000 ft 35 km from Birmingham, and the next leg, from Birmingham, an hour
//                  later. The start lands the first at Birmingham, inferred from where the
//                  aircraft next left. The build that is live starts on the database after that.
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, describe, it } from 'node:test';
import { DatabaseSync } from 'node:sqlite';
import { AIRPORTS, MIN, aircraft, distanceKm, flight, replies, taxi } from '../lib/feed.mjs';
import { Backend } from '../lib/workerd.mjs';

const T0 = Date.UTC(2026, 10, 10, 9, 0, 0);
const { EGLL, EGBB } = AIRPORTS;
const EGPH = [55.95, -3.3725];
const FLIES = '400010';
const LOST = '400020';
const [OFF, STOP, ON] = [3, 45, 60];
const fleet = [aircraft({
  hex: FLIES, callsign: 'BAW10', reg: 'G-AAAB', type: 'A320',
  phases: [[0, OFF - 1, taxi(EGLL, 0)], [OFF, STOP, flight(EGLL, EGPH, OFF, ON - 2, 30000)], [ON, ON + 2, taxi(EGPH, ON)]],
})];

const dir = mkdtempSync(path.join(tmpdir(), 'skytrace-e2e-start-'));
const vars = { SKYTRACE_REPLAY: '1', SKYTRACE_REPLAY_START_MS: String(T0 - 5000), PERMITTED_FEEDS: 'adsb.fi,opensky' };
const backend = new Backend({ bundle: 'replay', dir, vars });
const live = new Backend({ bundle: 'live', dir, vars });
const at = (m) => T0 + m * MIN + 600;
const legs = async (b, hex) => (await b.get(`/v1/aircraft/${hex}/flights`)).flights;
const started = (b) => b.log.join('').split('\n').filter((line) => line.includes('restored_flights')).map((line) => JSON.parse(line.slice(line.indexOf('{'))));

async function run(from, to) {
  for (let m = from; m <= to; m++) {
    const nowMs = T0 + m * MIN + 1000;
    await backend.tick(nowMs, replies(fleet.map((a) => a.at(m)).filter(Boolean), nowMs));
  }
}

describe('what a start does with the stored legs', () => {
  after(async () => {
    await backend.stop();
    await live.stop();
    if (process.exitCode) console.log(backend.log.join(''), live.log.join(''));
    rmSync(dir, { recursive: true, force: true });
  });

  it('a leg in the air at a restart ends where its stored track ends, not at its first fix', async () => {
    await backend.start();
    await run(0, STOP);
    const [before] = await legs(backend, FLIES);
    assert.deepEqual([before.status, before.last_seen_ms], ['airborne', at(STOP)]);
    await backend.stop();
    // The row of the leg is as old as its take-off, and the track is stored to minute 30 or later.
    const db = new DatabaseSync(backend.databaseFile(), { readOnly: true });
    const row = db.prepare('SELECT last_ms, status FROM flights WHERE icao = ?').get(parseInt(FLIES, 16));
    const stored = db.prepare('SELECT max(ended_ms) AS to_ms FROM segments WHERE icao = ?').get(parseInt(FLIES, 16)).to_ms;
    db.close();
    assert.deepEqual([row.status, row.last_ms], [0, at(OFF)]);
    assert.ok(stored >= at(28) && stored <= at(STOP), `the track is stored to minute ${(stored - T0) / MIN}`);

    await backend.start();
    assert.doesNotMatch(backend.log.join(''), /restore_error|last_heard_error|land_where_left_error/);
    assert.equal(started(backend).at(-1).flights_caught_up, 1);
    const [put_back] = await legs(backend, FLIES);
    assert.deepEqual([put_back.status, put_back.last_seen_ms], ['airborne', stored]);
    // Not heard in the air again: silent to minute 59, then on the ground at Edinburgh.
    await run(STOP + 1, ON + 2);
    const all = await legs(backend, FLIES);
    assert.equal(all.length, 1);
    const [leg] = all;
    assert.deepEqual(
      [leg.status, leg.landing, leg.landed_ms, leg.origin.icao, leg.destination.icao, leg.takeoff_ms, leg.last_seen_ms],
      ['landed', 'found', null, 'EGLL', 'EGPH', at(OFF), stored],
    );
    assert.ok(leg.last_seen_ms - leg.takeoff_ms >= 25 * MIN, 'a flight of 0 minutes');
    assert.ok(Math.abs(leg.distance_km - distanceKm(EGLL, EGPH)) <= 12, `${leg.distance_km} km`);
    const track = await backend.get(`/v1/flights/${leg.id}`);
    assert.ok(track.points.length >= 5, `${track.points.length} points`);
  });

  it('a stored lost leg that came down by the airport its aircraft next left is landed there', async () => {
    await backend.stop();
    const icao = parseInt(LOST, 16);
    const lostAt = T0 - 150 * MIN;
    const next = T0 - 90 * MIN;
    const db = new DatabaseSync(backend.databaseFile());
    const put = db.prepare(`INSERT INTO flights (icao, started_ms, callsign, reg, type_code, takeoff_ms, landed_ms, status, origin, dest,
      max_alt_ft, dist_km, last_ms, last_lat, last_lon, last_alt_ft, touch_and_goes) VALUES (?, ?, ?, 'G-JZHX', 'B738', ?, ?, ?, ?, ?, 36000, ?, ?, ?, ?, ?, 0)`);
    put.run(icao, lostAt - 60 * MIN, 'EXS20', null, null, 2, null, null, 900, lostAt, EGBB[0] + 0.3, EGBB[1], 6000);
    put.run(icao, next, 'EXS21', null, next + 40 * MIN, 1, 'EGBB', 'EGKK', 180, next + 40 * MIN, 51.1481, -0.1903, 0);
    db.close();

    await backend.start();
    assert.doesNotMatch(backend.log.join(''), /restore_error|last_heard_error|land_where_left_error/);
    assert.equal(started(backend).at(-1).flights_landed_where_left, 1);
    const [left, lost] = await legs(backend, LOST);
    assert.deepEqual([left.status, left.origin.icao, left.destination.icao], ['landed', 'EGBB', 'EGKK']);
    assert.deepEqual(
      [lost.status, lost.destination.icao, lost.landing, lost.landing_basis, lost.landing_observed, lost.landed_ms, lost.last_seen_ms],
      ['landed', 'EGBB', 'inferred', 'departure', false, null, lostAt],
    );
    // It is an arrival of Birmingham's board, counted as its row says, and stands nobody there: the aircraft left.
    const at_egbb = await backend.get('/v1/airports/EGBB/board');
    assert.deepEqual([at_egbb.arrivals.map((l) => l.id), at_egbb.counts.arrivals, at_egbb.counts.arrivals_found, at_egbb.counts.arrivals_inferred, at_egbb.counts.ground_inferred], [[lost.id], 1, 0, 1, 0]);
    // A second start finds nothing left to do.
    await backend.stop();
    await backend.start();
    assert.equal(started(backend).at(-1).flights_landed_where_left, 0);
    assert.deepEqual((await legs(backend, LOST)).map((l) => [l.status, l.landing]), [['landed', 'observed'], ['landed', 'inferred']]);
    await backend.stop();
  });

  it('the build that is live starts on that database and serves it, and this build finds it as it left it', async () => {
    await live.start();
    assert.equal((await live.get('/health')).ok, true);
    assert.doesNotMatch(live.log.join(''), /restore_error/);
    // The leg this build ended at its track's last point, and the one that left Birmingham.
    const [flown] = await legs(live, FLIES);
    assert.deepEqual([flown.status, flown.destination.icao], ['landed', 'EGPH']);
    const served = await legs(live, LOST);
    assert.deepEqual(served[0].origin.icao, 'EGBB');
    // A live build that knows inferred landings serves the leg as this build left it. One from before them leaves it out.
    assert.deepEqual(served.slice(1).map((l) => [l.status, l.destination.icao, l.landing, l.landing_basis]), served.length > 1 ? [['landed', 'EGBB', 'inferred', 'departure']] : []);
    await live.stop();
    await backend.start();
    assert.deepEqual((await legs(backend, LOST)).map((l) => [l.status, l.landing, l.landing_basis]), [['landed', 'observed', null], ['landed', 'inferred', 'departure']]);
  });
});
