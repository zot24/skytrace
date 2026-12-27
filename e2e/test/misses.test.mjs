// A prediction that was wrong is kept as a miss, written to SQLite and read back at a
// restart, replayed through the release Worker in workerd.
//
//   406b2c EZY81RP  Gatwick to Birmingham on day 1, then Gatwick to Stansted on day 2:
//                   Birmingham is predicted from the one flight before, and is wrong.
//                   On day 3 it flies to Stansted again, on a database whose tallies cannot be read
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { DatabaseSync } from 'node:sqlite';
import { AIRPORTS, MIN, aircraft, flight, replies, taxi } from '../lib/feed.mjs';
import { inspect } from '../lib/olddb.mjs';
import { Backend } from '../lib/workerd.mjs';

const T0 = Date.UTC(2026, 10, 10, 8, 0, 0);
const DAY = 24 * 60;
const { EGKK, EGBB, EGSS } = AIRPORTS;
const HEX = '406b2c';
const OFF = 3;
const ON = 23;

const trip = (d, to) => aircraft({
  hex: HEX, callsign: 'EZY81RP', reg: 'G-EZTD', type: 'A320',
  phases: [[d * DAY, d * DAY + OFF - 1, taxi(EGKK, d * DAY)], [d * DAY + OFF, d * DAY + ON, flight(EGKK, to, d * DAY + OFF, d * DAY + ON, 12000)], [d * DAY + ON + 1, d * DAY + ON + 3, taxi(to, d * DAY + ON)]],
});
const fleet = [trip(0, EGBB), trip(1, EGSS), trip(2, EGSS)];

const dir = mkdtempSync(path.join(tmpdir(), 'skytrace-e2e-misses-'));
const backend = new Backend({ bundle: 'replay', dir, vars: { SKYTRACE_REPLAY: '1', SKYTRACE_REPLAY_START_MS: String(T0 - 5000), PERMITTED_FEEDS: 'adsb.fi,opensky' } });

async function run(from, to) {
  for (let minute = from; minute <= to; minute++) {
    const states = fleet.map((a) => a.at(minute)).filter(Boolean);
    const nowMs = T0 + minute * MIN + 1000;
    await backend.tick(nowMs, replies(states, nowMs));
  }
}

/** The misses of `/v1/stats/predictions` in short. */
const misses = async () => (await backend.get('/v1/stats/predictions')).misses.map((m) => [m.id.split('-')[0], m.callsign, m.checkpoint, m.source, m.bucket, m.origin?.icao, m.predicted.icao, m.actual?.icao, m.eta_error_s]);

describe('a prediction that was wrong is kept as a miss', () => {
  before(() => backend.start());
  after(async () => {
    await backend.stop();
    rmSync(dir, { recursive: true, force: true });
  });

  it('keeps the flight that landed elsewhere, and counts it as wrong', async () => {
    await run(0, ON + 3);
    await run(DAY, DAY + ON + 3);
    assert.deepEqual(await misses(), [[HEX, 'EZY81RP', 'first', 'learned', 'once', 'EGKK', 'EGBB', 'EGSS', null]]);
    const scored = await backend.get('/v1/stats/predictions');
    assert.deepEqual([scored.week.first.flights, scored.week.first.right, scored.week.first.share], [1, 0, 0]);
  });

  it('reads the miss and the legs back after a restart', async () => {
    const before = await backend.get('/v1/stats/predictions');
    await backend.stop();
    assert.equal(inspect(backend.databaseFile(), 'prediction_misses').rows, 1);
    await backend.start();
    const back = await backend.get('/v1/stats/predictions');
    assert.deepEqual(back.misses, before.misses);
    assert.deepEqual(back.week, before.week);
    // The start went on past the tallies: the legs are back too.
    const legs = (await backend.get(`/v1/aircraft/${HEX}/flights`)).flights;
    assert.deepEqual(legs.map((l) => l.destination?.icao), ['EGSS', 'EGBB']);
  });

  it('starts with its legs and no tallies when the tallies cannot be read, and goes on storing legs', async () => {
    await backend.stop();
    // A table of tallies that is not the one this build reads and writes, and a miss that is no miss.
    const db = new DatabaseSync(backend.databaseFile());
    db.exec("DROP TABLE prediction_scores; CREATE TABLE prediction_scores (day_ms TEXT); UPDATE prediction_misses SET bucket = 'x'");
    db.close();
    backend.log.length = 0;
    await backend.start();
    assert.match(backend.log.join(''), /restore_scores_error/, 'the failure is logged');
    assert.doesNotMatch(backend.log.join(''), /restore_error/, 'and is not the failure of the start');
    const legs = async () => (await backend.get(`/v1/aircraft/${HEX}/flights`)).flights.map((l) => [l.status, l.destination?.icao]);
    assert.deepEqual(await legs(), [['landed', 'EGSS'], ['landed', 'EGBB']], 'the legs are back');
    assert.equal((await backend.get('/v1/routes/EZY81RP')).count, 2, 'and the routes');
    const empty = await backend.get('/v1/stats/predictions');
    assert.deepEqual([empty.all.first.flights, empty.all.unpredicted, empty.misses], [0, 0, []]);
    assert.equal((await backend.get('/v1/stats')).predictions.accuracy.first.flights, 0);

    // The third day's flight is predicted, lands and is scored in memory. Its tally cannot be
    // written, and the leg is written all the same.
    backend.log.length = 0;
    await run(2 * DAY, 2 * DAY + ON + 3);
    assert.match(backend.log.join(''), /score_write_error/);
    const scored = await backend.get('/v1/stats/predictions');
    assert.deepEqual([scored.week.first.flights, scored.week.first.right], [1, 1]);
    await backend.stop();
    assert.equal(inspect(backend.databaseFile(), 'flights').rows, 3);
    await backend.start();
    assert.deepEqual(await legs(), [['landed', 'EGSS'], ['landed', 'EGSS'], ['landed', 'EGBB']]);
  });
});
