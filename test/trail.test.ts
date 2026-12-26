import { test } from 'node:test';
import assert from 'node:assert/strict';
import { estimateLine, trailLines, unwrapLons } from '../src/trail.ts';
import { emptySources, installLayers } from '../src/mapview.ts';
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

test('every line of a track and of the way to the aircraft has a layer that draws it', () => {
  // The line to an estimated position is a `gap` line in the `tail` source. It had no layer: only
  // `trail` had one for gaps, so the estimate stood apart from its track.
  type Layer = { id: string; source?: string; filter?: unknown };
  const layers: Layer[] = [];
  const map = { addSource: () => undefined, addLayer: (layer: Layer) => void layers.push(layer) };
  installLayers(map as never, { id: 'planes' } as never, 'dark', emptySources());
  const track = trailLines([p(0, 0, 10_000), p(1, 0.1, 10_000), p(30, 3, 10_000), p(31, 3.1, 10_000)]);
  const estimate = estimateLine({ lat: 10, lon: 3.1, alt: 10_000 }, { lat: 10, lon: 5, alt: 10_000 });
  assert.deepEqual(estimate.features.map((f) => f.properties.gap), [1]);
  for (const source of ['trail', 'tail']) {
    for (const gap of new Set([...track.features, ...estimate.features].map((f) => f.properties.gap))) {
      const drawing = layers.filter((l) => l.source === source && JSON.stringify(l.filter) === JSON.stringify(['==', ['get', 'gap'], gap]));
      assert.ok(drawing.length > 0, `no layer draws gap ${gap} of ${source}`);
    }
    // A layer of these sources without a filter would draw a silence solid.
    assert.deepEqual(layers.filter((l) => l.source === source && !l.filter), []);
  }
  assert.deepEqual(layers.filter((l) => l.id.endsWith('-gap')).map((l) => l.id), ['trail-gap', 'tail-gap']);
});
