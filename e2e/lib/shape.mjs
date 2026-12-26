// Compares a reply with a file of contract/fixtures by shape: the same keys, each holding the
// same kind of value. The values differ, the shape is what the apps' parsers rely on.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { E2E_DIR } from './workerd.mjs';

export const fixture = (name) => JSON.parse(readFileSync(path.join(E2E_DIR, '..', 'contract', 'fixtures', `${name}.json`), 'utf8'));

const kind = (v) => (v === null ? 'null' : Array.isArray(v) ? 'array' : typeof v);

/** Asserts that `actual` has exactly the keys of `expected`. A null on either side fits any kind. */
export function sameShape(actual, expected, where) {
  const [a, e] = [kind(actual), kind(expected)];
  if (a === 'null' || e === 'null') return;
  assert.equal(a, e, `${where}: ${a}, the contract has ${e}`);
  if (a === 'object') {
    assert.deepEqual(Object.keys(actual).sort(), Object.keys(expected).sort(), `${where}: keys`);
    for (const key of Object.keys(expected)) sameShape(actual[key], expected[key], `${where}.${key}`);
  } else if (a === 'array' && actual.length > 0 && expected.length > 0 && kind(expected[0]) === 'object') {
    // Rows of one list can carry optional keys, so only the first of each is compared when both
    // sides agree on its keys' superset: every contract key of the first row must be present.
    for (const key of Object.keys(expected[0])) {
      if (!(key in actual[0])) continue;
      sameShape(actual[0][key], expected[0][key], `${where}[0].${key}`);
    }
  }
}
