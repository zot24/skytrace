import { TRACE_GAP_MS, type TimedPoint } from './flight.ts';
import { bearing } from './geo.ts';

/** Where the replayed aircraft is at one moment of a recorded track. */
export type ReplayFix = {
  t: number;
  lat: number;
  lon: number;
  alt: number;
  gs: number;
  track: number;
  /** The moment falls in a silence longer than the trace gap: the place is a straight line across it, not a fix. */
  silent: boolean;
};

/** How many seconds of the flight pass in one second of replay. */
export const REPLAY_SPEEDS = [15, 60, 240] as const;
export const DEFAULT_SPEED = 60;

const lerp = (a: number, b: number, k: number) => a + (b - a) * k;

/** The shorter way round from one heading to another. */
function lerpAngle(a: number, b: number, k: number): number {
  const d = ((((b - a) % 360) + 540) % 360) - 180;
  return (((a + d * k) % 360) + 360) % 360;
}

/**
 * The fix at `t`, between the two recorded points either side of it. Position, altitude and speed
 * run in a straight line between them, the longitude the short way over the antimeridian. Before
 * the first point and after the last, it is that point. Null without any point.
 */
export function replayAt(points: TimedPoint[], t: number): ReplayFix | null {
  const n = points.length;
  if (!n) return null;
  const first = points[0]!;
  const last = points[n - 1]!;
  if (n === 1 || t <= first.t) return fixOf(first, headingAt(points, 0));
  if (t >= last.t) return fixOf(last, headingAt(points, n - 1));
  let lo = 0;
  let hi = n - 1;
  while (hi - lo > 1) {
    const mid = (lo + hi) >> 1;
    if (points[mid]!.t <= t) lo = mid;
    else hi = mid;
  }
  const a = points[lo]!;
  const b = points[hi]!;
  const k = (t - a.t) / (b.t - a.t);
  let dLon = b.lon - a.lon;
  if (dLon > 180) dLon -= 360;
  else if (dLon < -180) dLon += 360;
  let lon = a.lon + dLon * k;
  if (lon > 180) lon -= 360;
  else if (lon < -180) lon += 360;
  const silent = b.t - a.t > TRACE_GAP_MS;
  const moved = a.lat !== b.lat || a.lon !== b.lon;
  // Across a silence, or without reported tracks, the aircraft points along the line it is moved on.
  const along = moved ? bearing(a.lat, a.lon, b.lat, b.lon) : headingAt(points, lo);
  const track = !silent && a.track !== undefined && b.track !== undefined ? lerpAngle(a.track, b.track, k) : along;
  return { t, lat: lerp(a.lat, b.lat, k), lon, alt: lerp(a.alt, b.alt, k), gs: lerp(a.gs, b.gs, k), track, silent };
}

function fixOf(p: TimedPoint, track: number): ReplayFix {
  return { t: p.t, lat: p.lat, lon: p.lon, alt: p.alt, gs: p.gs, track, silent: false };
}

/** A point's own track, or the bearing to its neighbour when the feed gave none. */
function headingAt(points: TimedPoint[], i: number): number {
  const p = points[i]!;
  if (p.track !== undefined) return p.track;
  const next = points[i + 1];
  const prev = points[i - 1];
  if (next && (next.lat !== p.lat || next.lon !== p.lon)) return bearing(p.lat, p.lon, next.lat, next.lon);
  if (prev && (prev.lat !== p.lat || prev.lon !== p.lon)) return bearing(prev.lat, prev.lon, p.lat, p.lon);
  return 0;
}

/** A frame is never taken as longer than this, so time spent in a hidden tab is not played through. */
export const MAX_FRAME_MS = 250;

/**
 * The replay clock after a frame of `frameMs`: `speed` seconds of flight per second, stopping on
 * the last point. `ended` says the replay reached it.
 */
export function advance(t: number, frameMs: number, speed: number, from: number, to: number): { t: number; ended: boolean } {
  const next = t + Math.max(0, Math.min(MAX_FRAME_MS, frameMs)) * speed;
  if (next >= to) return { t: to, ended: true };
  return { t: Math.max(from, next), ended: false };
}

/** The scrubber's 0 to `steps` for a time, and back. */
export function toStep(t: number, from: number, to: number, steps: number): number {
  if (to <= from) return 0;
  return Math.round((Math.max(from, Math.min(to, t)) - from) / (to - from) * steps);
}

export function fromStep(step: number, from: number, to: number, steps: number): number {
  return from + (Math.max(0, Math.min(steps, step)) / steps) * (to - from);
}
