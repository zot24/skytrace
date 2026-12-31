// What usually leaves an airport, replayed through the release Worker in workerd and read
// through the public routes only. Two flight numbers leave Gatwick for Birmingham at the same
// minutes three days running, with a restart after the second day. On the fourth day:
//
//   406b2c EZY81RP  usually leaves at 08:05, leaves at 08:17
//   4ca6fb EZY60QN  usually leaves at 08:40, and is not heard at all
//
// Neither is on the board from any schedule: until it is heard, a flight is listed there as a
// habit, apart from the flights heard.
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { DatabaseSync } from 'node:sqlite';
import { AIRPORTS, MIN, aircraft, flight, replies, taxi } from '../lib/feed.mjs';
import { fixture, sameShape } from '../lib/shape.mjs';
import { Backend } from '../lib/workerd.mjs';

const T0 = Date.UTC(2026, 10, 10, 8, 0, 0); // a Tuesday
const DAY = 24 * 60;
const FOURTH = 3 * DAY;
const { EGKK, EGBB } = AIRPORTS;
const GOES = '406b2c';
const STAYS = '4ca6fb';

/** A flight of 20 minutes that takes off at `off`, in minutes after T0, with the taxiing either side. */
const trip = (hex, callsign, reg, off) => aircraft({
  hex, callsign, reg, type: 'A320',
  phases: [[off - 3, off - 1, taxi(EGKK, off - 3)], [off, off + 20, flight(EGKK, EGBB, off, off + 20, 12000)], [off + 21, off + 23, taxi(EGBB, off + 20)]],
});
const fleet = [
  ...[0, 1, 2].flatMap((d) => [trip(GOES, 'EZY81RP', 'G-EZTD', d * DAY + 5), trip(STAYS, 'EZY60QN', 'G-EZWA', d * DAY + 40)]),
  trip(GOES, 'EZY81RP', 'G-EZTD', FOURTH + 17),
];

const dir = mkdtempSync(path.join(tmpdir(), 'skytrace-e2e-habits-'));
const backend = new Backend({ bundle: 'replay', dir, vars: { SKYTRACE_REPLAY: '1', SKYTRACE_REPLAY_START_MS: String(T0 - 5000), PERMITTED_FEEDS: 'adsb.fi,opensky' } });

/** Runs one tick a minute from `from` to `to`, both included. */
async function run(from, to) {
  for (let minute = from; minute <= to; minute++) {
    const states = fleet.map((a) => a.at(minute)).filter(Boolean);
    const nowMs = T0 + minute * MIN + 1000;
    await backend.tick(nowMs, replies(states, nowMs));
  }
}
const board = (code) => backend.get(`/v1/airports/${code}/board`);
/** `[callsign, state, minutes after T0 of the fourth day, seen, of]` of each row. */
const said = (rows) => rows.map((r) => [r.callsign, r.state, (r.usual_ms - T0) / MIN - FOURTH, r.seen, r.of]);

describe('a flight number that left on the days before is listed as usually leaving', () => {
  before(() => backend.start());
  after(async () => {
    await backend.stop();
    if (process.exitCode) console.log(backend.log.join(''));
    rmSync(dir, { recursive: true, force: true });
  });

  it('lists nothing after one day, and what it learned outlives a restart', async () => {
    await run(0, 65);
    await run(DAY - 60, DAY - 60);
    assert.deepEqual((await board('LGW')).usual.departures, []);
    await run(DAY, DAY + 65);
    await backend.stop();
    const db = new DatabaseSync(backend.databaseFile(), { readOnly: true });
    const [held] = db.prepare("SELECT departures FROM routes WHERE callsign = 'EZY81RP'").all();
    db.close();
    assert.equal(held.departures, `${(T0 + (DAY + 5) * MIN) / MIN},${DAY}`);
    await backend.start();
    await run(2 * DAY, 2 * DAY + 65);
  });

  it('lists both on the fourth morning, where they leave and where they arrive', async () => {
    await run(FOURTH - 30, FOURTH - 29);
    const lgw = await board('LGW');
    sameShape(lgw, fixture('v1_board_usual'), 'board');
    assert.deepEqual(lgw.usual.counts, { departures: 2, arrivals: 0 });
    assert.deepEqual(said(lgw.usual.departures), [['EZY81RP', 'due', 5, 3, 3], ['EZY60QN', 'due', 40, 3, 3]]);
    const [row] = lgw.usual.departures;
    assert.deepEqual([row.basis, row.origin.icao, row.destination.icao, row.window_min, row.days_utc], ['habit', 'EGKK', 'EGBB', 25, [2, 3, 4]]);
    assert.deepEqual([lgw.counts.departures, lgw.departures], [0, []], 'a habit is no departure');
    const bhx = await board('BHX');
    assert.deepEqual(said(bhx.usual.arrivals), [['EZY81RP', 'due', 25, 3, 3], ['EZY60QN', 'due', 60, 3, 3]]);
    assert.deepEqual([bhx.counts.inbound, bhx.usual.departures], [0, []]);
  });

  it('takes the one that left off the list and says how far from its usual time it left', async () => {
    await run(FOURTH, FOURTH + 22);
    const lgw = await board('LGW');
    assert.deepEqual(said(lgw.usual.departures), [['EZY60QN', 'due', 40, 3, 3]]);
    assert.deepEqual(lgw.departures.map((l) => [l.callsign, l.habit]), [['EZY81RP', { usual_ms: T0 + (FOURTH + 5) * MIN, off_min: 12, window_min: 25 }]]);
    const bhx = await board('BHX');
    assert.deepEqual([bhx.inbound.map((l) => l.callsign), said(bhx.usual.arrivals)], [['EZY81RP'], [['EZY60QN', 'due', 60, 3, 3]]]);
  });

  it('says of the other that it was not heard leaving, for two hours, and then no more', async () => {
    await run(FOURTH + 23, FOURTH + 66);
    assert.deepEqual(said((await board('LGW')).usual.departures), [['EZY60QN', 'late', 40, 3, 3]]);
    assert.deepEqual(said((await board('BHX')).usual.arrivals), [['EZY60QN', 'late', 60, 3, 3]]);
    await run(FOURTH + 186, FOURTH + 186);
    assert.deepEqual((await board('LGW')).usual.departures, []);
  });

  it('counts how the two turned out, and keeps the count over a restart', async () => {
    await run(FOURTH + 241, FOURTH + 241);
    const counted = { from_ms: Date.UTC(2026, 10, 7), listed: 2, in_window: 1, outside: 0, unheard: 1, share: 0.5 };
    const stats = await backend.get('/v1/stats');
    sameShape(stats.habits, fixture('v1_stats').habits, 'habits');
    assert.deepEqual(stats.habits, counted);
    await backend.stop();
    await backend.start();
    assert.deepEqual((await backend.get('/v1/stats')).habits, counted);
  });
});
