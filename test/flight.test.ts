import { test } from 'node:test';
import assert from 'node:assert/strict';
import { climbRate, flightFacts, latestFlight, parkedFact, parseHistory, span, splitAtGaps, type Clock } from '../src/flight.ts';

const T = 1_798_094_000_000;
const min = 60_000;
const clock: Clock = (ms, withDay) => (withDay ? 'D ' : '') + new Date(ms).toISOString().slice(11, 16);

/** `[minutes, lat, lon, alt, gs]` rows as one segment. */
const seg = (rows: number[][]) => ({ points: rows.map(([m, lat, lon, alt, gs]) => [T + m! * min, lat, lon, alt, gs, 90]) });

test('a flight in the air, with its take-off heard', () => {
  const h = parseHistory({
    stays: [{ started_ms: T - 300 * min, ended_ms: T, ground: true }],
    segments: [
      seg([[0, 40.48, -3.58, 0, 8], [5, 40.49, -3.57, 0, 14], [22, 40.50, -3.56, 0, 41], [23, 40.53, -3.56, 2225, 154], [30, 40.83, -3.09, 15850, 342]]),
      seg([[30, 40.83, -3.09, 15850, 342], [40, 41.15, -2.09, 27875, 412], [41, 41.17, -1.97, 28925, 416]]),
    ],
  })!;
  assert.equal(h.points.length, 7, 'the shared point is kept once');
  const f = latestFlight(h)!;
  assert.equal(f.times.takeoff, T + 23 * min);
  assert.equal(f.times.ended, false);
  assert.equal(f.points[0]!.t, T + 22 * min, 'from the last fix on the ground');
  assert.equal(f.points.length, 5);
  assert.deepEqual(flightFacts(f.times, T + 83 * min, clock), [
    { label: 'Took off', value: clock(T + 23 * min) },
    { label: 'Time flying', value: '1 h 0 min' },
  ]);
  assert.equal(climbRate(f.points, T + 42 * min), 1050);
  assert.equal(climbRate(f.points, T + 50 * min), null, 'too old to call current');
});

test('first heard in the air', () => {
  const f = latestFlight(parseHistory({ stays: [], segments: [seg([[0, 50, 8, 36000, 450], [5, 50.2, 9, 36000, 450]])] })!)!;
  assert.equal(f.times.takeoff, null);
  assert.equal(f.times.firstSeenAlt, 36000);
  assert.deepEqual(flightFacts(f.times, T + 20 * min, clock), [
    { label: 'First heard', value: `${clock(T)} at 36,000 ft` },
    { label: 'Tracked for', value: '20 min' },
  ]);
});

test('a landed flight ends on its touchdown, and the earlier flight is left out', () => {
  const h = parseHistory({
    stays: [
      { started_ms: T + 60 * min, ended_ms: T + 120 * min, ground: true },
      { started_ms: T + 200 * min, ended_ms: null, ground: true },
    ],
    segments: [
      seg([[0, 40, -3, 30000, 420], [50, 41.2, 2, 900, 140], [52, 41.29, 2.07, 0, 60]]),
      seg([[120, 41.29, 2.07, 0, 10], [128, 41.3, 2.08, 0, 30], [129, 41.33, 2.1, 1500, 160], [180, 43, 5, 3000, 150], [190, 43.4, 5.2, 0, 50]]),
    ],
  })!;
  const f = latestFlight(h)!;
  assert.equal(f.times.takeoff, T + 129 * min);
  assert.equal(f.times.ended, true);
  assert.equal(f.times.landed, T + 190 * min);
  assert.equal(f.points[0]!.t, T + 128 * min);
  assert.equal(f.points[f.points.length - 1]!.t, T + 190 * min);
  assert.equal(flightFacts(f.times, T + 400 * min, clock)[1]!.value, `${clock(T + 190 * min)} after 1 h 1 min`);
});

test('a long silence the aircraft could not have flown through starts a new flight', () => {
  // 3 hours of silence between two points 30 nm apart at 400 kt: it landed somewhere unheard.
  const f = latestFlight(parseHistory({ stays: [], segments: [seg([[0, 40, 0, 30000, 400], [10, 40.5, 0, 30000, 400], [190, 41, 0, 20000, 400], [195, 41.4, 0, 22000, 400]])] })!)!;
  assert.equal(f.points.length, 2);
  assert.equal(f.times.firstSeen, T + 190 * min);
});

test('nothing flown gives no flight', () => {
  assert.equal(latestFlight(parseHistory({ stays: [], segments: [seg([[0, 40, 0, 0, 5]])] })!), null);
  assert.equal(parseHistory({ error: 'not found' }), null);
  assert.equal(parseHistory(null), null);
});

test('gaps split the drawn line', () => {
  const pts = parseHistory({ stays: [], segments: [seg([[0, 1, 1, 1000, 100], [2, 1, 1.1, 1000, 100], [30, 1, 2, 1000, 100]])] })!.points;
  const { runs, gaps } = splitAtGaps(pts);
  assert.deepEqual(runs.map((r) => r.length), [2, 1]);
  assert.equal(gaps.length, 1);
});

test('spans and parked text', () => {
  assert.equal(span(59_000), '0 min');
  assert.equal(span(190 * min), '3 h 10 min');
  assert.equal(span(50 * 60 * min), '2 d 2 h');
  const noon = new Date(2026, 11, 24, 12, 0).getTime();
  assert.equal(parkedFact(noon - 190 * min, noon, clock), `${clock(noon - 190 * min)} · 3 h 10 min`);
  assert.ok(parkedFact(noon - 30 * 60 * min, noon, clock).startsWith('D '));
});
