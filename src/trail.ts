import { altitudeCss } from './altitude.ts';
import { splitAtGaps, type TimedPoint } from './flight.ts';

type Line = { type: 'Feature'; properties: { c: string; gap: 0 | 1 }; geometry: { type: 'LineString'; coordinates: [number, number][] } };
export type Lines = { type: 'FeatureCollection'; features: Line[] };

export const NO_LINES: Lines = { type: 'FeatureCollection', features: [] };

/** Longitudes made continuous, so a track over the antimeridian does not run the long way round the map. */
export function unwrapLons(lons: number[]): number[] {
  const out: number[] = [];
  let shift = 0;
  for (let i = 0; i < lons.length; i++) {
    if (i > 0) {
      const d = lons[i]! - lons[i - 1]!;
      if (d > 180) shift -= 360;
      else if (d < -180) shift += 360;
    }
    out.push(lons[i]! + shift);
  }
  return out;
}

/** The line from the last point of a track to an estimated position: always a gap, drawn dashed. */
export function estimateLine(from: { lat: number; lon: number; alt: number }, to: { lat: number; lon: number; alt: number }): Lines {
  const [a, b] = unwrapLons([from.lon, to.lon]);
  return {
    type: 'FeatureCollection',
    features: [{ type: 'Feature', properties: { c: altitudeCss((from.alt + to.alt) / 2), gap: 1 }, geometry: { type: 'LineString', coordinates: [[a!, from.lat], [b!, to.lat]] } }],
  };
}

const STEP_FT = 500;

/**
 * The flown track as lines coloured by altitude. Stretches at the same height, to the nearest
 * 500 ft, share one line, and each silence longer than the trace gap becomes a `gap` line to draw dashed.
 */
export function trailLines(points: TimedPoint[]): Lines {
  if (points.length < 2) return NO_LINES;
  const lons = unwrapLons(points.map((p) => p.lon));
  const at = new Map<TimedPoint, number>();
  points.forEach((p, i) => at.set(p, lons[i]!));
  const xy = (p: TimedPoint): [number, number] => [at.get(p)!, p.lat];
  const { runs, gaps } = splitAtGaps(points);
  const features: Line[] = [];
  for (const run of runs) {
    let level = NaN;
    let line: Line | null = null;
    for (let i = 1; i < run.length; i++) {
      const a = run[i - 1]!;
      const b = run[i]!;
      const mid = Math.round((a.alt + b.alt) / 2 / STEP_FT) * STEP_FT;
      if (!line || mid !== level) {
        level = mid;
        line = { type: 'Feature', properties: { c: altitudeCss(mid), gap: 0 }, geometry: { type: 'LineString', coordinates: [xy(a)] } };
        features.push(line);
      }
      line.geometry.coordinates.push(xy(b));
    }
  }
  for (const [a, b] of gaps) {
    features.push({ type: 'Feature', properties: { c: altitudeCss((a.alt + b.alt) / 2), gap: 1 }, geometry: { type: 'LineString', coordinates: [xy(a), xy(b)] } });
  }
  return { type: 'FeatureCollection', features };
}
