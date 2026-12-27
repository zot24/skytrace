// Flights from adsb.lol's archive, end to end: the importer reads the two real trace files of
// backend/tests/fixtures/archive as the archive stores them, scripts/archive-load.sh posts what
// it wrote to the release Worker in workerd, and the public routes serve it.
//
//   4d20f6 VJT861  in the air when 25 December 2026 began and landed at Van Nuys at 01:25. Left
//                  Van Nuys at 23:40 and landed at Centennial at 01:11 on the 26th: one leg
//                  across midnight, which the first day carries and the second hands on.
//   400001 BAW1    heard by this backend from adsb.fi, which is then switched off: its leg is
//                  withheld, and the archive is not.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { AIRPORTS, MIN, aircraft, flight, replies, taxi } from '../lib/feed.mjs';
import { fixture, sameShape } from '../lib/shape.mjs';
import { Backend, E2E_DIR } from '../lib/workerd.mjs';

const BACKEND = path.join(E2E_DIR, '..', 'backend');
const TRACES = path.join(BACKEND, 'tests', 'fixtures', 'archive');
const KEY = 'e2e-import-key';
const T0 = Date.UTC(2026, 11, 28, 9, 0, 0);
const MIDNIGHT = Date.UTC(2026, 11, 26);
const CROSSING = '4d20f6-1798242037000';
const { EGLL, EGBB } = AIRPORTS;

const dir = mkdtempSync(path.join(tmpdir(), 'skytrace-e2e-archive-'));
const out = path.join(dir, 'archive-out');
const replay = { SKYTRACE_REPLAY: '1', SKYTRACE_REPLAY_START_MS: String(T0 - 5000) };
const backend = new Backend({ bundle: 'replay', dir, vars: { ...replay, ARCHIVE_IMPORT_KEY: KEY, PERMITTED_FEEDS: 'adsb.fi,opensky' } });
const heard = aircraft({ hex: '400001', callsign: 'BAW1', reg: 'G-AAAA', type: 'A320', phases: [[0, 2, taxi(EGLL, 0)], [3, 20, flight(EGLL, EGBB, 3, 40, 20000)]] });

function sh(cmd, argv, env = {}) {
  const done = spawnSync(cmd, argv, { cwd: BACKEND, encoding: 'utf8', env: { ...process.env, ...env } });
  if (done.error) throw done.error;
  return done;
}

/** Runs the importer on one day's fixture folder, with the carry of the day before. */
function runImporter(day) {
  const release = `v${day.replaceAll('-', '.')}-planes-readsb-prod-0`;
  const argv = ['--day', day, '--release', release, '--out', out, '--carry', path.join(out, 'carry.json'), '--dir', path.join(TRACES, day)];
  return sh(path.join(BACKEND, 'target', 'release', 'skytrace-archive'), argv);
}

function importDay(day) {
  const done = runImporter(day);
  assert.equal(done.status, 0, done.stderr);
  return JSON.parse(done.stdout);
}

const load = (day, key = KEY) => sh('sh', ['scripts/archive-load.sh', path.join(out, day), backend.base], { ARCHIVE_IMPORT_KEY: key });
const post = (body, headers = {}) => backend.fetch('/v1/archive/import', { method: 'POST', headers, body });
const remove = (day, key = KEY) => backend.fetch(`/v1/archive/days/${day}`, { method: 'DELETE', headers: { 'x-archive-key': key } });

async function restart(vars) {
  await backend.stop();
  backend.vars = { ...replay, ...vars };
  await backend.start();
}

describe("adsb.lol's archive", () => {
  before(async () => {
    const built = sh('cargo', ['build', '--release', '--features', 'import', '--bin', 'skytrace-archive']);
    assert.equal(built.status, 0, built.stderr);
    await backend.start();
  });

  after(async () => {
    await backend.stop();
    rmSync(dir, { recursive: true, force: true });
  });

  it('is empty until a day is imported, and takes a batch only with the key', async () => {
    const none = await backend.get('/v1/archive');
    assert.deepEqual([none.count, none.days, none.from, none.to], [0, [], null, null]);
    assert.equal(none.archive.licence, 'ODbL-1.0');
    assert.equal((await post('{}')).status, 403);
    assert.equal((await post('{}', { 'x-archive-key': 'not-it' })).status, 403);
    assert.equal((await backend.fetch('/v1/archive/import', { headers: { 'x-archive-key': KEY } })).status, 405);
    const refused = await post('{"day":"26 December","release":"x"}', { 'x-archive-key': KEY });
    assert.equal(refused.status, 400);
    assert.match((await refused.json()).error, /2026-12-26/);
    assert.equal((await backend.get('/v1/aircraft/4d20f6/flights?archive=1')).count, 0);
  });

  it('lists the first day with the flight that ended in it, and not the one in the air at midnight', async () => {
    const tally = importDay('2026-12-25');
    assert.deepEqual([tally.files, tally.flights, tally.carried_airborne, tally.across_midnight], [1, 1, 1, 0]);
    assert.deepEqual(readdirSync(path.join(out, '2026-12-25')).sort(), ['batch-00001.json', 'manifest.json']);
    // The carry is now the one after the 25th. The same day again would begin from its own end
    // and write a day with legs missing: it is refused, and what the first run wrote stays.
    const again = runImporter('2026-12-25');
    assert.notEqual(again.status, 0);
    assert.match(again.stderr, /written after 2026-12-25, and 2026-12-25 begins from the carry after 2026-12-24/);
    assert.deepEqual(readdirSync(path.join(out, '2026-12-25')).sort(), ['batch-00001.json', 'manifest.json']);
    // The wrong key stores nothing, and the script says so.
    const wrong = load('2026-12-25', 'not-it');
    assert.notEqual(wrong.status, 0);
    assert.equal((await backend.get('/v1/archive')).count, 0);
    const done = load('2026-12-25');
    assert.equal(done.status, 0, done.stderr);
    assert.deepEqual(done.stdout.trim().split('\n').map((l) => JSON.parse(l)), [
      { day: '2026-12-25', stored: 1, listed: false },
      { day: '2026-12-25', stored: 0, listed: true },
    ]);
    const days = await backend.get('/v1/archive');
    assert.deepEqual([days.count, days.from, days.to, days.flights], [1, '2026-12-25', '2026-12-25', 1]);
    assert.equal(days.days[0].release, 'v2026.12.25-planes-readsb-prod-0');
    const legs = (await backend.get('/v1/aircraft/4d20f6/flights?archive=1')).flights;
    assert.deepEqual(legs.map((l) => [l.source, l.status, l.origin, l.destination.icao]), [['adsb.lol archive', 'landed', null, 'KVNY']]);
  });

  it('hands the flight across midnight on with the second day, as one leg with one track', async () => {
    const tally = importDay('2026-12-26');
    assert.deepEqual([tally.flights, tally.across_midnight, tally.carried], [1, 1, 0]);
    assert.equal(load('2026-12-26').status, 0);
    const list = await backend.get('/v1/aircraft/4d20f6/flights?archive=1');
    sameShape(list, fixture('v1_flights_archive'), 'v1_flights_archive');
    assert.deepEqual(list.flights.map((l) => l.id), [CROSSING, '4d20f6-1798156802000']);
    assert.equal(list.archive.count, 2);
    assert.match(list.archive.notice, /adsb\.lol.*Open Database License/);
    const leg = list.flights[0];
    assert.deepEqual([leg.source, leg.callsign, leg.reg, leg.type, leg.status], ['adsb.lol archive', 'VJT861', '9H-VJN', 'GLEX', 'landed']);
    assert.deepEqual([leg.origin.icao, leg.destination.icao, leg.takeoff_observed, leg.landing_observed], ['KVNY', 'KAPA', true, true]);
    assert.ok(leg.takeoff_ms < MIDNIGHT && leg.landed_ms > MIDNIGHT);

    const one = await backend.get(`/v1/flights/${CROSSING}`);
    sameShape(one, fixture('v1_flight_archive'), 'v1_flight_archive');
    // The Worker stored the packed track as a blob and read it back: the fixture's points.
    assert.deepEqual(one.points, fixture('v1_flight_archive').points);
    assert.deepEqual(one.flight, leg);
    const times = one.points.map((p) => p[0]);
    assert.deepEqual([times[0], times.at(-1)], [leg.first_seen_ms, leg.last_seen_ms]);
    assert.ok(times.some((t) => t < MIDNIGHT) && times.some((t) => t > MIDNIGHT));
    assert.ok(times.every((t, i) => i === 0 || (t > times[i - 1] && t - times[i - 1] <= 10 * MIN)));
    assert.deepEqual([one.bridged, one.archive.licence, one.flight.source], [[], 'ODbL-1.0', 'adsb.lol archive']);

    const byNumber = await backend.get('/v1/callsign/vjt861/flights?archive=1&limit=1');
    sameShape(byNumber, fixture('v1_callsign_flights_archive'), 'v1_callsign_flights_archive');
    assert.deepEqual(byNumber.flights.map((l) => l.id), [CROSSING]);
    sameShape(await backend.get('/v1/archive'), fixture('v1_archive'), 'v1_archive');
    assert.equal((await backend.get('/v1/archive')).count, 2);
  });

  it('pages back through the flights with before_ms, each once', async () => {
    const first = await backend.get('/v1/aircraft/4d20f6/flights?archive=1&limit=1');
    sameShape(first, fixture('v1_flights_archive_page'), 'v1_flights_archive_page');
    assert.deepEqual([first.flights.map((l) => l.id), first.next_before_ms], [[CROSSING], 1798242037000]);
    const second = await backend.get(`/v1/aircraft/4d20f6/flights?archive=1&limit=1&before_ms=${first.next_before_ms}`);
    assert.deepEqual([second.flights.map((l) => l.id), second.next_before_ms], [['4d20f6-1798156802000'], null]);
    // Both fit one page, and a page that begins before the oldest is empty.
    assert.equal((await backend.get('/v1/aircraft/4d20f6/flights?archive=1&limit=2')).next_before_ms, null);
    const none = await backend.get('/v1/aircraft/4d20f6/flights?archive=1&before_ms=1798156802000');
    assert.deepEqual([none.count, none.next_before_ms], [0, null]);
    const byNumber = await backend.get('/v1/callsign/vjt861/flights?archive=1&limit=1');
    assert.equal(byNumber.next_before_ms, 1798242037000);
    const older = await backend.get(`/v1/callsign/vjt861/flights?archive=1&limit=1&before_ms=${byNumber.next_before_ms}`);
    assert.deepEqual([older.flights.map((l) => l.id), older.next_before_ms, older.archive.count], [['4d20f6-1798156802000'], null, 1]);
    // Without the archive the cursor is there too, and before_ms must be a time.
    const plain = await backend.get('/v1/aircraft/4d20f6/flights?before_ms=5');
    assert.deepEqual([plain.count, plain.next_before_ms, 'archive' in plain], [0, null, false]);
    assert.equal((await backend.fetch('/v1/aircraft/4d20f6/flights?before_ms=soon')).status, 400);
  });

  it('shows nothing of the archive to a client that does not ask for it', async () => {
    const plain = await backend.get('/v1/aircraft/4d20f6/flights');
    assert.deepEqual([plain.count, 'archive' in plain], [0, false]);
    const byNumber = await backend.get('/v1/callsign/VJT861/flights');
    assert.deepEqual([byNumber.count, 'archive' in byNumber], [0, false]);
    assert.equal((await backend.fetch('/v1/aircraft/4d20f6/flights?archive=yes')).status, 400);
    // Nothing it holds is live, parked, searched for or counted.
    assert.equal((await backend.get('/v1/search?q=VJT861')).total, 0);
    assert.equal((await backend.get('/v1/stats')).flights.today, 0);
    await backend.get('/v1/aircraft/4d20f6', 404);
  });

  it('is still served after a restart, with a feed switched off, and by a Worker with no import key', async () => {
    for (let m = 0; m <= 20; m++) {
      const nowMs = T0 + m * MIN + 1000;
      await backend.tick(nowMs, replies([heard.at(m)].filter(Boolean), nowMs));
    }
    assert.equal((await backend.get('/v1/aircraft/400001/flights?archive=1')).flights[0].source, undefined);
    await restart({});
    // adsb.fi is off now: what it gave is withheld. The archive is adsb.lol's database, not a feed.
    assert.notEqual((await backend.get('/health')).last_tick?.withheld_to_ms ?? 'none', null);
    const own = await backend.get('/v1/aircraft/400001/flights?archive=1');
    assert.deepEqual([own.count, own.archive.count], [0, 0]);
    const list = await backend.get('/v1/aircraft/4d20f6/flights?archive=1');
    assert.deepEqual(list.flights.map((l) => l.id), [CROSSING, '4d20f6-1798156802000']);
    assert.equal((await backend.get(`/v1/flights/${CROSSING}`)).points.length, fixture('v1_flight_archive').points.length);
    assert.equal((await backend.get('/v1/archive')).count, 2);
    // Without the key the import route is not there at all.
    const gone = await post('{}', { 'x-archive-key': KEY });
    assert.equal(gone.status, 404);
    assert.deepEqual(await gone.json(), { error: 'not found' });
    assert.equal((await remove('2026-12-26')).status, 404);
  });

  it('deletes an imported day with the key, and only that day', async () => {
    await restart({ ARCHIVE_IMPORT_KEY: KEY });
    assert.equal((await remove('2026-12-26', 'not-it')).status, 403);
    assert.equal((await backend.fetch('/v1/archive/days/2026-12-26', { headers: { 'x-archive-key': KEY } })).status, 405);
    assert.equal((await remove('boxing-day')).status, 400);
    assert.equal((await backend.get('/v1/archive')).count, 2);
    const done = await remove('2026-12-26');
    assert.deepEqual([done.status, await done.json()], [200, { day: '2026-12-26', deleted: 1, listed: true }]);
    const days = await backend.get('/v1/archive');
    assert.deepEqual([days.count, days.from, days.to], [1, '2026-12-25', '2026-12-25']);
    const list = await backend.get('/v1/aircraft/4d20f6/flights?archive=1');
    assert.deepEqual(list.flights.map((l) => l.id), ['4d20f6-1798156802000']);
    await backend.get(`/v1/flights/${CROSSING}`, 404);
    assert.equal((await backend.get('/v1/flights/4d20f6-1798156802000')).points.length > 10, true);
    // Again changes nothing, and the day can be loaded once more.
    assert.deepEqual(await (await remove('2026-12-26')).json(), { day: '2026-12-26', deleted: 0, listed: false });
    assert.equal(load('2026-12-26').status, 0);
    assert.equal((await backend.get('/v1/archive')).count, 2);
    assert.equal((await backend.get(`/v1/flights/${CROSSING}`)).flight.source, 'adsb.lol archive');
  });
});
