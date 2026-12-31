// The map at a past moment, end to end: the tiles are made from what the Worker heard and from
// adsb.lol's archive, a few pieces at a time as the cron does, and /v1/playback serves them.
//
//   400001 BAW1    heard by this backend, Heathrow to Edinburgh, 28 December from 09:03
//   4d20f6 VJT861  in the two real trace files of backend/tests/fixtures/archive: over the
//                  United States as 26 December began, and landed at Centennial at 01:11
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { AIRPORTS, MIN, aircraft, flight, replies, taxi } from '../lib/feed.mjs';
import { fixture, sameShape } from '../lib/shape.mjs';
import { Backend, E2E_DIR } from '../lib/workerd.mjs';

const BACKEND = path.join(E2E_DIR, '..', 'backend');
const KEY = 'e2e-import-key';
const STEP = 15 * MIN;
const T0 = Date.UTC(2026, 11, 28, 9, 0, 0);
const MIDNIGHT = Date.UTC(2026, 11, 26);
const EGPH = [55.95, -3.3725];

const dir = mkdtempSync(path.join(tmpdir(), 'skytrace-e2e-playback-'));
const out = path.join(dir, 'archive-out');
const replay = { SKYTRACE_REPLAY: '1', SKYTRACE_REPLAY_START_MS: String(T0 - 5000), ARCHIVE_IMPORT_KEY: KEY };
const backend = new Backend({ bundle: 'replay', dir, vars: { ...replay, PERMITTED_FEEDS: 'adsb.fi,opensky' } });
const baw1 = aircraft({ hex: '400001', callsign: 'BAW1', reg: 'G-AAAA', type: 'A320', phases: [[0, 2, taxi(AIRPORTS.EGLL, 0)], [3, 60, flight(AIRPORTS.EGLL, EGPH, 3, 60, 30000)], [61, 66, taxi(EGPH, 60)]] });

function sh(cmd, argv, env = {}) {
  const done = spawnSync(cmd, argv, { cwd: BACKEND, encoding: 'utf8', env: { ...process.env, ...env } });
  if (done.error) throw done.error;
  assert.equal(done.status, 0, done.stderr);
}

function importDay(day) {
  const release = `v${day.replaceAll('-', '.')}-planes-readsb-prod-0`;
  const from = path.join(BACKEND, 'tests', 'fixtures', 'archive', day);
  sh(path.join(BACKEND, 'target', 'release', 'skytrace-archive'), ['--day', day, '--release', release, '--out', out, '--carry', path.join(out, 'carry.json'), '--dir', from]);
}
const load = (day) => sh('sh', ['scripts/archive-load.sh', path.join(out, day), backend.base], { ARCHIVE_IMPORT_KEY: KEY });

async function restart(vars) {
  await backend.stop();
  backend.vars = { ...replay, ...vars };
  await backend.start();
}

/** Does `pieces` of the work. True when there is more. */
async function make(pieces) {
  const res = await backend.fetch('/replay/tiles', { method: 'POST', body: JSON.stringify({ pieces }) });
  assert.equal(res.status, 200);
  return (await res.json()).more;
}
async function makeAll() {
  while (await make(500));
}

const step = (at, query = '') => backend.fetch(`/v1/playback/${at}${query}`);
const sources = async () => (await backend.get('/v1/playback')).sources.map((s) => [s.source, s.from_ms, s.to_ms]);

describe('playback', () => {
  before(async () => {
    sh('cargo', ['build', '--release', '--features', 'import', '--bin', 'skytrace-archive']);
    await backend.start();
  });
  after(async () => {
    await backend.stop();
    rmSync(dir, { recursive: true, force: true });
  });

  it('has nothing to play before anything was heard, and says so', async () => {
    const none = await backend.get('/v1/playback');
    assert.deepEqual([none.step_ms, none.from_ms, none.to_ms, none.holes, none.sources, 'archive' in none], [STEP, null, null, [], [], false]);
    const res = await step(T0);
    assert.deepEqual([res.status, res.headers.get('cache-control')], [404, 'no-store']);
    assert.match((await res.json()).error, /\/v1\/playback says what is/);
    for (const bad of [`/v1/playback/${T0 + 1}`, '/v1/playback/noon', `/v1/playback/${T0}?bbox=1,2,3`, `/v1/playback/${T0}?one_in=none`]) assert.equal((await backend.fetch(bad)).status, 400, bad);
  });

  it('serves a step once all of it is made, a restart in the middle of the work included', async () => {
    for (let m = 0; m <= 66; m++) {
      const nowMs = T0 + m * MIN + 1000;
      await backend.tick(nowMs, replies([baw1.at(m)].filter(Boolean), nowMs));
    }
    assert.equal(await make(2), true, 'more than two pieces of work');
    assert.equal((await step(T0)).status, 404, 'no step is served in part');
    await restart({ PERMITTED_FEEDS: 'adsb.fi,opensky' });
    await makeAll();
    const period = await backend.get('/v1/playback');
    // The step of 10:00 ends at 10:15, which has not come.
    assert.deepEqual([period.from_ms, period.to_ms, period.holes, period.complete], [T0, T0 + 4 * STEP, [], true]);
    assert.deepEqual(await sources(), [['skytrace', T0, T0 + 4 * STEP]]);

    const res = await step(T0 + STEP, '?bbox=-10,45,10,60');
    assert.deepEqual([res.status, res.headers.get('cache-control'), res.headers.get('access-control-allow-origin')], [200, 'public, max-age=86400', '*']);
    const body = await res.json();
    assert.deepEqual([body.from_ms, body.to_ms, body.bbox, body.one_in, body.count, 'archive' in body], [T0 + STEP, T0 + 2 * STEP, [-10, 45, 10, 60], 1, 1, false]);
    const [track] = body.tracks;
    const [leg] = (await backend.get('/v1/aircraft/400001/flights')).flights;
    assert.deepEqual([track.icao, track.flight, track.callsign, track.type, track.source, 'reg' in track], ['400001', leg.id, 'BAW1', 'A320', 'skytrace', false]);
    // From the step's first second to its last, and where the aircraft was then.
    const [first, last] = [track.points[0], track.points.at(-1)];
    assert.deepEqual([first[0], last[0]], [0, STEP / 1000]);
    const at = baw1.at(15);
    assert.ok(Math.abs(first[1] - at.pos[0]) < 0.02 && Math.abs(first[2] - at.pos[1]) < 0.02, JSON.stringify([first, at.pos]));
    // Nothing of it over the Pacific.
    assert.equal((await (await step(T0 + STEP, '?bbox=170,-10,-170,10')).json()).count, 0);
  });

  it("plays adsb.lol's archive beside it, with its notice", async () => {
    importDay('2026-12-25');
    importDay('2026-12-26');
    load('2026-12-25');
    load('2026-12-26');
    await makeAll();
    const period = await backend.get('/v1/playback');
    sameShape(period, fixture('v1_playback'), 'v1_playback');
    assert.match(period.archive.notice, /adsb\.lol.*Open Database License/);
    assert.deepEqual([period.to_ms, period.complete], [T0 + 4 * STEP, true]);
    // From the landing at Centennial to the first thing this backend heard there is nothing.
    assert.deepEqual(period.holes.at(-1), { from_ms: MIDNIGHT + 5 * STEP, to_ms: T0 });
    const res = await step(MIDNIGHT);
    assert.equal(res.headers.get('cache-control'), 'public, max-age=2592000');
    const body = await res.json();
    sameShape(body, fixture('v1_playback_step'), 'v1_playback_step');
    assert.deepEqual(body.tracks.map((t) => [t.icao, t.callsign, t.type, t.source, t.flight]), [['4d20f6', 'VJT861', 'GLEX', 'adsb.lol archive', '4d20f6-1798242037000']]);
    assert.equal((await backend.get(`/v1/flights/${body.tracks[0].flight}`)).flight.callsign, 'VJT861');
    assert.equal(body.archive.licence, 'ODbL-1.0');
  });

  it('goes on answering the rest while more is asked of it than it makes', async () => {
    const asked = Array.from({ length: 40 }, (_, i) => step(MIDNIGHT, `?bbox=${-170 + i},0,${-60 + i},60`));
    const started = performance.now();
    assert.equal((await backend.get('/health')).ok, true);
    const health = performance.now() - started;
    const replied = await Promise.all(asked);
    const count = (status) => replied.filter((r) => r.status === status).length;
    assert.equal(count(200) + count(429), 40);
    assert.ok(count(200) >= 5 && count(429) >= 5, `${count(200)} made, ${count(429)} told to come back`);
    assert.ok(replied.filter((r) => r.status === 429).every((r) => r.headers.get('retry-after') === '1' && r.headers.get('cache-control') === 'no-store'));
    // It did not wait for the 40: their turns alone are over a second.
    assert.ok(health < 1000, `/health took ${health.toFixed(0)} ms`);
  });

  it('withholds what a switched-off feed gave, and not the archive', async () => {
    await restart({});
    assert.deepEqual((await sources()).map(([source]) => source), ['adsb.lol archive']);
    assert.equal((await step(T0 + STEP)).status, 404);
    assert.equal((await step(MIDNIGHT)).status, 200);
    // Switched on again, it is all there again.
    await restart({ PERMITTED_FEEDS: 'adsb.fi,opensky' });
    await makeAll();
    assert.deepEqual((await sources()).map(([source]) => source), ['adsb.lol archive', 'skytrace']);
    assert.equal((await (await step(T0 + STEP)).json()).count, 1);
  });

  it('forgets a day of the archive that was deleted, and makes it again when it is loaded again', async () => {
    const res = await backend.fetch('/v1/archive/days/2026-12-26', { method: 'DELETE', headers: { 'x-archive-key': KEY } });
    assert.equal(res.status, 200);
    await makeAll();
    assert.equal((await step(MIDNIGHT)).status, 404);
    load('2026-12-26');
    await makeAll();
    assert.equal((await (await step(MIDNIGHT)).json()).count, 1);
  });
});
