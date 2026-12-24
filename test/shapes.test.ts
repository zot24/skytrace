import { test } from 'node:test';
import assert from 'node:assert/strict';
import { OUTLINES, outlineArea, shapePath, shapeTriangles, SHAPES, triangulate } from '../src/shapes.ts';
import { KINDS } from '../src/kinds.ts';

test('every outline triangulates to its own area', () => {
  for (const [name, outlines] of Object.entries(OUTLINES)) {
    for (const outline of outlines) {
      const tris = triangulate(outline);
      assert.equal(tris.length, (outline.length / 2 - 2) * 6, `${name}: n-2 triangles`);
      let sum = 0;
      for (let i = 0; i < tris.length; i += 6) {
        sum += Math.abs((tris[i + 2]! - tris[i]!) * (tris[i + 5]! - tris[i + 1]!) - (tris[i + 4]! - tris[i]!) * (tris[i + 3]! - tris[i + 1]!)) / 2;
      }
      assert.ok(Math.abs(sum - outlineArea(outline)) < 1e-6, `${name}: ${sum} vs ${outlineArea(outline)}`);
    }
  }
});

test('every kind has a shape, and shapes stay inside the icon box', () => {
  for (const kind of KINDS) assert.ok(SHAPES.includes(kind), kind);
  for (const shape of SHAPES) {
    const tris = shapeTriangles(shape);
    assert.ok(tris.length >= 6 && tris.length % 6 === 0, shape);
    assert.ok(tris.every((v) => Math.abs(v) <= 18), shape);
  }
  assert.match(shapePath('narrow'), /^M0\.0 -12\.0L.*Z$/);
});
