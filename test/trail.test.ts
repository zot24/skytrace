import { test } from 'node:test';
import assert from 'node:assert/strict';
import { trailLines, unwrapLons } from '../src/trail.ts';
import { altitudeCss } from '../src/altitude.ts';

const p = (min: number, lon: number, alt: number) => ({ t: min * 60_000, lat: 10, lon, alt, gs: 400 });

test('longitudes stay continuous over the antimeridian', () => {
  assert.deepEqual(unwrapLons([178, 179.5, -179.5, -178]), [178, 179.5, 180.5, 182]);
  assert.deepEqual(unwrapLons([-179, 179, 178]), [-179, -181, -182]);
  assert.deepEqual(unwrapLons([10, 11]), [10, 11]);
});

test('level stretches share a line, climbs change colour, silences are dashed', () => {
  const lines = trailLines([p(0, 0, 0), p(1, 0.1, 2000), p(2, 0.2, 10_000), p(3, 0.3, 10_000), p(4, 0.4, 10_100), p(30, 3, 10_000), p(31, 3.1, 10_000)]);
  const solid = lines.features.filter((f) => f.properties.gap === 0);
  const gaps = lines.features.filter((f) => f.properties.gap === 1);
  assert.deepEqual(solid.map((f) => f.geometry.coordinates.length), [2, 2, 3, 2]);
  assert.equal(solid[0]!.properties.c, altitudeCss(1000));
  assert.equal(solid[2]!.properties.c, altitudeCss(10_000));
  assert.equal(gaps.length, 1);
  assert.deepEqual(gaps[0]!.geometry.coordinates, [[0.4, 10], [3, 10]]);
  // Each line starts where the one before ended, so the track has no holes.
  assert.deepEqual(solid[1]!.geometry.coordinates[0], solid[0]!.geometry.coordinates[1]);
});

test('fewer than two points draw nothing', () => {
  assert.equal(trailLines([p(0, 0, 0)]).features.length, 0);
});
