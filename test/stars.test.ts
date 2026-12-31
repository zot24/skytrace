import { test } from 'node:test';
import assert from 'node:assert/strict';
import { formatStars, NOTHING, parseStars, STAR_LIMIT, Stars, STARS_KEY, type StorageLike } from '../src/stars.ts';

/** A browser's storage for one origin, shared by the tabs that are given it. */
function box(start: Record<string, string> = {}): StorageLike & { data: Map<string, string> } {
  const data = new Map(Object.entries(start));
  return { data, getItem: (k) => data.get(k) ?? null, setItem: (k, v) => void data.set(k, v) };
}
let clock = 1_000;
const tab = (storage: StorageLike | null) => new Stars(() => {
  if (!storage) throw new Error('SecurityError');
  return storage;
}, () => clock++);

test('favourites: what is written is read back, in the order it was starred', () => {
  const storage = box();
  const a = tab(storage);
  assert.equal(a.add('aircraft', '3420cc', 'EC-IZR'), 'added');
  assert.equal(a.add('flight', 'BA117', 'BA117'), 'added');
  assert.equal(a.add('airport', 'LEBL', 'BCN · Barcelona'), 'added');
  assert.equal(a.add('aircraft', '3420cc', 'EC-IZR'), 'already');
  const b = tab(storage);
  assert.deepEqual(b.list().map((s) => [s.kind, s.id, s.name]), [['aircraft', '3420cc', 'EC-IZR'], ['flight', 'BA117', 'BA117'], ['airport', 'LEBL', 'BCN · Barcelona']]);
  assert.equal(b.has('aircraft', '3420cc'), true);
  assert.equal(b.has('flight', '3420cc'), false);
  assert.equal(b.alerts, false, 'alerts are off until switched on');
  assert.equal(JSON.parse(storage.data.get(STARS_KEY)!).v, 1);
});

test('favourites: an id is kept in one form, and one that is not an address, a flight number or an airport is refused', () => {
  const s = tab(box());
  assert.equal(s.add('aircraft', '3420CC', ''), 'added');
  assert.equal(s.has('aircraft', '3420cc'), true);
  assert.equal(s.list()[0]!.name, '3420CC', 'without a name it goes by its address');
  assert.equal(s.add('flight', 'ba 117', ''), 'added');
  assert.equal(s.has('flight', 'BA117'), true);
  // The backend's lookup skips an address that is not a 24-bit one.
  for (const bad of ['~3420cc', '3420c', 'zzzzzz', '', '3420cc,4ca6fb', '../v1/stats']) assert.equal(s.add('aircraft', bad, 'x'), 'refused', bad);
  for (const bad of ['', 'A', 'ABCDEFGHI', '/']) assert.equal(s.add('flight', bad, 'x'), 'refused', bad);
  for (const bad of ['', 'L', '../x', 'TOO-LONG-CODE']) assert.equal(s.add('airport', bad, 'x'), 'refused', bad);
  assert.equal(s.list().length, 2);
});

test('favourites: removing gives back what undo puts in its old place', () => {
  const s = tab(box());
  for (const id of ['aaa001', 'aaa002', 'aaa003']) s.add('aircraft', id, id);
  const gone = s.remove('aircraft', 'aaa002')!;
  assert.deepEqual(s.list().map((x) => x.id), ['aaa001', 'aaa003']);
  assert.equal(s.remove('aircraft', 'aaa002'), null);
  assert.equal(s.restore(gone), 'added');
  assert.deepEqual(s.list().map((x) => x.id), ['aaa001', 'aaa002', 'aaa003']);
  assert.equal(s.restore(gone), 'already');
});

test('favourites: the list has a limit, and a longer one that was stored is cut to it', () => {
  const s = tab(box());
  for (let i = 0; i < STAR_LIMIT; i++) assert.equal(s.add('aircraft', (0xa00000 + i).toString(16), ''), 'added');
  assert.equal(s.add('flight', 'BA117', ''), 'full');
  assert.equal(s.list().length, STAR_LIMIT);
  const stars = Array.from({ length: STAR_LIMIT + 30 }, (_, i) => ({ kind: 'aircraft', id: (0xb00000 + i).toString(16), name: 'x', at: i }));
  assert.equal(parseStars(JSON.stringify({ v: 1, alerts: false, stars })).stars.length, STAR_LIMIT);
});

test('favourites: damaged or missing data is an empty list, and one damaged entry costs only itself', () => {
  for (const raw of [null, '', 'nonsense', '{', 'null', '7', '[]', '{}', '{"v":1}', '{"v":1,"stars":7}', '{"v":99,"stars":[{"kind":"aircraft","id":"3420cc","name":"x","at":1}]}']) {
    assert.deepEqual(parseStars(raw), NOTHING, String(raw));
  }
  const raw = JSON.stringify({
    v: 1,
    alerts: 'yes',
    stars: [
      null, 5, 'x', {}, { kind: 'pilot', id: '3420cc' }, { kind: 'aircraft', id: 12 }, { kind: 'aircraft', id: 'nope!!' },
      { kind: 'aircraft', id: '3420cc', name: '<b>EC-IZR</b>', at: 5 },
      { kind: 'aircraft', id: '3420CC', name: 'again', at: 6 },
      { kind: 'flight', id: 'BA117' },
      { kind: 'airport', id: 'LEBL', name: 'x'.repeat(500), at: 'soon' },
    ],
  });
  const read = parseStars(raw);
  assert.equal(read.alerts, false, 'only a true switches alerts on');
  assert.deepEqual(read.stars.map((s) => [s.kind, s.id]), [['flight', 'BA117'], ['airport', 'LEBL'], ['aircraft', '3420cc']]);
  assert.equal(read.stars.find((s) => s.id === '3420cc')!.name, '<b>EC-IZR</b>', 'a name is text, never markup');
  assert.ok(read.stars.every((s) => s.name.length <= 60 && Number.isFinite(s.at)));
  assert.deepEqual(parseStars(formatStars(read)), read);
});

test('favourites: with storage blocked or full they last as long as the page, and it says so', () => {
  const blocked = tab(null);
  assert.equal(blocked.add('aircraft', '3420cc', 'EC-IZR'), 'added');
  assert.equal(blocked.has('aircraft', '3420cc'), true);
  assert.equal(blocked.kept, false);
  blocked.setAlerts(true);
  assert.equal(blocked.alerts, true);
  // Storage that reads and refuses to write: a private window of an older Safari, or a full one.
  const full = box();
  full.setItem = () => {
    throw new Error('QuotaExceededError');
  };
  const s = tab(full);
  assert.equal(s.kept, true, 'nothing failed yet');
  s.add('aircraft', '3420cc', 'EC-IZR');
  s.add('aircraft', '4ca6fb', 'EI-DYX');
  assert.equal(s.kept, false);
  assert.deepEqual(s.list().map((x) => x.id), ['3420cc', '4ca6fb'], 'a write that failed is not undone by the next one');
});

test('favourites: two tabs keep one list', () => {
  const storage = box();
  const a = tab(storage);
  const b = tab(storage);
  let told = 0;
  b.onChange(() => told++);
  a.add('aircraft', '3420cc', 'EC-IZR');
  // The browser tells the other tab. A key of something else is not its business.
  b.stored('skytrace.style');
  assert.equal(told, 0);
  b.stored(STARS_KEY);
  assert.equal(told, 1);
  assert.equal(b.has('aircraft', '3420cc'), true);
  // Both write before either is told of the other: neither star is lost.
  a.add('aircraft', '4ca6fb', 'EI-DYX');
  b.add('airport', 'LEBL', 'BCN');
  a.stored(STARS_KEY);
  assert.deepEqual(a.list().map((s) => s.id), ['3420cc', '4ca6fb', 'LEBL']);
  // One tab switches alerts on, the other stars something: the switch stays on.
  a.setAlerts(true);
  b.add('flight', 'BA117', 'BA117');
  assert.equal(b.alerts, true);
  // The site's data was cleared: the key is null.
  storage.data.clear();
  a.stored(null);
  assert.deepEqual([a.list().length, a.alerts], [0, false]);
});
