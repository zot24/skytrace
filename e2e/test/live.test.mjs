// The next deployment onto the database of the backend that is live today, and the way back.
//
// `.out/live` is `main` as it is deployed, built with the replay feature from its own commit
// (`run.mjs` names it). It and this build take turns on one storage folder, a day each:
//
//   day 0   live        hears EZY81RP fly Gatwick to Birmingham, learns the route and counts the landing
//   day 1   this build  predicts the flight from that route and scores the landing. EXS9AB's
//                       touchdown at Birmingham goes unheard: its landing is inferred, and the
//                       aircraft stands in `inferred_stands`
//   day 2   live        must start, serve and write on, the inferred leg and its aircraft included
//   day 3   this build  must find the tally with what the live build added, and the inferred
//                       aircraft still standing
//
// This build adds the three tables of the tiles that playback reads, and changes nothing else. The
// live build leaves them as it finds them, and this build then makes the tiles of the day that the
// live build heard. What this build does to stored legs at a start is in `start.test.mjs`.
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
/** By this minute of a day the track of its flight is in the table. Until then it is only in memory, and a stop loses it. */
const STORED = ON + 45;

const trip = (d) => aircraft({
  hex: HEX, callsign: 'EZY81RP', reg: 'G-EZTD', type: 'A320',
  phases: [[d * DAY, d * DAY + OFF - 1, taxi(EGKK, d * DAY)], [d * DAY + OFF, d * DAY + ON, flight(EGKK, EGBB, d * DAY + OFF, d * DAY + ON, 12000)], [d * DAY + ON + 1, d * DAY + ON + 3, taxi(EGBB, d * DAY + ON)]],
});
// Heard until 2 minutes before touchdown on day 1, at 3,000 ft and 12 km out, and not again.
const UNHEARD = '4074b1';
const unheard = aircraft({
  hex: UNHEARD, callsign: 'EXS9AB', reg: 'G-JZHX', type: 'B738',
  phases: [[DAY + 30, DAY + 32, taxi(EGKK, DAY + 30)], [DAY + 33, DAY + 61, flight(EGKK, EGBB, DAY + 33, DAY + 63, 12000)]],
});
const fleet = [...[0, 1, 2, 3].map(trip), unheard];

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
/** Makes every tile there is to make, then says which of the four days EZY81RP is in the first quarter of an hour of. */
async function played(backend) {
  for (let more = true; more;) more = (await (await backend.fetch('/replay/tiles', { method: 'POST', body: '{"pieces":500}' })).json()).more;
  const days = [];
  for (let d = 0; d < 4; d++) {
    const res = await backend.fetch(`/v1/playback/${T0 + d * DAY * MIN}`);
    if (res.status === 200 && (await res.json()).tracks.some((t) => t.icao === HEX && t.source === 'skytrace')) days.push(d);
  }
  return days;
}
const legs = async (backend) => (await backend.get(`/v1/aircraft/${HEX}/flights`)).flights.map((l) => [l.status, l.origin?.icao, l.destination?.icao, l.landing_observed]);
const route = async (backend) => (await backend.get('/v1/routes/EZY81RP')).routes.map((r) => [r.origin.icao, r.destination.icao, r.observations]);
// The tables this build adds to the live schema.
const NEW = ['archive_tiles', 'playback_steps', 'playback_tiles'];
const TILES = 'SELECT s.source, s.step, s.tracks, (SELECT count(*) FROM playback_tiles) FROM playback_steps s ORDER BY s.step';
/** The days whose flight of EZY81RP has a stored track, as the time each begins. */
const TRACKS = `SELECT DISTINCT started_ms / ${DAY * MIN} * ${DAY * MIN} + ${T0 % (DAY * MIN)} FROM segments WHERE icao = ${parseInt(HEX, 16)} ORDER BY 1`;
const DEPARTURES = "SELECT departures FROM routes WHERE callsign = 'EZY81RP'";
const UNHEARD_LEG = `SELECT status, dest, landed_ms FROM flights WHERE icao = ${parseInt(UNHEARD, 16)}`;
const STANDS = 'SELECT icao, airport, how FROM inferred_stands';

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
    await run(live, 0, 0, STORED);
    assert.deepEqual(await legs(live), [['landed', 'EGKK', 'EGBB', true]]);
    assert.deepEqual(await route(live), [['EGKK', 'EGBB', 1]]);
    seen.stats = await live.get('/v1/stats');
    const counted = seen.stats.predictions.accuracy;
    assert.deepEqual([counted.flights, counted.unpredicted, counted.first.flights], [1, 1, 0], 'heard to land, with nothing predicted');
    await live.stop();
    assert.deepEqual(sql(live, TRACKS), [[T0]], 'the track is stored');
    seen.schema = schema(live);
    assert.ok(Object.keys(seen.schema).includes('flights') && Object.keys(seen.schema).includes('routes'));
    assert.ok('inferred_stands' in seen.schema, 'the live build keeps the aircraft it infers on the ground');
  });

  it('this build adds its tables, plays back what the live build heard, predicts from its route and scores the landing', async () => {
    await current.start();
    assert.deepEqual(await legs(current), [['landed', 'EGKK', 'EGBB', true]], 'the leg the live build stored');
    await run(current, 1, 0, 12);
    const [leg] = (await current.get(`/v1/aircraft/${HEX}/flights`)).flights;
    const p = leg.predicted;
    assert.deepEqual([p.destination.icao, p.source, p.confidence, p.observations, p.few_observations], ['EGBB', 'learned', 0.67, 1, true]);
    await run(current, 1, 13, 61 + 31);
    const scored = await current.get('/v1/stats/predictions');
    // Two landings heard, the live build's with nothing predicted. The inferred one is not among them.
    assert.deepEqual([scored.week.flights, scored.week.predicted_share, scored.week.first.flights, scored.week.first.right], [2, 0.5, 1, 1]);
    const [down] = (await current.get(`/v1/aircraft/${UNHEARD}/flights`)).flights;
    assert.deepEqual([down.status, down.destination.icao, down.landing, down.landing_basis, down.landing_observed], ['landed', 'EGBB', 'inferred', 'approach', false]);
    const at = await current.get('/v1/airports/EGBB/board');
    assert.deepEqual([at.counts.arrivals, at.counts.arrivals_inferred, at.counts.ground_inferred, at.ground_inferred.map((r) => r.icao)], [2, 1, 1, [UNHEARD]]);
    assert.deepEqual(await played(current), [0, 1]);
    await current.stop();
    assert.deepEqual(sql(current, UNHEARD_LEG), [[3, 'EGBB', null]]);
    assert.deepEqual(sql(current, STANDS), [[parseInt(UNHEARD, 16), 'EGBB', 3]]);

    const now = schema(current);
    assert.deepEqual(Object.keys(now).filter((t) => !(t in seen.schema)), NEW, 'what this build adds');
    for (const [name, was] of Object.entries(seen.schema)) assert.deepEqual(now[name], was, `${name} is as the live build made it`);
    const left = T0 / MIN + OFF;
    assert.deepEqual(sql(current, DEPARTURES), [[`${left + DAY},${DAY}`]], 'the flight the live build heard is held too');
    seen.scores = sql(current, SCORES);
    seen.tiles = sql(current, TILES);
    assert.ok(seen.tiles.length > 0);
    seen.schemaNow = now;
  });

  it('the live build starts on that database, serves it and writes to it', async () => {
    await live.start();
    assert.equal((await live.get('/health')).ok, true);
    assert.deepEqual(await legs(live), [['landed', 'EGKK', 'EGBB', true], ['landed', 'EGKK', 'EGBB', true]], 'both legs, this build\'s too');
    assert.deepEqual(await route(live), [['EGKK', 'EGBB', 2]]);
    assert.deepEqual(Object.keys(await live.get('/v1/stats')), Object.keys(seen.stats));
    // The leg whose landing this build inferred, and its aircraft, are served by the live build
    // as this build left them.
    const [down] = (await live.get(`/v1/aircraft/${UNHEARD}/flights`)).flights;
    assert.deepEqual([down.status, down.destination.icao, down.landing, down.landing_basis], ['landed', 'EGBB', 'inferred', 'approach']);
    const at = await live.get('/v1/airports/EGBB/board');
    assert.deepEqual([at.counts.ground_inferred, at.ground_inferred.map((r) => r.icao), at.counts.arrivals_found], [1, [UNHEARD], 0]);
    // It finds the aircraft by its registration and by its address.
    assert.deepEqual([(await live.get('/v1/search?q=G-JZHX')).inferred.map((r) => r.icao), (await live.get(`/v2/hex/${UNHEARD}`)).inferred.map((r) => r.icao)], [[UNHEARD], [UNHEARD]]);
    await run(live, 2, 0, STORED);
    assert.equal((await legs(live)).length, 3);
    assert.deepEqual(await route(live), [['EGKK', 'EGBB', 3]]);
    await live.stop();
    assert.doesNotMatch(live.log.join(''), /restore_error|restore_scores_error/);
    // The leg and the stand are as this build left them, and so is the schema. It goes on scoring.
    assert.deepEqual(sql(live, UNHEARD_LEG), [[3, 'EGBB', null]]);
    assert.deepEqual(sql(live, STANDS), [[parseInt(UNHEARD, 16), 'EGBB', 3]]);
    assert.equal(sql(live, SCORES).length, seen.scores.length + 1);
    assert.deepEqual(schema(live), seen.schemaNow);
    assert.deepEqual(sql(live, DEPARTURES), [[`${T0 / MIN + OFF + 2 * DAY},${DAY},${2 * DAY}`]]);
    assert.deepEqual(sql(live, TILES), seen.tiles, 'the live build leaves the tiles alone');
  });

  it('this build takes up its tally and what the live build left, and adds to it', async () => {
    await current.start();
    assert.doesNotMatch(current.log.join(''), /restore_error|restore_scores_error/);
    const back = await current.get('/v1/stats/predictions');
    // Three landings heard, two of them predicted and right, one under each build.
    assert.deepEqual([back.week.flights, back.week.first.flights, back.week.first.right, back.misses], [3, 2, 2, []]);
    assert.equal((await legs(current)).length, 3);
    // The inferred landing is served again, and its aircraft still stands at Birmingham, two days on.
    const [down] = (await current.get(`/v1/aircraft/${UNHEARD}/flights`)).flights;
    assert.deepEqual([down.status, down.destination.icao, down.landing, down.landing_basis], ['landed', 'EGBB', 'inferred', 'approach']);
    const at = await current.get('/v1/airports/EGBB/board');
    assert.deepEqual([at.counts.ground_inferred, at.ground_inferred.map((r) => [r.icao, r.basis])], [1, [[UNHEARD, 'approach']]]);
    // And it is found again, by its registration and by its address.
    assert.deepEqual([(await current.get('/v1/search?q=G-JZHX')).inferred.map((r) => r.icao), (await current.get(`/v2/hex/${UNHEARD}`)).inferred.map((r) => r.icao)], [[UNHEARD], [UNHEARD]]);
    assert.deepEqual(await played(current), [0, 1, 2], 'the day the live build heard is made too');
    await run(current, 3, 0, 12);
    const [leg] = (await current.get(`/v1/aircraft/${HEX}/flights`)).flights;
    // Three flights, one of them heard by the live build: (3 + 1) / (3 + 2), still too few for a percentage.
    assert.deepEqual([leg.predicted.destination.icao, leg.predicted.confidence, leg.predicted.observations, leg.predicted.few_observations], ['EGBB', 0.8, 3, true]);
    await run(current, 3, 13, ON + 3);
    const scored = await current.get('/v1/stats/predictions');
    assert.deepEqual([scored.week.first.flights, scored.week.first.right], [3, 3]);
    await current.stop();
    assert.deepEqual(sql(current, 'SELECT count(*) FROM flights'), [[5]]);
    assert.deepEqual(sql(current, DEPARTURES), [[`${T0 / MIN + OFF + 3 * DAY},${DAY},${2 * DAY},${3 * DAY}`]], 'all four days');
  });
});
