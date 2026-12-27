import { test } from 'node:test';
import assert from 'node:assert/strict';
import { apiBase, cleanBase, DEFAULT_API, isFeedHost, isLocal } from '../src/config.ts';
import { angleBetween, bearing, deadReckon, distanceNm, queryPath, viewQuery } from '../src/geo.ts';
import { categoryKind, groupOf, kindFor } from '../src/kinds.ts';
import { altitudeRgb, bandOf } from '../src/altitude.ts';
import { cellFor, declutter, GROUND_FULL_ZOOM, groundScale, thinGround } from '../src/declutter.ts';
import { heldUntil, nextDelay, retryAfterSeconds, waitBefore } from '../src/poll.ts';
import { formatLink, parseLink } from '../src/link.ts';
import { ageText, compass, rateText } from '../src/format.ts';

test('api base: query beats build value beats default', () => {
  assert.equal(apiBase('', undefined), DEFAULT_API);
  assert.equal(apiBase('', 'https://b.example/'), 'https://b.example');
  // The backend's own build: the page reads the origin that served it.
  assert.equal(apiBase('', 'self', false, 'https://own.example'), 'https://own.example');
  assert.equal(apiBase('?api=http://127.0.0.1:8789', 'self', false, 'https://own.example'), 'http://127.0.0.1:8789');
  assert.equal(apiBase('', 'self', false, 'null'), DEFAULT_API);
  assert.equal(apiBase('?api=http://127.0.0.1:8789/', 'https://b.example'), 'http://127.0.0.1:8789');
  assert.equal(apiBase('?api=javascript:alert(1)', 'https://b.example'), 'https://b.example');
  assert.equal(apiBase('?api=nonsense', ''), DEFAULT_API);
});

test('api base: a link cannot name a backend on another machine', () => {
  // The app sends the backend where the map is, so only a local one is taken from a link.
  for (const far of ['https://evil.example', 'http://192.168.1.10:8789', 'https://localhost.evil.example', 'https://test', 'http://127.0.0.1.evil.example']) {
    assert.equal(apiBase(`?api=${encodeURIComponent(far)}`, 'https://b.example'), 'https://b.example', far);
    assert.equal(isLocal(far), false, far);
  }
  for (const near of ['http://localhost:8789', 'http://127.0.0.1:8789', 'http://[::1]:8789', 'http://backend.test', 'http://api.localhost:3000']) {
    assert.equal(apiBase(`?api=${encodeURIComponent(near)}`, 'https://b.example'), near, near);
  }
  // `npm run dev` takes any.
  assert.equal(apiBase('?api=https://staging.example', undefined, true), 'https://staging.example');
  // An ADS-B feed is never the backend: not from a link, not from the build, not under `npm run dev`.
  for (const feed of ['https://api.adsb.lol', 'https://opendata.adsb.fi/api', 'https://api.airplanes.live', 'https://opensky-network.org/api', 'https://api.flyitalyadsb.com', 'https://API.ADSB.LOL.']) {
    assert.equal(isFeedHost(feed), true, feed);
    assert.equal(apiBase(`?api=${encodeURIComponent(feed)}`, undefined, true), DEFAULT_API, feed);
    assert.equal(apiBase('', feed), DEFAULT_API, feed);
    assert.equal(apiBase(`?api=${encodeURIComponent(feed)}`, 'https://b.example', true), 'https://b.example', feed);
  }
  for (const own of [DEFAULT_API, 'https://notadsb.lol.example', 'http://127.0.0.1:8789', 'https://sky.example/adsb.lol']) assert.equal(isFeedHost(own), false, own);
});

test('api base drops credentials, query and fragment', () => {
  assert.equal(cleanBase('https://u:p@x.example'), null);
  assert.equal(cleanBase('https://x.example/base/?a=1#h'), 'https://x.example/base');
});

test('distance and bearing', () => {
  // Barcelona to Madrid is about 261 nm.
  const d = distanceNm(41.2974, 2.0833, 40.4719, -3.5626);
  assert.ok(Math.abs(d - 261) < 3, String(d));
  assert.ok(Math.abs(bearing(0, 0, 1, 0) - 0) < 1e-9);
  assert.ok(Math.abs(bearing(0, 0, 0, 1) - 90) < 1e-9);
  assert.equal(angleBetween(350, 10), 20);
  assert.equal(angleBetween(90, 270), 180);
});

test('dead reckoning moves along the track', () => {
  const p = deadReckon(0, 0, 360, 90, 60); // 6 nm east
  assert.ok(Math.abs(p.lon - 0.1) < 1e-6 && Math.abs(p.lat) < 1e-9);
  assert.deepEqual(deadReckon(10, 10, 0, 90, 60), { lat: 10, lon: 10 });
  const wrap = deadReckon(0, 179.99, 600, 90, 60);
  assert.ok(wrap.lon < -179.8);
});

test('a city view asks for a point, a continent for a box, the world for everything', () => {
  const city = viewQuery({ west: 1.5, south: 41.0, east: 2.7, north: 41.6 });
  assert.equal(city.kind, 'point');
  if (city.kind === 'point') {
    assert.ok(city.radiusNm <= 250 && city.radiusNm % 5 === 0);
    assert.equal(queryPath(city), `/v2/point/41.30/2.10/${city.radiusNm}`);
  }
  const europe = viewQuery({ west: -12, south: 35, east: 30, north: 60 });
  assert.deepEqual(europe, { kind: 'bbox', bbox: [-12, 35, 30, 60] });
  assert.equal(queryPath(europe), '/v1/aircraft?bbox=-12,35,30,60');
  assert.equal(queryPath(viewQuery({ west: -200, south: -70, east: 200, north: 80 })), '/v1/aircraft');
});

test('a box across the antimeridian keeps west greater than east', () => {
  const q = viewQuery({ west: 150, south: -40, east: 200, north: 10 });
  assert.deepEqual(q, { kind: 'bbox', bbox: [150, -40, -160, 10] });
});

test('a small pan keeps the same point query', () => {
  const a = viewQuery({ west: 1.5, south: 41.0, east: 2.7, north: 41.6 });
  const b = viewQuery({ west: 1.502, south: 41.001, east: 2.702, north: 41.601 });
  assert.deepEqual(a, b);
});

test('kind from type code, then category', () => {
  assert.equal(kindFor('B77W', ''), 'wide');
  assert.equal(kindFor('a320', 'A7'), 'narrow');
  assert.equal(kindFor('E75L', ''), 'regional');
  assert.equal(kindFor('GLF6', ''), 'bizjet');
  assert.equal(kindFor('AT76', ''), 'turboprop');
  assert.equal(kindFor('C172', ''), 'light');
  assert.equal(kindFor('EC35', ''), 'heli');
  assert.equal(kindFor('', 'A7'), 'heli');
  assert.equal(kindFor('ZZZZ', 'A5'), 'wide');
  assert.equal(kindFor('TWR', 'C0'), 'vehicle');
  assert.equal(kindFor(null, null), 'unknown');
  assert.equal(categoryKind('b2'), 'balloon');
  assert.equal(groupOf('regional'), 'airliner');
  assert.equal(groupOf('vehicle'), 'other');
});

test('altitude ramp and bands', () => {
  assert.deepEqual(altitudeRgb(-500), [0x7c, 0xf2, 0x9a]);
  assert.deepEqual(altitudeRgb(10_000), [0x35, 0xd6, 0xf0]);
  assert.deepEqual(altitudeRgb(60_000), [0xd0, 0x8c, 0xff]);
  const mid = altitudeRgb(5_000);
  assert.ok(mid[0] > 0x35 && mid[0] < 0x7c);
  assert.equal(bandOf(true, 0), 'ground');
  assert.equal(bandOf(false, 9_999), 'low');
  assert.equal(bandOf(false, 10_000), 'mid');
  assert.equal(bandOf(false, 38_000), 'high');
});

test('declutter keeps one icon per cell, in priority order', () => {
  const xy = [5, 5, 8, 8, 30, 5, 31, 6, 5, 40];
  const out = new Uint8Array(5);
  assert.equal(declutter(xy, 5, 20, out), 3);
  assert.deepEqual(Array.from(out), [1, 0, 1, 0, 1]);
  assert.equal(cellFor(8, 5000), 0);
  assert.equal(cellFor(2, 100), 0);
  assert.ok(cellFor(2, 5000) > cellFor(5.5, 5000));
});

test('an apron keeps the icons that fit, the first in line first, and shrinks them until the stands are apart', () => {
  // A queue on a taxiway 10 px apart, then one alone, then one a hair inside the gap of a kept icon.
  const xy = [100, 100, 110, 100, 120, 100, 130, 100, 300, 100, 100, 119];
  const out = new Uint8Array(6);
  assert.equal(thinGround(xy, 6, 20, out), 3);
  assert.deepEqual(Array.from(out), [1, 0, 1, 0, 1, 0]);
  // No two kept icons are closer than the gap, across cell borders too.
  const many = Array.from({ length: 400 }, (_, i) => (i * (i % 2 ? 7919 : 104729)) % 211);
  const kept = new Uint8Array(200);
  thinGround(many, 200, 17, kept);
  for (let a = 0; a < 200; a++) for (let b = a + 1; b < 200; b++) {
    if (kept[a] && kept[b]) assert.ok(Math.hypot(many[a * 2]! - many[b * 2]!, many[a * 2 + 1]! - many[b * 2 + 1]!) >= 17, `${a} and ${b}`);
  }
  assert.ok(kept.reduce((n, v) => n + v, 0) >= 10);
  assert.equal(groundScale(9), 0.6);
  assert.equal(groundScale(11), 0.6);
  assert.ok(groundScale(12) > groundScale(11) && groundScale(13) > groundScale(12));
  assert.equal(groundScale(GROUND_FULL_ZOOM), 1);
  assert.equal(groundScale(18), 1);
});

test('poll backs off, caps, and honours Retry-After', () => {
  assert.equal(nextDelay(0, 5000), 5000);
  assert.equal(nextDelay(1, 5000), 3000);
  assert.equal(nextDelay(3, 5000), 12_000);
  assert.equal(nextDelay(30, 5000), 60_000);
  assert.equal(nextDelay(1, 5000, 120), 120_000);
  assert.equal(nextDelay(0, 5000, 30), 30_000);
  assert.equal(retryAfterSeconds('17'), 17);
  assert.equal(retryAfterSeconds('Wed, 21 Oct 2026 07:28:00 GMT'), null);
  assert.equal(retryAfterSeconds(null), null);
});

test('a map move does not ask ahead of Retry-After or a backoff', () => {
  const now = 1_000_000;
  // A 429 with Retry-After: 300 came 2 s ago. Panning asks for a poll at once.
  const hold = heldUntil(now - 2000, 300);
  assert.equal(hold, now + 298_000);
  assert.equal(waitBefore(0, now, now - 2000, 1, hold), 298_000);
  // Without the header: the 3 s backoff from the failed request, then at least 1 s between requests.
  assert.equal(heldUntil(now, null), 0);
  assert.equal(waitBefore(0, now, now - 2000, 1, 0), 1000);
  assert.equal(waitBefore(0, now, now - 200, 0, 0), 800);
  assert.equal(waitBefore(5000, now, now - 200, 0, 0), 5000);
  // The header is capped at 10 minutes, as in nextDelay.
  assert.equal(heldUntil(now, 86_400), now + 600_000);
});

test('links round-trip and reject junk', () => {
  const link = { zoom: 9.5, lat: 41.3, lon: 2.08, aircraft: '3420cc' };
  assert.equal(formatLink(link), '#9.50/41.3000/2.0800/ac/3420cc');
  assert.deepEqual(parseLink(formatLink(link)), link);
  assert.deepEqual(parseLink('#6.00/40.6400/-73.7800/apt/kjfk'), { zoom: 6, lat: 40.64, lon: -73.78, airport: 'KJFK' });
  assert.deepEqual(parseLink('#ac/ABC123'), { aircraft: 'abc123' });
  assert.deepEqual(parseLink('#99/400/2/ac/<script>'), {});
  assert.deepEqual(parseLink(''), {});
  assert.equal(formatLink({}), '#');
});

test('links: a flight leg, a callsign, statistics and emergencies', () => {
  const view = { zoom: 5, lat: 46.5, lon: 1 };
  const leg = { ...view, flight: '4ca6fb-1800000000000' };
  assert.equal(formatLink(leg), '#5.00/46.5000/1.0000/flight/4ca6fb-1800000000000');
  assert.deepEqual(parseLink(formatLink(leg)), leg);
  assert.deepEqual(parseLink('#/flight/4CA6FB-1800000000000'), { flight: '4ca6fb-1800000000000' });
  assert.deepEqual(parseLink('#flight/~2a0001-1800000000000'), { flight: '~2a0001-1800000000000' });
  for (const bad of ['#flight/4ca6fb', '#flight/4ca6fb-', '#flight/4ca6fb-12x', '#flight/zzzzzz-1800000000000', '#flight/4ca6fb-1800000000000-1']) assert.deepEqual(parseLink(bad), {}, bad);

  assert.equal(formatLink({ ...view, callsign: 'BA117' }), '#5.00/46.5000/1.0000/cs/BA117');
  assert.deepEqual(parseLink('#cs/ba117'), { callsign: 'BA117' });
  assert.deepEqual(parseLink('#cs/ba%20117'), { callsign: 'BA117' });
  assert.deepEqual(parseLink('#cs/EZY12KP'), { callsign: 'EZY12KP' });
  for (const bad of ['#cs/', '#cs/A', '#cs/ABCDEFGHI', '#cs/%E0%A4%A']) assert.deepEqual(parseLink(bad), {}, bad);

  assert.equal(formatLink({ view: 'stats' }), '#/stats');
  assert.deepEqual(parseLink('#/stats'), { view: 'stats' });
  assert.deepEqual(parseLink('#3.50/47.0000/8.0000/alerts'), { zoom: 3.5, lat: 47, lon: 8, view: 'alerts' });
  assert.deepEqual(parseLink('#stats/extra'), { view: 'stats' });
  assert.deepEqual(parseLink('#nonsense'), {});
  // The examples in README.md, which the Android app's links follow.
  assert.deepEqual(parseLink('#11.00/41.3000/2.0800/ac/3420cc'), { zoom: 11, lat: 41.3, lon: 2.08, aircraft: '3420cc' });
  assert.deepEqual(parseLink('#/ac/3420cc'), { aircraft: '3420cc' });
  assert.deepEqual(parseLink('#/ac/~2A0001'), { aircraft: '~2a0001' });
  assert.deepEqual(parseLink('#5.20/46.5000/1.0000/flight/4ca6fb-1800000000000'), { zoom: 5.2, lat: 46.5, lon: 1, flight: '4ca6fb-1800000000000' });
  assert.deepEqual(parseLink('#10.00/41.2971/2.0785/apt/LEBL'), { zoom: 10, lat: 41.2971, lon: 2.0785, airport: 'LEBL' });
  assert.deepEqual(parseLink('#/apt/bcn'), { airport: 'BCN' });
  assert.deepEqual(parseLink('#/cs/BA117'), { callsign: 'BA117' });
  // Only the first thing named is read, and a position out of range takes the rest with it.
  assert.deepEqual(parseLink('#/cs/BA117/ac/3420cc'), { callsign: 'BA117' });
  assert.deepEqual(parseLink('#5.00/95.0000/1.0000/stats'), {});
  // A value that does not fit leaves the position.
  assert.deepEqual(parseLink('#5.00/46.5000/1.0000/ac/xyz'), { zoom: 5, lat: 46.5, lon: 1 });
  // One thing is open at a time: an aircraft wins over the rest.
  assert.equal(formatLink({ aircraft: '4ca6fb', flight: '4ca6fb-1', airport: 'LEBL', callsign: 'BA117', view: 'stats' }), '#/ac/4ca6fb');
  assert.equal(formatLink({ flight: '4ca6fb-1', airport: 'LEBL' }), '#/flight/4ca6fb-1');
});

test('text for people', () => {
  assert.equal(compass(350), 'N');
  assert.equal(compass(135), 'SE');
  assert.equal(rateText(40), 'Level');
  assert.equal(rateText(-1250), '↓ 1,250 ft/min');
  assert.equal(ageText(4_000), '4 s ago');
  assert.equal(ageText(600_000), '10 min ago');
  assert.equal(ageText(3 * 86_400_000), '3 d ago');
});
