// A touchdown that no feed hears, and a go-around, replayed through the release Worker in workerd
// and read through the public routes only.
//
//   406b2c EXS9AB  Gatwick to Birmingham. Heard until 2 minutes before touchdown, at 3,000 ft and
//                  12 km out, descending 1,500 ft a minute at 193 kt: an approach. Then never on
//                  the ground. It is landed there, marked as inferred, and stands there until it
//                  is heard climbing out 90 minutes on.
//   4008f6 BAW9GA  Heathrow towards Stansted. Heard down to 3,000 ft and 7 km out, silent for
//                  8 minutes, then heard climbing away to land at Gatwick, heard. It never lands
//                  at Stansted.
//
// An inferred aircraft is a row of `inferred` and of a board's `ground_inferred`: never a row of
// the aircraft, of `ground`, or a number in their counts.
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { AIRPORTS, MIN, aircraft, flight, replies, taxi } from '../lib/feed.mjs';
import { fixture, sameShape } from '../lib/shape.mjs';
import { Backend } from '../lib/workerd.mjs';

const T0 = Date.UTC(2026, 10, 10, 8, 0, 0);
const { EGLL, EGKK, EGBB, EGSS } = AIRPORTS;
const HEX = '406b2c';
const AROUND = '4008f6';
const OFF = 3;
const ON = 33;
const LAST = ON - 2;
const LEAVES = 120;
const fleet = [aircraft({
  hex: HEX, callsign: 'EXS9AB', reg: 'G-JZHX', type: 'B738',
  phases: [[0, OFF - 1, taxi(EGKK, 0)], [OFF, LAST, flight(EGKK, EGBB, OFF, ON, 12000)], [LEAVES, LEAVES + 6, flight(EGBB, EGSS, LEAVES, LEAVES + 30, 10000)]],
}), aircraft({
  hex: AROUND, callsign: 'BAW9GA', reg: 'G-EUUA', type: 'A320',
  phases: [[0, OFF - 1, taxi(EGLL, 0)], [OFF, 20, flight(EGLL, EGSS, OFF, 22, 8000)], [29, 46, flight(EGSS, EGKK, 27, 47, 6000)], [47, 49, taxi(EGKK, 47)]],
})];

const dir = mkdtempSync(path.join(tmpdir(), 'skytrace-e2e-inferred-'));
const vars = { SKYTRACE_REPLAY: '1', SKYTRACE_REPLAY_START_MS: String(T0 - 5000), PERMITTED_FEEDS: 'adsb.fi,opensky' };
const backend = new Backend({ bundle: 'replay', dir, vars });
let nowMs = T0;

async function run(from, to, each = async () => {}) {
  for (let minute = from; minute <= to; minute++) {
    const states = fleet.map((a) => a.at(minute)).filter(Boolean);
    nowMs = T0 + minute * MIN + 1000;
    await backend.tick(nowMs, replies(states, nowMs));
    await each(minute);
  }
}

const legs = async (hex) => (await backend.get(`/v1/aircraft/${hex}/flights`)).flights;
const world = () => backend.get('/v1/aircraft');
const board = () => backend.get('/v1/airports/EGBB/board');
const lastFix = T0 + LAST * MIN + 600;

describe('a landing nobody heard is inferred, marked, and never measured', () => {
  before(() => backend.start());
  after(async () => {
    await backend.stop();
    if (process.exitCode) console.log(backend.log.join(''));
    rmSync(dir, { recursive: true, force: true });
  });

  let landedAt = null;

  it('a go-around is one leg in the air, and an approach is no landing for the first 10 silent minutes', async () => {
    await run(0, LAST);
    await run(LAST + 1, LAST + 9, async (minute) => {
      const [leg] = await legs(HEX);
      assert.deepEqual([leg.status, leg.destination, leg.landing], ['airborne', null, null], `minute ${minute}`);
      assert.deepEqual((await world()).inferred, [], `minute ${minute}`);
    });
    // The go-around was silent from minute 21 to 28 on its approach to Stansted, and is flying.
    const around = await legs(AROUND);
    assert.deepEqual(around.map((l) => [l.status, l.origin?.icao, l.destination, l.landing]), [['airborne', 'EGLL', null, null]]);
    const stansted = await backend.get('/v1/airports/EGSS/board');
    assert.deepEqual([stansted.counts.arrivals, stansted.counts.ground_inferred, stansted.ground_inferred], [0, 0, []]);
  });

  it('the approach that stayed silent is a landing, inferred, within 31 minutes of its last fix', async () => {
    await run(LAST + 10, LAST + 31, async (minute) => {
      const [leg] = await legs(HEX);
      if (leg.status === 'landed' && landedAt === null) landedAt = minute - LAST;
    });
    console.log(`inferred: landed ${landedAt} minutes after the last fix`);
    assert.ok(landedAt >= 10 && landedAt <= 31, `${landedAt}`);
    const [leg] = await legs(HEX);
    sameShape({ flights: [leg] }, { flights: fixture('v1_flights_inferred').flights }, 'an inferred leg');
    assert.deepEqual(
      [leg.status, leg.origin.icao, leg.destination.icao, leg.landing, leg.landing_basis, leg.landing_observed, leg.landed_ms, leg.last_seen_ms],
      ['landed', 'EGKK', 'EGBB', 'inferred', 'approach', false, null, lastFix],
    );
    assert.equal(leg.last.alt_ft, 3000);
  });

  it('it stands at Birmingham as inferred: on the board, in an area, and in no measured row or count', async () => {
    const at = await board();
    sameShape(at, fixture('v1_board_inferred'), 'a board with an inferred aircraft');
    assert.deepEqual(at.counts, { arrivals: 1, arrivals_found: 0, arrivals_inferred: 1, inbound: 0, departures: 0, ground: 0, ground_inferred: 1 });
    assert.deepEqual([at.ground, at.arrivals.map((l) => l.landing)], [[], ['inferred']]);
    const [row] = at.ground_inferred;
    assert.deepEqual(
      [row.icao, row.callsign, row.reg, row.type, row.category, row.inferred, row.state, row.basis, row.airport.icao, row.position, row.since_ms],
      [HEX, 'EXS9AB', 'G-JZHX', 'B738', 'A3', true, 'inferred', 'approach', 'EGBB', 'airport', lastFix],
    );
    assert.deepEqual([row.lat, row.lon], [row.airport.lat, row.airport.lon], 'the airport, not a measured place');
    assert.ok(row.last_heard.km > 8 && row.last_heard.km < 15 && row.last_heard.alt_ft === 3000, JSON.stringify(row.last_heard));
    const point = await backend.get('/v2/point/52.45/-1.75/20');
    sameShape(point, fixture('v2_point_inferred'), 'a point query with an inferred aircraft');
    assert.deepEqual([point.total, point.ac, point.airports, point.inferred.map((r) => r.icao)], [0, [], [], [HEX]]);
    assert.deepEqual(point.airports_inferred.map((a) => [a.icao, a.inferred]), [['EGBB', 1]]);
    const all = await world();
    sameShape(all, fixture('v1_aircraft_inferred'), 'the world with an inferred aircraft');
    assert.deepEqual([all.inferred.map((r) => r.icao), all.aircraft.some((r) => r.icao === HEX)], [[HEX], false]);
    assert.deepEqual((await backend.get('/v2/point/51.47/-0.45/20')).inferred, [], 'not at Heathrow');
    assert.equal((await backend.get('/health')).inferred, 1);
    // The tracker dropped the aircraft half an hour after its last fix. It is still found: by its
    // registration, its callsign and its address, each time in `inferred` and never as a row heard.
    for (const [q, field] of [['G-JZHX', 'reg'], ['exs9ab', 'callsign'], [HEX, 'icao']]) {
      const found = await backend.get(`/v1/search?q=${q}&limit=8`);
      sameShape(found, fixture('v1_search_inferred'), `a search for ${q}`);
      assert.deepEqual([found.total, found.results, found.estimated], [0, [], []], q);
      assert.deepEqual(found.inferred.map((r) => [r.icao, r.inferred, r.airport.icao, r.basis, r.flight_id, r.match, r.field]), [[HEX, true, 'EGBB', 'approach', row.flight_id, 'exact', field]], q);
    }
    const looked = await backend.get(`/v2/hex/${HEX}`);
    sameShape(looked, fixture('v2_hex_inferred'), 'a lookup of an inferred aircraft');
    assert.deepEqual([looked.ac, looked.total, looked.inferred.map((r) => [r.icao, r.airport.icao, r.position, r.since_ms])], [[], 0, [[HEX, 'EGBB', 'airport', lastFix]]]);
    const one = await backend.get(`/v1/aircraft/${HEX}`);
    assert.deepEqual([one.live, one.estimated, one.inferred.airport.icao, one.inferred.flight_id], [null, null, 'EGBB', row.flight_id]);
    // Nobody heard the landing: it is not counted among the scored ones.
    const scored = await backend.get('/v1/stats/predictions');
    assert.equal(scored.week.first.flights, 0);
  });

  it('the go-around landed at Gatwick, heard, and never at Stansted', async () => {
    const around = await legs(AROUND);
    assert.deepEqual(around.map((l) => [l.status, l.origin.icao, l.destination.icao, l.landing, l.landing_basis]), [['landed', 'EGLL', 'EGKK', 'observed', null]]);
  });

  it('a restart keeps it standing there', async () => {
    await backend.stop();
    await backend.start();
    assert.doesNotMatch(backend.log.join(''), /restore_error/);
    await run(LAST + 32, LAST + 34);
    const at = await board();
    assert.deepEqual([at.counts.ground_inferred, at.ground_inferred.map((r) => [r.icao, r.since_ms, r.flight?.landing])], [1, [[HEX, lastFix, 'inferred']]]);
  });

  it('heard climbing out, it stands there no more, and the new leg starts at Birmingham', async () => {
    await run(LAST + 35, LEAVES + 2);
    const at = await board();
    assert.deepEqual([at.counts.ground_inferred, at.ground_inferred, at.counts.arrivals_inferred, at.counts.departures], [0, [], 1, 1]);
    assert.deepEqual((await world()).inferred, []);
    assert.deepEqual([(await backend.get('/v1/search?q=G-JZHX')).inferred, (await backend.get(`/v2/hex/${HEX}`)).inferred], [[], []]);
    const [now, was] = await legs(HEX);
    assert.deepEqual([now.status, now.origin.icao, now.takeoff_observed], ['airborne', 'EGBB', false]);
    assert.deepEqual([was.status, was.destination.icao, was.landing], ['landed', 'EGBB', 'inferred']);
    assert.equal((await backend.get('/health')).inferred, 0);
  });
});
