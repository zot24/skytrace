import { test } from 'node:test';
import assert from 'node:assert/strict';
import { advance, fromStep, MAX_FRAME_MS, replayAt, toStep } from '../src/replay.ts';
import type { TimedPoint } from '../src/flight.ts';

const MIN = 60_000;
const near = (a: number, b: number, eps = 1e-9) => assert.ok(Math.abs(a - b) < eps, `${a} is not ${b}`);

test('replay: between two points everything runs in a straight line', () => {
  const points: TimedPoint[] = [
    { t: 0, lat: 40, lon: 2, alt: 0, gs: 100, track: 350 },
    { t: 2 * MIN, lat: 41, lon: 4, alt: 6000, gs: 300, track: 30 },
  ];
  const fix = replayAt(points, 30_000)!;
  near(fix.lat, 40.25);
  near(fix.lon, 2.5);
  near(fix.alt, 1500);
  near(fix.gs, 150);
  // 350° to 30° goes through north, not back round through south.
  near(fix.track, 0);
  assert.equal(fix.silent, false);
  assert.equal(fix.t, 30_000);
});

test('replay: before the first point and after the last it holds that point', () => {
  const points: TimedPoint[] = [
    { t: 1000, lat: 10, lon: 20, alt: 0, gs: 5, track: 90 },
    { t: 5000, lat: 11, lon: 21, alt: 900, gs: 140, track: 95 },
  ];
  assert.deepEqual(replayAt(points, -50), { t: 1000, lat: 10, lon: 20, alt: 0, gs: 5, track: 90, silent: false });
  assert.deepEqual(replayAt(points, 99_999), { t: 5000, lat: 11, lon: 21, alt: 900, gs: 140, track: 95, silent: false });
  assert.deepEqual(replayAt(points, 5000), replayAt(points, 99_999));
  assert.equal(replayAt([], 0), null);
  assert.deepEqual(replayAt([points[0]!], 3000)!.lat, 10);
});

test('replay: it finds the right pair in a long track, on a point and between points', () => {
  const points: TimedPoint[] = [];
  for (let i = 0; i <= 500; i++) points.push({ t: i * 10_000, lat: i * 0.01, lon: 0, alt: i * 10, gs: 200, track: 0 });
  near(replayAt(points, 1_230_000)!.alt, 1230);
  near(replayAt(points, 1_235_000)!.alt, 1235);
  near(replayAt(points, 1_235_000)!.lat, 1.235);
  near(replayAt(points, 4_999_999)!.alt, 4999.999, 1e-3);
});

test('replay: the antimeridian is crossed the short way', () => {
  const points: TimedPoint[] = [
    { t: 0, lat: 0, lon: 179, alt: 30_000, gs: 480 },
    { t: MIN, lat: 0, lon: -179, alt: 30_000, gs: 480 },
  ];
  near(replayAt(points, 15_000)!.lon, 179.5);
  near(replayAt(points, 45_000)!.lon, -179.5);
  // No track was reported: the aircraft points along the line, east.
  near(replayAt(points, 15_000)!.track, 90, 1e-6);
  near(replayAt(points, 0)!.track, 90, 1e-6);
});

test('replay: a silence longer than ten minutes is marked, and the nose follows the line across it', () => {
  const points: TimedPoint[] = [
    { t: 0, lat: 50, lon: -10, alt: 36_000, gs: 450, track: 200 },
    { t: 3 * 60 * MIN, lat: 50, lon: -40, alt: 38_000, gs: 470, track: 260 },
    { t: 3 * 60 * MIN + 30_000, lat: 50, lon: -40.1, alt: 38_000, gs: 470, track: 262 },
  ];
  const mid = replayAt(points, 90 * MIN)!;
  assert.equal(mid.silent, true);
  near(mid.lon, -25);
  near(mid.alt, 37_000);
  assert.ok(mid.track > 255 && mid.track < 285, `across the silence it heads west, not ${mid.track}`);
  const after = replayAt(points, 3 * 60 * MIN + 15_000)!;
  assert.equal(after.silent, false);
  near(after.track, 261);
});

test('replay clock: it runs at its speed, stops on the last point, and skips time spent hidden', () => {
  assert.deepEqual(advance(1000, 16, 60, 0, 100_000), { t: 1960, ended: false });
  assert.deepEqual(advance(99_500, 16, 60, 0, 100_000), { t: 100_000, ended: true });
  // A frame after a minute in a background tab counts as one long frame, not as a minute.
  assert.deepEqual(advance(0, 60_000, 60, 0, 10_000_000), { t: MAX_FRAME_MS * 60, ended: false });
  assert.deepEqual(advance(500, -20, 60, 0, 1000), { t: 500, ended: false });
  assert.deepEqual(advance(-5000, 10, 1, 0, 1000), { t: 0, ended: false });
});

test('replay scrubber: steps map onto the leg and back', () => {
  assert.equal(toStep(0, 0, 7_200_000, 1000), 0);
  assert.equal(toStep(3_600_000, 0, 7_200_000, 1000), 500);
  assert.equal(toStep(9_999_999, 0, 7_200_000, 1000), 1000);
  assert.equal(toStep(5, 5, 5, 1000), 0);
  assert.equal(fromStep(250, 1000, 5000, 1000), 2000);
  assert.equal(fromStep(4000, 1000, 5000, 1000), 5000);
  assert.equal(toStep(fromStep(733, 10, 99_999, 1000), 10, 99_999, 1000), 733);
});
