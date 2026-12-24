import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { parseTraffic } from '../src/traffic.ts';
import { queryPath } from '../src/geo.ts';
import { fallbackPaths, hitsFromLookups, hitsFromSearch } from '../src/search.ts';
import { latestFlight, parseHistory } from '../src/flight.ts';

// Replies the backend itself wrote: its `contract` test fails when one changes, until the files in
// contract/fixtures are written again. A field the backend renames then fails here.
const fixture = (name: string): unknown => JSON.parse(readFileSync(new URL(`../contract/fixtures/${name}.json`, import.meta.url), 'utf8'));

test('contract: /v2/point gives live rows, and parked ones with since when', () => {
  const now = 1_795_826_476_001;
  const live = parseTraffic(fixture('v2_point'), now);
  assert.equal(live.length, 8);
  const baw = live.find((c) => c.hex === '40649f')!;
  assert.deepEqual([baw.callsign, baw.reg, baw.type, baw.category, baw.ground, baw.alt, baw.parked], ['BAW5GU', 'G-EUYK', 'A320', 'A3', true, 0, false]);
  const jet = live.find((c) => c.hex === '408102')!;
  assert.deepEqual([jet.callsign, jet.alt, jet.gs, jet.track, jet.vrate, jet.ground], ['GGVII', 24550, 408, 270.3, -3392, false]);
  assert.equal(jet.fixAt, now - 105);

  const later = 1_795_826_716_001;
  const parked = parseTraffic(fixture('v2_point_parked'), later);
  assert.deepEqual(parked.map((c) => [c.hex, c.parked, c.ground]), [['40649f', true, true], ['4081bc', true, true]]);
  assert.deepEqual([parked[0]!.lat, parked[0]!.lon, parked[0]!.parkedSince, parked[0]!.fixAt], [51.472914, -0.480347, 1_795_826_475_371, later - 240_630]);
});

test('contract: /v2/hex gives the one aircraft a lookup asked for', () => {
  const now = 1_795_826_476_001;
  const [hit] = hitsFromLookups([fixture('v2_hex')], now);
  assert.equal(hit!.state, 'live');
  const c = hit!.craft;
  assert.deepEqual([c.hex, c.callsign, c.reg, c.type, c.alt, c.gs, c.track, c.vrate], ['4ca6fb', 'RYR922', 'EI-DYX', 'B738', 32650, 484.5, 102.5, -1024]);
});

test('contract: /v1/aircraft rows are read for a wide view', () => {
  const now = 1_795_826_481_001;
  const crafts = parseTraffic(fixture('v1_aircraft'), now);
  assert.deepEqual(crafts.map((c) => c.hex), ['4ca001', '4ca002', '4ca003']);
  const c = crafts[0]!;
  assert.deepEqual([c.callsign, c.reg, c.type, c.lat, c.lon, c.alt, c.ground, c.gs, c.track, c.fixAt], ['EIN1AB', 'EI-DVM', 'A320', 53, -6, 9000, false, 250, 95, now - 1000]);
});

test('contract: /v1/search gives a live aircraft and a parked one', () => {
  const now = 1_795_826_716_001;
  const [live, parked] = hitsFromSearch(fixture('v1_search'), now);
  assert.deepEqual([live!.state, live!.ageS, live!.via], ['live', 0, '']);
  assert.deepEqual([live!.craft.hex, live!.craft.callsign, live!.craft.alt, live!.craft.gs, live!.craft.track, live!.craft.parked], ['4ca000', 'BAW5GU', 30000, 450, 90, false]);
  assert.deepEqual([parked!.state, parked!.ageS], ['parked', 240.6]);
  const c = parked!.craft;
  assert.deepEqual([c.hex, c.reg, c.type, c.category, c.lat, c.lon, c.alt, c.ground, c.parked, c.parkedSince], ['40649f', 'G-EUYK', 'A320', 'A3', 51.472914, -0.480347, 0, true, true, 1_795_826_475_371]);
});

test('contract: /v1/aircraft/{icao}/history gives the stays and the flight', () => {
  const history = parseHistory(fixture('v1_history'))!;
  assert.deepEqual(history.stays, [{ started: 1_799_982_000_000, ended: 1_799_999_940_000, ground: true }]);
  assert.equal(history.points.length, 47);
  assert.equal(Math.max(...history.points.map((p) => p.alt)), 36000);
  const flight = latestFlight(history)!;
  assert.deepEqual([flight.times.takeoff, flight.times.landed, flight.times.ended], [1_800_000_060_000, 1_800_007_500_000, true]);
});

test('contract: the paths the app builds are the ones the backend routes', () => {
  const listed = (JSON.parse(readFileSync(new URL('../contract/urls.json', import.meta.url), 'utf8')) as { web: string[] }).web;
  const built = [
    queryPath({ kind: 'point', lat: 51.47, lon: -0.45, radiusNm: 10 }),
    queryPath({ kind: 'bbox', bbox: [-12.3, 35.1, 30.5, 60.2] }),
    queryPath({ kind: 'bbox', bbox: null }),
    ...fallbackPaths('4ca6fb'),
    ...fallbackPaths('g-euyk'),
  ];
  // The last two, search and history, are written inline in searchbox.ts and main.ts.
  assert.deepEqual(built, listed.slice(0, -2));
});
