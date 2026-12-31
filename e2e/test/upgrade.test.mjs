// The first deployment of this code onto the live database, and the way back.
//
// The backend that is deployed today (`.out/deployed`, built from its own commit, unchanged)
// runs on scripted traffic and makes a database: stays, and segments simplified as it
// simplifies them. Then this build starts on that storage (the upgrade), then the deployed
// build again on what this build left (the rollback), then this build once more.
//
//   minutes   0 to  44   deployed    makes the database
//            45 to  79   this build  migrates it, adds flights
//            80 to 112   deployed    must still start, serve and write
//           113 to 130   this build  must take up what both left
//
//   400b01 BAW31    parked at Heathrow from the start, leaves under the deployed build after the rollback
//   4d2001 KLM605   cruises straight and level along 56°N the whole time
//   406c01 EZY22AB  flies Gatwick to Stansted under this build and parks there
//   4ca801 RYR77    takes off at Birmingham under this build, lands at Heathrow after the rollback and parks
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, describe, it } from 'node:test';
import { DatabaseSync } from 'node:sqlite';
import { AIRPORTS, MIN, aircraft, flight, park, random, replies, row, taxi } from '../lib/feed.mjs';
import { inspect } from '../lib/olddb.mjs';
import { fixture, sameShape } from '../lib/shape.mjs';
import { Backend, DEPLOYED } from '../lib/workerd.mjs';

const T0 = Date.UTC(2026, 10, 12, 6, 0, 0);
const { EGLL, EGKK, EGBB, EGSS } = AIRPORTS;
const EGPH = [55.95, -3.3725];
const STAND = [51.472, -0.45];
const STANSTED_STAND = [51.885, 0.2548];
const GAP_MS = 10 * MIN;

const BAW = '400b01';
const KLM = '4d2001';
const EZY = '406c01';
const RYR = '4ca801';

/** Straight and level along a parallel, eastwards: nothing for a simplifier to keep. */
const cruise = (lat, lon0, degPerMin, alt) => (m) => ({
  pos: [lat, lon0 + m * degPerMin],
  alt,
  gs: (degPerMin * 60 * 111.19 * Math.cos((lat * Math.PI) / 180)) / 1.852,
  track: 90,
  rate: 0,
});

const fleet = [
  aircraft({
    hex: BAW, callsign: 'BAW31', reg: 'G-EUUB', type: 'A320',
    phases: [[0, 84, park(STAND)], [85, 87, taxi(STAND, 84)], [88, 125, flight(EGLL, EGPH, 88, 125, 30000)], [126, 128, taxi(EGPH, 125)]],
  }),
  aircraft({ hex: KLM, callsign: 'KLM605', reg: 'PH-BVA', type: 'B77W', category: 'A5', phases: [[0, 999, cruise(56, -20, 0.2, 37000)]] }),
  aircraft({
    hex: EZY, callsign: 'EZY22AB', reg: 'G-EZTK', type: 'A320',
    phases: [[46, 48, taxi(EGKK, 46)], [49, 62, flight(EGKK, EGSS, 49, 62, 9000)], [63, 65, taxi(EGSS, 62)], [66, 72, park(STANSTED_STAND)]],
  }),
  aircraft({
    hex: RYR, callsign: 'RYR77', reg: 'EI-EKA', type: 'B738',
    phases: [[67, 69, taxi(EGBB, 67)], [70, 90, flight(EGBB, EGLL, 70, 90, 12000)], [91, 93, taxi(EGLL, 90)], [94, 100, park([EGLL[0], EGLL[1] + 0.0198])]],
  }),
];

const dir = mkdtempSync(path.join(tmpdir(), 'skytrace-e2e-upgrade-'));
const vars = { SKYTRACE_REPLAY: '1', SKYTRACE_REPLAY_START_MS: String(T0 - 5000), PERMITTED_FEEDS: 'adsb.fi,opensky' };
const deployed = new Backend({ bundle: DEPLOYED, dir, vars });
const current = new Backend({ bundle: 'replay', dir, vars });
let minute = -1;
const written = [];

/** Runs the ticks up to and including `to` on `backend`, one a minute. */
async function runTo(backend, to) {
  for (minute += 1; minute <= to; minute++) {
    const states = fleet.map((a) => a.at(minute)).filter(Boolean);
    const nowMs = T0 + minute * MIN + 1000;
    const log = await backend.tick(nowMs, replies(states, nowMs));
    assert.equal(log.polls['adsb.fi'].fixes, states.length, `tick ${minute}`);
    assert.deepEqual(log.polls['adsb.fi'].errors, [], `tick ${minute}`);
    written.push({ minute, build: backend.bundle, rows: log.rows_written });
  }
  minute = to;
}

const at = (m) => T0 + m * MIN + 600; // the adsb.fi fix of minute m: the tick's time less seen_pos
const near = (actual, expected, slack, what) => assert.ok(Math.abs(actual - expected) <= slack, `${what}: ${actual}, expected ${expected} ± ${slack}`);
const whole = `from=${T0 - MIN}&to=${T0 + 200 * MIN}`;
const history = (backend, icao) => backend.get(`/v1/aircraft/${icao}/history?${whole}`);
const legs = async (backend, icao) => (await backend.get(`/v1/aircraft/${icao}/flights`)).flights;
const widest = (points) => Math.max(0, ...points.slice(1).map((p, i) => p[0] - points[i][0]));
const stays = async (backend) => Object.fromEntries((await backend.get('/v1/stationary')).stays.map((s) => [s.icao, s]));
/** `[start, end, points, widest step, bridged]` of each closed segment, in minutes after T0 where they are times. */
const closed = (h) => h.segments.filter((s) => !s.open).map((s) => [s.started_ms, s.ended_ms, s.points.length, widest(s.points) / MIN, s.bridged]);

/** Reads the stopped database. */
function sql(backend, query) {
  const db = new DatabaseSync(backend.databaseFile(), { readOnly: true });
  try {
    return db.prepare(query).all().map((r) => Object.values(r));
  } finally {
    db.close();
  }
}
const columns = (backend, table) => inspect(backend.databaseFile(), table).columns;
const tables = (backend) => sql(backend, "SELECT name FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' AND name NOT LIKE '\\_cf\\_%' ESCAPE '\\' ORDER BY name").flat();

describe('the deployed backend, this build on its database, and back again', () => {
  after(async () => {
    await deployed.stop();
    await current.stop();
    rmSync(dir, { recursive: true, force: true });
    const total = (build) => written.filter((w) => w.build === build);
    console.log(`upgrade rows written: the deployed build ${total(DEPLOYED).reduce((n, w) => n + w.rows, 0)} in ${total(DEPLOYED).length} ticks, this build ${total('replay').reduce((n, w) => n + w.rows, 0)} in ${total('replay').length}`);
  });

  /** What each build answered, to hold the other's answers against. */
  const seen = {};

  it('the deployed build makes a database of stays and segments', async () => {
    await deployed.start();
    await runTo(deployed, 44);
    seen.stationary = await deployed.get('/v1/stationary');
    seen.point = await deployed.get(`/v2/point/${STAND[0]}/${STAND[1]}/5`);
    assert.deepEqual(seen.stationary.stays.map((s) => [s.icao, s.callsign, s.since_ms]), [[BAW, 'BAW31', at(0)]]);
    // One segment closed after 30 minutes, kept as its two ends: half an hour of level cruise
    // that both apps draw as "no signal".
    const h = await history(deployed, KLM);
    assert.deepEqual(h.segments.filter((s) => !s.open).map((s) => [s.started_ms, s.ended_ms, s.points.length]), [[at(0), at(30), 2]]);
    await deployed.stop();
    assert.deepEqual(tables(deployed), ['replay_clock', 'segments', 'source_hours', 'stays']);
    assert.deepEqual(columns(deployed, 'stays'), ['icao', 'started_ms', 'lat', 'lon', 'ground', 'last_seen_ms', 'ended_ms', 'callsign']);
    assert.deepEqual(columns(deployed, 'segments'), ['icao', 'started_ms', 'ended_ms', 'points']);
    assert.deepEqual(sql(deployed, 'SELECT count(*) FROM stays UNION ALL SELECT count(*) FROM segments').flat(), [1, 1]);
  });

  it('this build starts on that database, migrates it and goes on', async () => {
    await current.start();
    assert.equal((await current.get('/health')).stationary, 1, 'the open stay is back');
    assert.equal((await stays(current))[BAW].since_ms, at(0));
    await runTo(current, 79);

    const parked = await stays(current);
    assert.deepEqual(Object.keys(parked).sort(), [BAW, EZY]);
    assert.deepEqual([parked[BAW].since_ms, parked[BAW].reg, parked[BAW].type], [at(0), 'G-EUUB', 'A320'], 'the old stay goes on, with what the aircraft now sends');
    assert.deepEqual([parked[EZY].since_ms, parked[EZY].reg], [at(66), 'G-EZTK']);

    // The segment of the deployed build is flagged, and this build's has no long step to flag.
    seen.klm = await history(current, KLM);
    sameShape(seen.klm, fixture('v1_history_bridged'), 'history');
    assert.deepEqual(closed(seen.klm), [[at(0), at(30), 2, 30, [at(0)]], [at(45), at(75), 9, 4, []]]);
    seen.klmLeg = (await legs(current, KLM))[0];
    assert.deepEqual([seen.klmLeg.id, seen.klmLeg.status], [`${KLM}-${at(45)}`, 'airborne']);
    seen.ryrLeg = (await legs(current, RYR))[0];
    assert.deepEqual([seen.ryrLeg.status, seen.ryrLeg.origin.icao, seen.ryrLeg.takeoff_ms], ['airborne', 'EGBB', at(70)]);
    const ezy = (await legs(current, EZY))[0];
    assert.deepEqual([ezy.status, ezy.origin.icao, ezy.destination.icao, ezy.landed_ms], ['landed', 'EGKK', 'EGSS', at(62)]);

    await current.stop();
    assert.deepEqual(tables(current), ['archive_days', 'archive_flights', 'archive_flights_callsign', 'archive_tiles', 'archive_tracks', 'feed_last', 'flights', 'flights_callsign', 'habit_scores', 'inferred_stands', 'playback_steps', 'playback_tiles', 'prediction_misses', 'prediction_scores', 'replay_clock', 'routes', 'segments', 'source_hours', 'stays']);
    // The landing at Stansted was heard and scored: a flight nothing predicted.
    seen.scores = sql(current, 'SELECT source, bucket, checkpoint, n, ok FROM prediction_scores ORDER BY source, checkpoint');
    assert.deepEqual(seen.scores, [['none', 0, 'first', 1, 0]]);
    assert.deepEqual(columns(current, 'stays').slice(8), ['reg', 'type_code', 'category', 'expired']);
    assert.deepEqual(columns(current, 'segments').slice(4), ['simplifier']);
    assert.deepEqual(sql(current, `SELECT started_ms, simplifier FROM segments WHERE icao = ${parseInt(KLM, 16)} ORDER BY started_ms`), [[at(0), 0], [at(45), 1]]);
  });

  it('the deployed build starts on the migrated database, serves it and writes to it', async () => {
    await deployed.start();
    const health = await deployed.get('/health');
    assert.deepEqual([health.ok, health.tracked, health.stationary, health.live], [true, 2, 2, 0]);

    // /v1/stationary: both open stays, in the shape it had before the upgrade, and the stay
    // that was open then unchanged but for when the aircraft was last heard.
    const stationary = await deployed.get('/v1/stationary');
    sameShape(stationary, seen.stationary, 'stationary after the rollback');
    assert.deepEqual(stationary.stays.map((s) => [s.icao, s.callsign, s.lat, s.lon, s.ground, s.since_ms]), [
      [BAW, 'BAW31', STAND[0], STAND[1], true, at(0)],
      [EZY, 'EZY22AB', ...STANSTED_STAND, true, at(66)],
    ]);
    assert.deepEqual(Object.keys(stationary.stays[0]), Object.keys(seen.stationary.stays[0]));

    // /v2/point: an aircraft this build parked is listed as parked there.
    const point = await deployed.get(`/v2/point/${EGSS[0]}/${EGSS[1]}/5`);
    assert.deepEqual([point.msg, point.total, Object.keys(point)], ['No error', 1, Object.keys(seen.point)]);
    const row = point.ac[0];
    assert.deepEqual([row.hex, row.flight, row.alt_baro, row.parked_since, row.lastPosition.lat, row.lastPosition.lon], [EZY, 'EZY22AB', 'ground', at(66), ...STANSTED_STAND]);
    // The stay's row was last written when it opened, five minutes after the aircraft stopped.
    near(row.lastPosition.seen_pos, (at(79) + 400 - at(71)) / 1000, 2, 'seconds since it was heard');

    // /v1/aircraft/{icao}/history: the segments of both builds, point for point.
    const h = await history(deployed, KLM);
    assert.deepEqual(h.segments.map((s) => [s.started_ms, s.ended_ms, s.open, s.points]), seen.klm.segments.filter((s) => !s.open).map((s) => [s.started_ms, s.ended_ms, false, s.points]));
    assert.deepEqual((await history(deployed, BAW)).stays.map((s) => [s.started_ms, s.ended_ms, s.callsign]), [[at(0), null, 'BAW31']]);

    // It runs on: closes a stay this build refreshed, opens one, and closes a segment.
    await runTo(deployed, 112);
    assert.deepEqual(Object.keys(await stays(deployed)).sort(), [EZY, RYR]);
    assert.deepEqual((await history(deployed, BAW)).stays.map((s) => [s.started_ms, s.ended_ms]), [[at(0), at(85)]]);
    assert.equal((await stays(deployed))[RYR].since_ms, at(94));
    assert.deepEqual((await history(deployed, KLM)).segments.filter((s) => !s.open).map((s) => [s.started_ms, s.points.length]), [[at(0), 2], [at(45), 9], [at(80), 2]]);
    await deployed.stop();

    // It never reads or writes the tallies of the predictions: they wait as they were left.
    assert.deepEqual(sql(deployed, 'SELECT source, bucket, checkpoint, n, ok FROM prediction_scores ORDER BY source, checkpoint'), seen.scores);
    // What it wrote reads as its own: the first simplifier, and a stay with no registration.
    assert.deepEqual(sql(deployed, `SELECT started_ms, simplifier FROM segments WHERE icao = ${parseInt(KLM, 16)} ORDER BY started_ms`), [[at(0), 0], [at(45), 1], [at(80), 0]]);
    assert.deepEqual(sql(deployed, 'SELECT icao, started_ms, ended_ms, callsign, reg, expired FROM stays ORDER BY started_ms'), [
      [parseInt(BAW, 16), at(0), at(85), 'BAW31', 'G-EUUB', 0],
      [parseInt(EZY, 16), at(66), null, 'EZY22AB', 'G-EZTK', 0],
      [parseInt(RYR, 16), at(94), null, 'RYR77', null, 0],
    ]);
  });

  it('this build takes up what both left', async () => {
    await current.start();
    const health = await current.get('/health');
    assert.deepEqual([health.tracked, health.stationary], [2, 2]);
    const parked = await stays(current);
    assert.deepEqual([parked[EZY].reg, parked[EZY].since_ms, parked[RYR].reg, parked[RYR].since_ms], ['G-EZTK', at(66), null, at(94)]);
    // The tally from before the rollback is back. The leg that landed under the build that
    // keeps no legs is not scored: nobody heard it land.
    const scored = await current.get('/v1/stats/predictions');
    assert.deepEqual([scored.week.unpredicted, scored.week.first.flights, scored.misses], [1, 0, []]);

    // The leg that was in the air at the rollback: its aircraft parked at Heathrow since,
    // under the build that keeps no legs. It landed there, and nobody heard when.
    const ryr = (await legs(current, RYR))[0];
    assert.deepEqual([ryr.id, ryr.status, ryr.landing_observed, ryr.origin.icao, ryr.destination?.icao], [seen.ryrLeg.id, 'landed', false, 'EGBB', 'EGLL']);
    assert.equal((await legs(current, RYR)).length, 1);

    // Both builds' segments, each flagged by who wrote it.
    const h = await history(current, KLM);
    assert.deepEqual(closed(h), [[at(0), at(30), 2, 30, [at(0)]], [at(45), at(75), 9, 4, []], [at(80), at(110), 2, 30, [at(80)]]]);
    const track = await current.get(`/v1/flights/${seen.klmLeg.id}`);
    sameShape(track, fixture('v1_flight_bridged'), 'flight');
    assert.deepEqual([track.points.length, track.bridged], [11, [at(80)]]);

    await runTo(current, 130);
    // The cruise is still its one leg, 85 minutes and 17° of longitude along 56°N on.
    const klm = (await legs(current, KLM))[0];
    assert.deepEqual([(await legs(current, KLM)).length, klm.id, klm.status], [1, seen.klmLeg.id, 'airborne']);
    near(klm.distance_km, 17 * 111.19 * Math.cos((56 * Math.PI) / 180), 12, 'distance');
    // The aircraft that left under the deployed build is first heard in the air and lands.
    const baw = (await legs(current, BAW))[0];
    assert.deepEqual([baw.id, baw.status, baw.takeoff_observed, baw.origin, baw.destination.icao, baw.landed_ms], [`${BAW}-${at(113)}`, 'landed', false, null, 'EGPH', at(125)]);
    assert.deepEqual((await history(current, BAW)).stays.map((s) => [s.started_ms, s.ended_ms, s.reg, s.expired]), [[at(0), at(85), 'G-EUUB', false]]);
    const stats = await current.get('/v1/stats');
    assert.deepEqual([stats.tracked, stats.parked, stats.flights.airborne], [4, 2, 1]);
    await current.stop();
    assert.deepEqual(sql(current, 'SELECT count(*) FROM flights').flat(), [4]);
  });

  it('after another rollback does not believe the row of when adsb.fi last gave a fix', async () => {
    // This build stored that adsb.fi last gave a fix in minute 130, beside the hour's count.
    const [[lastMs, hourMs, fixes]] = sql(current, "SELECT last_ms, hour_ms, fixes FROM feed_last WHERE source = 'adsb.fi'");
    near(lastMs, T0 + 130 * MIN + 1000, 1000, 'feed_last');
    assert.deepEqual(sql(current, `SELECT fixes FROM source_hours WHERE source = 'adsb.fi' AND hour_ms = ${hourMs}`), [[fixes]]);
    // The deployed build takes fixes of it for five minutes more and leaves the row alone.
    await deployed.start();
    await runTo(deployed, 135);
    await deployed.stop();
    assert.deepEqual(sql(deployed, "SELECT last_ms, fixes FROM feed_last WHERE source = 'adsb.fi'"), [[lastMs, fixes]]);
    assert.ok(sql(deployed, `SELECT fixes FROM source_hours WHERE source = 'adsb.fi' AND hour_ms = ${hourMs}`)[0][0] > fixes);
    // Started with adsb.fi off, this build withholds up to the start, not to minute 131.
    current.vars = { ...vars, PERMITTED_FEEDS: 'opensky' };
    await current.start();
    const nowMs = T0 + 136 * MIN + 1000;
    const tick = await current.tick(nowMs, replies(fleet.map((a) => a.at(136)).filter(Boolean), nowMs));
    assert.deepEqual(tick.feeds_off, ['adsb.fi']);
    near(tick.withheld_to_ms, T0 + 135 * MIN + 1000, 5000, 'withheld up to the start');
    assert.ok(!(await legs(current, KLM)).some((l) => l.id === seen.klmLeg.id), 'the leg flown under adsb.fi is withheld');
    await current.stop();
    current.vars = vars;
  });
});

// The first tick after the first deployment finds every aircraft in the air without a leg and
// opens one for each. This measures that tick, with as many aircraft in the air as the live
// backend holds at a busy hour and all of them in one reply, as an OpenSky reply brings them.
describe('the first tick after the first deployment', () => {
  const AIRBORNE = 8000;
  const dir = mkdtempSync(path.join(tmpdir(), 'skytrace-e2e-first-tick-'));
  const deployed = new Backend({ bundle: DEPLOYED, dir, vars });
  const current = new Backend({ bundle: 'replay', dir, vars });
  const rand = random(8000);
  const fleet = Array.from({ length: AIRBORNE }, (_, i) => ({
    hex: (0x480000 + i * 5).toString(16),
    callsign: `${['BAW', 'RYR', 'DLH', 'AFR', 'UAL', 'EZY', 'KLM', 'SWA'][i % 8]}${1000 + i}`,
    reg: `D-${(i + 46656).toString(36).toUpperCase()}`,
    type: 'A320',
    category: 'A3',
    squawk: '2000',
    lat: -45 + rand() * 110,
    lon: -170 + rand() * 340,
    alt: 3000 + Math.round(rand() * 35) * 1000,
    gs: 250 + rand() * 250,
  }));
  const reply = (m, nowMs) => {
    const ac = fleet.map((a) => row({ ...a, pos: [a.lat, a.lon + m * 0.1], track: 90, rate: 0 }));
    return JSON.stringify({ ac, msg: 'No error', now: nowMs, total: ac.length, ctime: nowMs, ptime: 20 });
  };
  const tick = (backend, m) => backend.tick(T0 + m * MIN + 1000, { 'adsb.fi': reply(m, T0 + m * MIN + 1000) });

  after(async () => {
    await deployed.stop();
    await current.stop();
    rmSync(dir, { recursive: true, force: true });
  });

  it(`opens ${AIRBORNE} legs in one tick`, async () => {
    await deployed.start();
    for (const m of [0, 1]) assert.equal((await tick(deployed, m)).live, AIRBORNE);
    await deployed.stop();
    await current.start();
    const logs = [];
    for (const m of [2, 3, 4]) logs.push(await tick(current, m));
    assert.deepEqual(logs.map((l) => l.flight_writes), [AIRBORNE, 0, 0]);
    assert.equal((await current.get('/v1/stats')).flights.airborne, AIRBORNE);
    console.log(`upgrade first tick: ${logs[0].flight_writes} legs opened, ${logs[0].rows_written} rows written, the tick took ${logs[0].took_ms} ms in the Worker;`
      + ` the next two wrote ${logs[1].rows_written} and ${logs[2].rows_written} rows and took ${logs[1].took_ms} and ${logs[2].took_ms} ms`);
    assert.ok(logs[0].took_ms < 5000, `the first tick took ${logs[0].took_ms} ms`);
  });
});
