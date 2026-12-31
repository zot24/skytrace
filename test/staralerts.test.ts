import { test } from 'node:test';
import assert from 'node:assert/strict';
import { ALERT_MAX_AGE_MS, alertText, checkAircraft, formatBook, NO_BOOK, parseBook, QUIET_MS, sightOf, type Memory, type Sight } from '../src/staralerts.ts';
import { parseLegs, type Leg } from '../src/legs.ts';
import { parseLookup } from '../src/traffic.ts';
import { readFileSync } from 'node:fs';

const MIN = 60_000;
const T0 = 1_800_000_000_000;
const BCN = { icao: 'LEBL', iata: 'BCN', lat: 41.2971, lon: 2.0785 };
const MAD = { icao: 'LEMD', iata: 'MAD', lat: 40.4719, lon: -3.5626 };

function leg(over: Partial<Leg>): Leg {
  const firstSeen = over.firstSeen ?? T0;
  return {
    id: `3420cc-${firstSeen}`, hex: '3420cc', callsign: 'IBE04FR', reg: 'EC-IZR', type: 'A320', status: 'airborne', firstSeen, takeoff: firstSeen + MIN, landed: null, lastSeen: firstSeen + 2 * MIN,
    origin: MAD, destination: null, predicted: null, habit: null, maxAlt: 3000, distanceKm: 1, touchAndGoes: 0, landing: null, landingBasis: null, source: '', ...over,
  };
}
const air = (at: number): Sight => ({ phase: 'air', at, since: null });
const ground = (at: number, since: number | null = null): Sight => ({ phase: 'ground', at, since });
const mem = (phase: Memory['phase'], at: number): Memory => ({ phase, at });

/** One check as the page makes it: the batched reply first, and the aircraft's flights only when that asks for them. */
function check(before: Memory | undefined, sight: Sight | null, legs: Leg[] | null, now: number) {
  const first = checkAircraft(before, sight, undefined, now);
  if (!first.ask) return { ...first, asked: false };
  assert.equal(first.event, null, 'nothing is announced from the batched reply alone');
  return { ...checkAircraft(before, sight, legs, now), asked: true };
}

test('alerts: the first check of an aircraft announces nothing', () => {
  for (const sight of [air(T0), ground(T0), null]) {
    const step = check(undefined, sight, [leg({})], T0);
    assert.deepEqual([step.asked, step.event], [false, null]);
    assert.deepEqual(step.memory, sight ? mem(sight.phase, T0) : mem(null, T0));
  }
});

test('alerts: a take-off is told once, when the flight that began since is in the air', () => {
  // On the ground at T0. The first fix in the air is 20 s before the check that still showed it on the ground, as the backend was a tick behind.
  const flying = leg({ firstSeen: T0, takeoff: T0 + 20_000 });
  const now = T0 + 100_000;
  const step = check(mem('ground', T0), air(now - 5_000), [flying], now);
  assert.equal(step.asked, true);
  assert.deepEqual([step.event?.kind, step.event?.leg.id], ['takeoff', flying.id]);
  // The next minutes: still in the air, no request for its flights and nothing said again.
  let memory = step.memory;
  for (let i = 1; i < 40; i++) {
    const next = check(memory, air(now + i * MIN), [flying], now + i * MIN);
    assert.deepEqual([next.asked, next.event], [false, null]);
    memory = next.memory;
  }
});

test('alerts: a landing heard is told once', () => {
  const landed = leg({ firstSeen: T0 - 60 * MIN, status: 'landed', landed: T0 + 30_000, lastSeen: T0 + 30_000, destination: BCN, landing: 'observed' });
  const now = T0 + MIN;
  const step = check(mem('air', T0), ground(T0 + 50_000), [landed], now);
  assert.deepEqual([step.asked, step.event?.kind], [true, 'landing']);
  // It taxies, parks and switches its transponder off: the stand's stay began after the landing, and none of that is news.
  const taxi = check(step.memory, ground(now + 4 * MIN), [landed], now + 4 * MIN);
  const parked = check(taxi.memory, ground(now + 9 * MIN, now + 6 * MIN), [landed], now + 10 * MIN);
  const later = check(parked.memory, ground(now + 9 * MIN, now + 6 * MIN), [landed], now + 170 * MIN);
  assert.deepEqual([taxi.event, parked.event, later.event, later.asked], [null, null, null, false]);
});

test('alerts: an aircraft that only went silent, or is only estimated, is never told', () => {
  const lost = leg({ firstSeen: T0 - 60 * MIN, status: 'lost', lastSeen: T0 });
  let step = check(mem('air', T0), null, [lost], T0 + 40 * MIN);
  assert.deepEqual([step.asked, step.event, step.memory], [false, null, mem('air', T0)]);
  // Estimated over an ocean: in the air, last heard at T0. Its flight is lost by then.
  step = check(step.memory, air(T0), [lost], T0 + 60 * MIN);
  assert.equal(step.event, null);
  // Heard again on the same flight: not a take-off.
  const back = check(step.memory, air(T0 + 200 * MIN), [leg({ firstSeen: T0 - 60 * MIN })], T0 + 200 * MIN);
  assert.deepEqual([back.asked, back.event, back.memory], [true, null, mem('air', T0 + 200 * MIN)]);
  // And then heard to land.
  const down = leg({ firstSeen: T0 - 60 * MIN, status: 'landed', landed: T0 + 260 * MIN, lastSeen: T0 + 260 * MIN, landing: 'observed', destination: BCN });
  assert.equal(check(back.memory, ground(T0 + 260 * MIN), [down], T0 + 261 * MIN).event?.kind, 'landing');
});

test('alerts: a landing nobody heard is told as that, and not again when the aircraft is found on the ground', () => {
  const inferred = leg({ firstSeen: T0 - 60 * MIN, status: 'landed', landed: null, lastSeen: T0, destination: BCN, landing: 'inferred', landingBasis: 'approach' });
  // The batched reply lists it in `inferred`: on the ground, last heard in the air at T0.
  const step = check(mem('air', T0), ground(T0), [inferred], T0 + 11 * MIN);
  assert.equal(step.event?.kind, 'landing');
  assert.match(alertText(step.event!, (p) => p.iata, () => '14:02').body, /The landing itself was not heard; last heard in the air at 14:02\.$/);
  const found = leg({ ...inferred, landing: 'found', landingBasis: null });
  const next = check(step.memory, ground(T0 + 45 * MIN, T0 + 40 * MIN), [found], T0 + 46 * MIN);
  assert.deepEqual([next.asked, next.event], [true, null]);
  // It was a go-around after all: the same flight is heard again, which is no take-off.
  assert.equal(check(step.memory, air(T0 + 12 * MIN), [leg({ firstSeen: T0 - 60 * MIN })], T0 + 13 * MIN).event, null);
});

test('alerts: a touch-and-go is no take-off, and the full stop after it is a landing', () => {
  const before = mem('ground', T0);
  const same = leg({ firstSeen: T0 - 60 * MIN, touchAndGoes: 1 });
  const up = check(before, air(T0 + MIN), [same], T0 + MIN);
  assert.deepEqual([up.event, up.memory], [null, mem('air', T0 + MIN)]);
  const down = leg({ firstSeen: T0 - 60 * MIN, status: 'landed', landed: T0 + 6 * MIN, lastSeen: T0 + 6 * MIN, touchAndGoes: 1 });
  assert.equal(check(up.memory, ground(T0 + 7 * MIN), [down], T0 + 7 * MIN).event?.kind, 'landing');
});

test('alerts: what the flights do not bear out yet is asked again and not told', () => {
  // The row says on the ground and the flight goes on: a bad air/ground bit, which the backend's flights ignore.
  const flying = leg({ firstSeen: T0 - 60 * MIN });
  let step = check(mem('air', T0), ground(T0 + MIN), [flying], T0 + MIN);
  assert.deepEqual([step.event, step.memory], [null, mem('air', T0)]);
  // Airborne by its transponder while it still taxies: no flight has begun.
  const last = leg({ firstSeen: T0 - 300 * MIN, status: 'landed', landed: T0 - 200 * MIN, lastSeen: T0 - 200 * MIN });
  for (const legs of [[last], []]) {
    step = check(mem('ground', T0), air(T0 + MIN), legs, T0 + MIN);
    assert.deepEqual([step.event, step.memory], [null, mem('ground', T0)]);
  }
  // The request failed: an outage is not a landing, and the change is found at the next check.
  step = check(mem('air', T0), ground(T0 + MIN), null, T0 + MIN);
  assert.deepEqual([step.event, step.memory], [null, mem('air', T0)]);
  const landed = leg({ firstSeen: T0 - 60 * MIN, status: 'landed', landed: T0 + 30_000, lastSeen: T0 + 30_000 });
  assert.equal(check(step.memory, ground(T0 + 2 * MIN), [landed], T0 + 2 * MIN).event?.kind, 'landing');
});

test('alerts: a page that slept finds a whole flight as one landing, and what is too old as nothing', () => {
  const hop = leg({ firstSeen: T0 + 10 * MIN, takeoff: T0 + 11 * MIN, status: 'landed', landed: T0 + 60 * MIN, lastSeen: T0 + 60 * MIN });
  const woke = T0 + 90 * MIN;
  const step = check(mem('ground', T0), ground(woke, T0 + 65 * MIN), [hop], woke);
  assert.deepEqual([step.asked, step.event?.kind], [true, 'landing']);
  assert.equal(check(mem('ground', T0), ground(T0 + 60 * MIN, T0 + 60 * MIN), [hop], T0 + 60 * MIN + ALERT_MAX_AGE_MS + 1).event, null);
  // In the air before and in the air now, on another flight: it landed and took off meanwhile. The take-off is the news.
  const next = leg({ firstSeen: T0 + 70 * MIN, takeoff: T0 + 71 * MIN });
  assert.equal(check(mem('air', T0), air(woke), [next, hop], woke).event?.kind, 'takeoff');
  // One that stood there all along with its transponder on asks for nothing.
  assert.equal(check(mem('ground', T0), ground(woke, T0 - 60 * MIN), [], woke).asked, false);
  assert.equal(check(mem('air', T0), air(T0 + QUIET_MS - 1), [], T0 + QUIET_MS).asked, false);
});

test('alerts: an aircraft not heard at the switch is told only what surely came after it', () => {
  const before = mem(null, T0);
  // Already flying when alerts were switched on, and only now in reach.
  assert.equal(check(before, air(T0 + 5 * MIN), [leg({ firstSeen: T0 - 90 * MIN, takeoff: null })], T0 + 5 * MIN).event, null);
  assert.equal(check(before, air(T0 + 5 * MIN), [leg({ firstSeen: T0 + 4 * MIN, takeoff: null })], T0 + 5 * MIN).event?.kind, 'takeoff');
  const was = { firstSeen: T0 - 90 * MIN, status: 'landed' as const, destination: BCN };
  assert.equal(check(before, ground(T0 + 5 * MIN), [leg({ ...was, landed: T0 + 4 * MIN, lastSeen: T0 + 4 * MIN })], T0 + 5 * MIN).event?.kind, 'landing');
  // Found on the ground, landed at a time nobody heard: it may have been before.
  assert.equal(check(before, ground(T0 + 5 * MIN), [leg({ ...was, landed: null, lastSeen: T0 - 30 * MIN, landing: 'found' })], T0 + 5 * MIN).event, null);
});

test('alerts: a reply older than what another tab has seen changes nothing', () => {
  // Another tab of this browser told of the take-off a moment ago; this tab's reply was still on its way.
  const step = check(mem('air', T0 + 60_000), ground(T0), [], T0 + 61_000);
  assert.deepEqual([step.asked, step.event, step.memory], [false, null, mem('air', T0 + 60_000)]);
});

test('alerts: a flight of an archive is never the news', () => {
  const old = leg({ firstSeen: T0 + 10_000, takeoff: T0 + 20_000, source: 'adsb.lol archive' });
  assert.equal(check(mem('ground', T0), air(T0 + MIN), [old], T0 + MIN).event, null);
});

test('alerts: worded as the Android app words them', () => {
  const place = (p: { iata: string }) => (p.iata === 'MAD' ? 'Madrid (MAD)' : 'Barcelona (BCN)');
  const clock = (ms: number) => new Date(ms).toISOString().slice(11, 16);
  const at = Date.UTC(2026, 11, 30, 14, 2);
  const say = (kind: 'takeoff' | 'landing', over: Partial<Leg>) => alertText({ kind, leg: leg(over) }, place, clock);
  assert.deepEqual(say('takeoff', { takeoff: at }), { title: 'IBE04FR (EC-IZR) took off', body: 'From Madrid (MAD) at 14:02' });
  assert.deepEqual(say('takeoff', { takeoff: at, origin: null, callsign: '' }), { title: 'EC-IZR took off', body: 'At 14:02' });
  assert.deepEqual(say('takeoff', { firstSeen: at, takeoff: null }), { title: 'IBE04FR (EC-IZR) is in the air', body: 'First heard at 14:02, leaving Madrid (MAD). The take-off itself was not heard.' });
  assert.deepEqual(say('landing', { status: 'landed', takeoff: at - 79 * MIN, landed: at, destination: BCN, reg: '' }), { title: 'IBE04FR landed', body: 'At Barcelona (BCN) at 14:02 from Madrid (MAD) · flew 1 h 19 min' });
  assert.deepEqual(say('landing', { status: 'landed', takeoff: null, landed: at, destination: null, origin: null, reg: '', callsign: '' }), { title: '3420CC landed', body: 'At 14:02' });
  assert.deepEqual(say('landing', { status: 'landed', landed: null, lastSeen: at, destination: BCN }), { title: 'IBE04FR (EC-IZR) is on the ground', body: 'At Barcelona (BCN). The landing itself was not heard; last heard in the air at 14:02.' });
});

test('alerts: the batched reply is read in the backend\'s own time', () => {
  const fixture = (name: string): { now: number } => JSON.parse(readFileSync(new URL(`../contract/fixtures/${name}.json`, import.meta.url), 'utf8'));
  const read = (name: string, skew: number) => {
    const body = fixture(name);
    return parseLookup(body, body.now + skew).map((c) => sightOf(c, -skew));
  };
  // This device's clock is 7 minutes ahead: the times are the backend's all the same.
  assert.deepEqual(read('v2_hex_inferred', 7 * MIN), [{ phase: 'ground', at: 1_798_275_387_000, since: null }]);
  assert.deepEqual(read('v2_hex_estimated', 7 * MIN), [{ phase: 'air', at: 1_800_000_211_000, since: null }]);
  const [live] = read('v2_hex', 7 * MIN);
  assert.equal(live!.phase, 'air');
  assert.ok(Math.abs(live!.at - fixture('v2_hex').now) < 180_000);
  const parked = read('v2_point_parked', 7 * MIN)[0]!;
  assert.deepEqual([parked.phase, parked.since], ['ground', 1_795_826_475_371]);
  assert.ok(parseLegs({ flights: [] })!.length === 0);
});

test('alerts: what the last check saw is read back, and a damaged one starts over', () => {
  const book = { checkedAt: T0, aircraft: { '3420cc': mem('air', T0), '4ca6fb': mem(null, T0 - 5) } };
  assert.deepEqual(parseBook(formatBook(book)), book);
  for (const raw of [null, '', '{', '[]', '{"v":2,"checkedAt":1,"aircraft":{}}', '{"v":1,"aircraft":[]}']) assert.deepEqual(parseBook(raw), NO_BOOK, String(raw));
  assert.deepEqual(parseBook('{"v":1,"checkedAt":5,"aircraft":{"3420cc":{"phase":"hover","at":1},"zz":{"phase":"air","at":1},"4ca6fb":{"phase":"air","at":"x"},"aaa001":{"phase":"ground","at":9}}}'), { checkedAt: 5, aircraft: { aaa001: mem('ground', 9) } });
});
