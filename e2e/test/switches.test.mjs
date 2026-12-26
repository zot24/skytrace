// The feed switches, on a real database: `PERMITTED_FEEDS` and `DISABLED_FEEDS` stop the
// calls to a feed and withhold what it gave, and nothing is deleted.
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, describe, it } from 'node:test';
import { AIRPORTS, MIN, aircraft, flight, park, replies, taxi } from '../lib/feed.mjs';
import { Backend } from '../lib/workerd.mjs';

const T0 = Date.UTC(2026, 10, 12, 9, 0, 0);
const { EGLL, EGBB } = AIRPORTS;
const EGPH = [55.95, -3.3725];
const STAND = [EGBB[0], EGBB[1] + 0.01];

const fleet = [
  aircraft({ hex: '400001', callsign: 'BAW1', reg: 'G-AAAA', type: 'A320', phases: [[0, 2, taxi(EGLL, 0)], [3, 50, flight(EGLL, EGPH, 3, 50, 30000)], [51, 53, taxi(EGPH, 50)]] }),
  aircraft({ hex: '400003', callsign: 'RYR3', reg: 'EI-CCC', type: 'B738', phases: [[0, 60, park(STAND)]] }),
  // Takes off after adsb.fi is switched off.
  aircraft({ hex: '400005', callsign: 'EZY5', reg: 'G-EEEE', type: 'A319', phases: [[24, 26, taxi(EGLL, 24)], [27, 60, flight(EGLL, EGPH, 27, 70, 30000)]] }),
];

const dir = mkdtempSync(path.join(tmpdir(), 'skytrace-e2e-switch-'));
const replay = { SKYTRACE_REPLAY: '1', SKYTRACE_REPLAY_START_MS: String(T0 - 5000) };
const backend = new Backend({ bundle: 'replay', dir, vars: { ...replay, PERMITTED_FEEDS: 'adsb.fi,opensky' } });

async function run(from, to) {
  for (let m = from; m <= to; m++) {
    const nowMs = T0 + m * MIN + 1000;
    await backend.tick(nowMs, replies(fleet.map((a) => a.at(m)).filter(Boolean), nowMs));
  }
}

async function restart(vars) {
  await backend.stop();
  backend.vars = { ...replay, ...vars };
  await backend.start();
}

/** What the routes serve of the two aircraft heard before the switch. */
async function served() {
  const live = (await backend.get('/v1/aircraft')).aircraft;
  const history = await backend.get(`/v1/aircraft/400001/history?from=${T0}&to=${T0 + 80 * MIN}`);
  return {
    sources: [...new Set(live.map((a) => a.src))].sort(),
    legs: (await backend.get('/v1/aircraft/400001/flights')).flights.map((l) => l.id),
    track: history.segments.length,
    trackFrom: Math.min(...history.segments.map((seg) => seg.started_ms)),
    parked: (await backend.get('/v1/stationary')).stays.map((s) => s.icao),
    stays: (await backend.get('/v1/aircraft/400003')).stays.length,
    departures: (await backend.get('/v1/airports/LHR/board')).departures.map((l) => l.callsign).sort(),
  };
}

describe('the feed switches', () => {
  /** What the start that switched the feeds off withheld up to. */
  let withheldTo;

  after(async () => {
    await backend.stop();
    rmSync(dir, { recursive: true, force: true });
  });

  it('serves every feed that is permitted', async () => {
    await backend.start();
    await run(0, 20);
    const tick = (await backend.get('/health')).last_tick;
    assert.deepEqual([tick.feeds_off, tick.feeds_unpermitted, tick.feeds_unknown, tick.withheld_to_ms], [[], [], [], null]);
    const now = await served();
    assert.equal(now.legs.length, 1);
    assert.ok(now.track >= 1 && now.stays >= 1);
    assert.deepEqual([now.parked, now.departures], [['400003'], ['BAW1']]);
  });

  it('with no permission asks adsb.fi and OpenSky nothing and withholds what they gave', async () => {
    await restart({});
    await run(21, 40);
    const health = await backend.get('/health');
    const tick = health.last_tick;
    assert.deepEqual(tick.feeds_off, ['opensky', 'adsb.fi']);
    assert.deepEqual(tick.feeds_unpermitted, ['opensky', 'adsb.fi']);
    // The start knows adsb.fi's last hour, so everything up to now is withheld.
    assert.ok(tick.withheld_to_ms >= T0 + 20 * MIN && tick.withheld_to_ms <= T0 + 23 * MIN, String(tick.withheld_to_ms));
    const sources = (await backend.get('/v1/sources')).sources;
    const fi = sources.find((s) => s.src === 'adsb.fi');
    assert.equal(fi.off, true);
    assert.ok(fi.last_ok_ms === null || fi.last_ok_ms <= T0 + 21 * MIN, 'no call to adsb.fi after the restart');
    // The aircraft are live from adsb.lol alone. The leg, track and stay that adsb.fi's
    // fixes were part of are not served. The leg that began afterwards is, and so is the
    // track flown since the start, which holds adsb.lol's fixes only: a start withholds up
    // to itself and not a minute more, or every leg first heard in that minute stays hidden.
    const now = await served();
    assert.deepEqual(now.sources, ['adsb.lol']);
    assert.deepEqual([now.legs, now.parked, now.stays], [[], [], 0]);
    assert.equal(now.track, 1);
    assert.ok(now.trackFrom > tick.withheld_to_ms && now.trackFrom <= T0 + 22 * MIN, String(now.trackFrom));
    assert.deepEqual(now.departures, ['EZY5']);
    withheldTo = tick.withheld_to_ms;
  });

  it('started again with the feeds still off, withholds no more than before', async () => {
    // The hours say only that adsb.fi gave a fix between 09:00 and 10:00. A start that knew
    // no more withheld up to itself, and with that the leg begun since the
    // feeds went off, under adsb.lol alone. (The track in memory ends with the process.)
    await restart({});
    assert.deepEqual((await backend.get('/v1/airports/LHR/board')).departures.map((l) => l.callsign), ['EZY5'], 'before the first tick');
    await run(41, 43);
    const tick = (await backend.get('/health')).last_tick;
    assert.deepEqual(tick.feeds_off, ['opensky', 'adsb.fi']);
    assert.equal(tick.withheld_to_ms, withheldTo);
    const now = await served();
    assert.deepEqual([now.legs, now.parked, now.stays], [[], [], 0]);
    assert.deepEqual(now.departures, ['EZY5']);
    assert.ok(now.track >= 1 && now.trackFrom > withheldTo, String(now.trackFrom));
  });

  it('switches every feed off for a name it does not know', async () => {
    await restart({ PERMITTED_FEEDS: 'adsb.fi,opensky', DISABLED_FEEDS: 'adsb.fy' });
    await run(44, 45);
    const tick = (await backend.get('/health')).last_tick;
    assert.deepEqual(tick.feeds_off, ['opensky', 'adsb.fi', 'adsb.lol', 'flyitaly']);
    assert.deepEqual(tick.feeds_unknown, ['adsb.fy']);
    assert.equal((await backend.get('/v1/aircraft')).count, 0);
  });

  it('serves it all again once the feeds are permitted: nothing was deleted', async () => {
    await restart({ PERMITTED_FEEDS: 'adsb.fi,opensky' });
    await run(46, 47);
    const now = await served();
    assert.equal(now.legs.length, 1);
    assert.ok(now.track >= 1 && now.stays >= 1);
    assert.deepEqual(now.departures, ['BAW1', 'EZY5']);
    assert.deepEqual(now.sources, ['adsb.fi', 'adsb.lol'].filter((s) => now.sources.includes(s)));
    assert.equal((await backend.get('/health')).last_tick.withheld_to_ms, null);
  });
});
