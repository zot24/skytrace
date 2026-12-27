// The next deployment onto the database of the backend that is live today, and the way back.
//
// `.out/live` is `main` as it is deployed, built with the replay feature from its own commit
// (`run.mjs` names it). It and this build take turns on one storage folder, a day each:
//
//   day 0   live        hears EZY81RP fly Gatwick to Birmingham and learns the route
//   day 1   this build  adds its tables, predicts the flight from that route and scores the landing
//   day 2   live        must start, serve and write on beside the tables it does not know
//   day 3   this build  must find its tally as it left it, and add to it
//
// What this build adds to the live schema must be additive: tables the live build never
// reads, and no change to a table it does.
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, describe, it } from 'node:test';
import { DatabaseSync } from 'node:sqlite';
import { AIRPORTS, MIN, aircraft, flight, replies, taxi } from '../lib/feed.mjs';
import { Backend } from '../lib/workerd.mjs';

const T0 = Date.UTC(2026, 10, 10, 8, 0, 0);
const DAY = 24 * 60;
const { EGKK, EGBB } = AIRPORTS;
const HEX = '406b2c';
const OFF = 3;
const ON = 23;

const trip = (d) => aircraft({
  hex: HEX, callsign: 'EZY81RP', reg: 'G-EZTD', type: 'A320',
  phases: [[d * DAY, d * DAY + OFF - 1, taxi(EGKK, d * DAY)], [d * DAY + OFF, d * DAY + ON, flight(EGKK, EGBB, d * DAY + OFF, d * DAY + ON, 12000)], [d * DAY + ON + 1, d * DAY + ON + 3, taxi(EGBB, d * DAY + ON)]],
});
const fleet = [0, 1, 2, 3].map(trip);

const dir = mkdtempSync(path.join(tmpdir(), 'skytrace-e2e-live-'));
const vars = { SKYTRACE_REPLAY: '1', SKYTRACE_REPLAY_START_MS: String(T0 - 5000), PERMITTED_FEEDS: 'adsb.fi,opensky' };
const live = new Backend({ bundle: 'live', dir, vars });
const current = new Backend({ bundle: 'replay', dir, vars });

/** Runs the ticks of day `d` on `backend` up to minute `to` of it, from `from`. */
async function run(backend, d, from, to) {
  for (let minute = d * DAY + from; minute <= d * DAY + to; minute++) {
    const states = fleet.map((a) => a.at(minute)).filter(Boolean);
    const nowMs = T0 + minute * MIN + 1000;
    await backend.tick(nowMs, replies(states, nowMs));
  }
}

/** The stopped database: every table with its columns, and the `CREATE` text of each table and index. */
function schema(backend) {
  const db = new DatabaseSync(backend.databaseFile(), { readOnly: true });
  try {
    const made = db.prepare("SELECT name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' AND name NOT LIKE '\\_cf\\_%' ESCAPE '\\' ORDER BY name").all();
    return Object.fromEntries(made.map((m) => [m.name, [m.sql, db.prepare(`PRAGMA table_info(${m.name})`).all().map((c) => `${c.name} ${c.type}`)]]));
  } finally {
    db.close();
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
const SCORES = 'SELECT day_ms, source, bucket, checkpoint, n, ok, eta_n FROM prediction_scores ORDER BY day_ms, source, checkpoint';
const legs = async (backend) => (await backend.get(`/v1/aircraft/${HEX}/flights`)).flights.map((l) => [l.status, l.origin?.icao, l.destination?.icao, l.landing_observed]);
const route = async (backend) => (await backend.get('/v1/routes/EZY81RP')).routes.map((r) => [r.origin.icao, r.destination.icao, r.observations]);
// The two tables of the scores, and the four of adsb.lol's archive with their index.
const NEW = ['archive_days', 'archive_flights', 'archive_flights_callsign', 'archive_tracks', 'prediction_misses', 'prediction_scores'];

describe('the live backend, this build on its database, and back again', () => {
  after(async () => {
    await live.stop();
    await current.stop();
    if (process.exitCode) console.log(live.log.join(''), current.log.join(''));
    rmSync(dir, { recursive: true, force: true });
  });

  const seen = {};

  it('the live build hears a flight and learns its route', async () => {
    await live.start();
    await run(live, 0, 0, ON + 3);
    assert.deepEqual(await legs(live), [['landed', 'EGKK', 'EGBB', true]]);
    assert.deepEqual(await route(live), [['EGKK', 'EGBB', 1]]);
    seen.stats = await live.get('/v1/stats');
    assert.equal(seen.stats.predictions.accuracy, undefined, 'the live build scores nothing');
    await live.stop();
    seen.schema = schema(live);
    assert.ok(Object.keys(seen.schema).includes('flights') && Object.keys(seen.schema).includes('routes'));
    assert.deepEqual(NEW.filter((t) => t in seen.schema), [], 'the live build has none of them');
  });

  it('this build adds its tables and changes none, predicts from the live route and scores the landing', async () => {
    await current.start();
    assert.deepEqual(await legs(current), [['landed', 'EGKK', 'EGBB', true]], 'the leg the live build stored');
    await run(current, 1, 0, 12);
    const [leg] = (await current.get(`/v1/aircraft/${HEX}/flights`)).flights;
    const p = leg.predicted;
    assert.deepEqual([p.destination.icao, p.source, p.confidence, p.observations, p.few_observations], ['EGBB', 'learned', 0.67, 1, true]);
    await run(current, 1, 13, ON + 3);
    const scored = await current.get('/v1/stats/predictions');
    assert.deepEqual([scored.week.flights, scored.week.predicted_share, scored.week.first.flights, scored.week.first.right], [1, 1, 1, 1]);
    await current.stop();

    const now = schema(current);
    assert.deepEqual(Object.keys(now).filter((t) => !(t in seen.schema)), NEW, 'what this build adds');
    for (const [name, was] of Object.entries(seen.schema)) assert.deepEqual(now[name], was, `${name} is as the live build made it`);
    seen.scores = sql(current, SCORES);
    assert.deepEqual(seen.scores.map((r) => r.slice(1)), [['learned', 0, 'first', 1, 1, 1]]);
    seen.schemaNow = now;
  });

  it('the live build starts on that database, serves it and writes to it', async () => {
    await live.start();
    assert.equal((await live.get('/health')).ok, true);
    assert.deepEqual(await legs(live), [['landed', 'EGKK', 'EGBB', true], ['landed', 'EGKK', 'EGBB', true]], 'both legs, this build\'s too');
    assert.deepEqual(await route(live), [['EGKK', 'EGBB', 2]]);
    assert.deepEqual(Object.keys(await live.get('/v1/stats')), Object.keys(seen.stats));
    await run(live, 2, 0, ON + 3);
    assert.equal((await legs(live)).length, 3);
    assert.deepEqual(await route(live), [['EGKK', 'EGBB', 3]]);
    await live.stop();
    // It never reads or writes the tallies: they wait as they were left, and so does the schema.
    assert.deepEqual(sql(live, SCORES), seen.scores);
    assert.deepEqual(sql(live, 'SELECT count(*) FROM prediction_misses'), [[0]]);
    assert.deepEqual(schema(live), seen.schemaNow);
  });

  it('this build takes up its tally and what the live build left, and adds to it', async () => {
    await current.start();
    assert.doesNotMatch(current.log.join(''), /restore_error|restore_scores_error/);
    const back = await current.get('/v1/stats/predictions');
    // The landing heard under the live build is not scored: that build keeps no prediction.
    assert.deepEqual([back.week.flights, back.week.first.flights, back.week.first.right, back.misses], [1, 1, 1, []]);
    assert.equal((await legs(current)).length, 3);
    await run(current, 3, 0, 12);
    const [leg] = (await current.get(`/v1/aircraft/${HEX}/flights`)).flights;
    // Three flights, one of them heard by the live build: (3 + 1) / (3 + 2), still too few for a percentage.
    assert.deepEqual([leg.predicted.destination.icao, leg.predicted.confidence, leg.predicted.observations, leg.predicted.few_observations], ['EGBB', 0.8, 3, true]);
    await run(current, 3, 13, ON + 3);
    const scored = await current.get('/v1/stats/predictions');
    assert.deepEqual([scored.week.first.flights, scored.week.first.right], [2, 2]);
    assert.deepEqual(scored.week.sources.find((s) => s.source === 'learned').buckets.map((b) => [b.bucket, b.first.flights]), [['once', 1], ['0.8', 1]]);
    await current.stop();
    assert.equal(sql(current, SCORES).length, 2);
    assert.deepEqual(sql(current, 'SELECT count(*) FROM flights'), [[4]]);
  });
});
