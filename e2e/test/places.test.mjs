// A helicopter's hop between two places that are no airport, through the release Worker in
// workerd, and then the build that is live today on the same database, and back.
//
//   407fdd HLE27  an EC135 from London Heliport at Battersea to the roof of the Royal London
//                 Hospital, heard on the ground at both ends, and left standing there.
//
// This build stores the leg with the idents of the heliport and the helipad, which the live
// build has in no table. The live build must start on that database, serve the leg with no
// origin and no destination, and leave the row as it is. This build then names both again.
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, describe, it } from 'node:test';
import { DatabaseSync } from 'node:sqlite';
import { MIN, aircraft, flight, park, replies } from '../lib/feed.mjs';
import { fixture, sameShape } from '../lib/shape.mjs';
import { Backend } from '../lib/workerd.mjs';

const T0 = Date.UTC(2026, 10, 10, 8, 0, 0);
const BATTERSEA = [51.4699, -0.1795];
const ROYAL_LONDON = [51.51791, -0.05835];
const HEX = '407fdd';
// An airliner's transponder on the same roof, which nothing should name.
const LINER = '406b2c';
const fleet = [aircraft({
  hex: HEX, callsign: 'HLE27', reg: 'G-LAAB', type: 'EC35', category: 'A7',
  phases: [[0, 2, park(BATTERSEA)], [3, 7, flight(BATTERSEA, ROYAL_LONDON, 3, 7, 1000)], [8, 14, park(ROYAL_LONDON)]],
}), aircraft({
  hex: LINER, callsign: 'EXS9AB', reg: 'G-JZHX', type: 'B738',
  phases: [[0, 14, park([ROYAL_LONDON[0] + 0.0005, ROYAL_LONDON[1]])]],
})];

const dir = mkdtempSync(path.join(tmpdir(), 'skytrace-e2e-places-'));
const vars = { SKYTRACE_REPLAY: '1', SKYTRACE_REPLAY_START_MS: String(T0 - 5000), PERMITTED_FEEDS: 'adsb.fi,opensky' };
const live = new Backend({ bundle: 'live', dir, vars });
const current = new Backend({ bundle: 'replay', dir, vars });

async function run(backend, from, to) {
  for (let minute = from; minute <= to; minute++) {
    const states = fleet.map((a) => a.at(minute)).filter(Boolean);
    const nowMs = T0 + minute * MIN + 1000;
    await backend.tick(nowMs, replies(states, nowMs));
  }
}

function sql(backend, query) {
  const db = new DatabaseSync(backend.databaseFile(), { readOnly: true });
  try {
    return db.prepare(query).all().map((r) => Object.values(r));
  } finally {
    db.close();
  }
}
const LEG = `SELECT status, origin, dest FROM flights WHERE icao = ${parseInt(HEX, 16)}`;
const legs = async (backend) => (await backend.get(`/v1/aircraft/${HEX}/flights`)).flights;
const pad = { icao: 'GB-0343', iata: null, lat: 51.5179, lon: -0.0583, name: 'The Royal London Hospital Helipad', kind: 'heliport' };

describe('a helicopter between a heliport and a hospital roof, and the live build on its rows', () => {
  after(async () => {
    await live.stop();
    await current.stop();
    if (process.exitCode) console.log(live.log.join(''), current.log.join(''));
    rmSync(dir, { recursive: true, force: true });
  });

  it('the leg begins at the heliport and ends at the helipad, by name', async () => {
    await current.start();
    await run(current, 0, 30);
    const [leg, ...more] = await legs(current);
    assert.deepEqual(more, []);
    sameShape({ flights: [leg] }, { flights: fixture('v1_flights_heliport').flights }, 'a leg between two heliports');
    assert.deepEqual([leg.status, leg.landing, leg.takeoff_observed, leg.landing_observed], ['landed', 'observed', true, true]);
    assert.deepEqual(leg.origin, { icao: 'EGLW', iata: null, lat: 51.4699, lon: -0.1795, name: 'London Heliport', kind: 'heliport' });
    assert.deepEqual(leg.destination, pad);
  });

  it('parked on the roof it is at the helipad in every parked row, and the airliner beside it is nowhere', async () => {
    const stays = (await current.get('/v1/stationary?bbox=-0.2,51.4,0.1,51.6')).stays;
    assert.deepEqual(stays.map((s) => [s.icao, s.ground, s.place ?? null]), [[LINER, true, null], [HEX, true, pad]]);
    const point = await current.get(`/v2/point/${ROYAL_LONDON[0]}/${ROYAL_LONDON[1]}/3`);
    assert.deepEqual(point.ac.map((r) => [r.hex, r.parked_at ?? null]).sort(), [[LINER, null], [HEX, pad]]);
    sameShape({ ac: point.ac.filter((r) => r.hex === HEX) }, { ac: fixture('v2_point_heliport').ac }, 'a helicopter parked at a helipad');
    const found = await current.get('/v1/search?q=HLE27');
    assert.deepEqual(found.results.map((r) => [r.state, r.place]), [['parked', pad]]);
    // No airport is counted for it, and the helipad has no board, routes or weather.
    assert.deepEqual(point.airports, []);
    for (const what of ['board', 'routes', 'weather']) {
      const refused = await current.get(`/v1/airports/GB-0343/${what}`, 404);
      assert.match(refused.error, /^GB-0343 is The Royal London Hospital Helipad, a heliport: /);
    }
    await current.stop();
    assert.deepEqual(sql(current, LEG), [[1, 'EGLW', 'GB-0343']]);
  });

  it('the live build starts on that database, serves the leg without the places it does not know, and leaves the row', async () => {
    await live.start();
    assert.equal((await live.get('/health')).ok, true);
    const [leg, ...more] = await legs(live);
    assert.deepEqual([more, leg.status, leg.origin, leg.destination], [[], 'landed', null, null]);
    await run(live, 31, 40);
    await live.stop();
    assert.doesNotMatch(live.log.join(''), /restore_error/);
    assert.deepEqual(sql(live, LEG), [[1, 'EGLW', 'GB-0343']]);
  });

  it('this build names both ends again', async () => {
    await current.start();
    assert.doesNotMatch(current.log.join(''), /restore_error/);
    const [leg] = await legs(current);
    assert.deepEqual([leg.origin.name, leg.destination], ['London Heliport', pad]);
    await current.stop();
  });
});
