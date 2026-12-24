import { ALT_STOPS, altitudeRgb } from './altitude.ts';
import { TRACE_GAP_MS, type TimedPoint } from './flight.ts';

/** A round axis top at or above `max`, with the step between its gridlines. */
export function niceAxis(max: number, steps = 2): { top: number; step: number } {
  if (!(max > 0)) return { top: 1, step: 1 };
  const raw = max / steps;
  const pow = 10 ** Math.floor(Math.log10(raw));
  const step = [1, 2, 2.5, 5, 10].map((m) => m * pow).find((m) => m >= raw)!;
  return { top: step * steps, step };
}

/** The index of the point nearest in time. */
export function nearest(points: TimedPoint[], t: number): number {
  let lo = 0;
  let hi = points.length - 1;
  while (hi - lo > 1) {
    const mid = (lo + hi) >> 1;
    if (points[mid]!.t <= t) lo = mid;
    else hi = mid;
  }
  return hi >= 0 && Math.abs(points[hi]!.t - t) < Math.abs(points[lo]!.t - t) ? hi : lo;
}

/** An SVG path through the points, lifted over each silence longer than the trace gap. */
export function linePath(points: TimedPoint[], x: (t: number) => number, y: (p: TimedPoint) => number): string {
  let d = '';
  for (let i = 0; i < points.length; i++) {
    const p = points[i]!;
    const gap = i > 0 && p.t - points[i - 1]!.t > TRACE_GAP_MS;
    d += `${i === 0 || gap ? 'M' : 'L'}${x(p.t).toFixed(1)} ${y(p).toFixed(1)}`;
  }
  return d;
}

/** The straight joins over each silence, to draw dashed: the aircraft was not heard there. */
export function gapPath(points: TimedPoint[], x: (t: number) => number, y: (p: TimedPoint) => number): string {
  let d = '';
  for (let i = 1; i < points.length; i++) {
    const a = points[i - 1]!;
    const b = points[i]!;
    if (b.t - a.t > TRACE_GAP_MS) d += `M${x(a.t).toFixed(1)} ${y(a).toFixed(1)}L${x(b.t).toFixed(1)} ${y(b).toFixed(1)}`;
  }
  return d;
}

/** Gradient stops for an altitude axis running from 0 to `top` feet, bottom to top. */
export function altitudeStops(top: number): { offset: number; rgb: [number, number, number] }[] {
  const stops = ALT_STOPS.filter(([alt]) => alt < top).map(([alt, rgb]) => ({ offset: alt / top, rgb }));
  stops.push({ offset: 1, rgb: altitudeRgb(top) });
  return stops;
}

/** A few evenly spread rows for the table view. */
export function sample<T>(rows: T[], max: number): T[] {
  if (rows.length <= max) return rows;
  const out: T[] = [];
  for (let i = 0; i < max; i++) out.push(rows[Math.round((i * (rows.length - 1)) / (max - 1))]!);
  return out;
}
