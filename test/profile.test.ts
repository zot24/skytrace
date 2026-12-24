import { test } from 'node:test';
import assert from 'node:assert/strict';
import { altitudeStops, gapPath, linePath, nearest, niceAxis, sample } from '../src/profile.ts';

const pts = [0, 1, 2, 30, 31].map((m, i) => ({ t: m * 60_000, lat: 0, lon: 0, alt: i * 1000, gs: 100 + i }));

test('axis tops are round and at or above the data', () => {
  assert.deepEqual(niceAxis(37_000), { top: 40_000, step: 20_000 });
  assert.deepEqual(niceAxis(4_300), { top: 5_000, step: 2_500 });
  assert.deepEqual(niceAxis(452), { top: 500, step: 250 });
  assert.deepEqual(niceAxis(100), { top: 100, step: 50 });
  assert.deepEqual(niceAxis(0), { top: 1, step: 1 });
});

test('nearest point in time', () => {
  assert.equal(nearest(pts, -5), 0);
  assert.equal(nearest(pts, 70_000), 1);
  assert.equal(nearest(pts, 20 * 60_000), 3);
  assert.equal(nearest(pts, 99 * 60_000), 4);
  assert.equal(nearest([pts[0]!], 5), 0);
});

test('the line lifts over a silence', () => {
  const d = linePath(pts, (t) => t / 60_000, (p) => p.alt / 1000);
  assert.equal(d, 'M0.0 0.0L1.0 1.0L2.0 2.0M30.0 3.0L31.0 4.0');
  assert.equal(gapPath(pts, (t) => t / 60_000, (p) => p.alt / 1000), 'M2.0 2.0L30.0 3.0');
  assert.equal(gapPath(pts.slice(0, 3), (t) => t, (p) => p.alt), '');
});

test('gradient stops stay within the axis', () => {
  assert.deepEqual(altitudeStops(40_000).map((s) => s.offset), [0, 0.25, 0.625, 1]);
  const low = altitudeStops(5_000);
  assert.deepEqual(low.map((s) => s.offset), [0, 1]);
  assert.ok(low[1]!.rgb[0] < 0x7c && low[1]!.rgb[0] > 0x35, 'the top of a low axis is partway to cyan');
});

test('table sample keeps the ends', () => {
  const rows = Array.from({ length: 100 }, (_, i) => i);
  const out = sample(rows, 12);
  assert.equal(out.length, 12);
  assert.equal(out[0], 0);
  assert.equal(out[11], 99);
  assert.deepEqual(sample([1, 2], 12), [1, 2]);
});
