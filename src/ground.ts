/** One airport's ground, as a Skytrace backend counts it over every aircraft it holds. */
export type GroundAirport = {
  /** The airport's ident, the key of the app's own airport list. */
  icao: string;
  lat: number;
  lon: number;
  /** Aircraft standing in an open stay, transponder on or off. */
  parked: number;
  /** Aircraft heard on the ground that are not parked: taxiing, rolling, or stopped a moment. */
  moving: number;
};

/** One airport's aircraft that the backend takes to stand there though nobody hears them on its ground. */
export type InferredAirport = { icao: string; lat: number; lon: number; inferred: number };

type Json = Record<string, unknown>;

const count = (v: unknown): number | null => (typeof v === 'number' && Number.isFinite(v) && v >= 0 ? Math.floor(v) : null);

/**
 * The `airports` of an area reply, `/v2/point` or `/v1/aircraft`. Null when the reply has none: an
 * older backend, or adsb.lol. Then nothing says how many aircraft an airport holds, because the
 * rows of a point query stop at the 200 nearest parked. An empty list is an answer: nobody is on
 * any ground here. A row without an ident, a position or both counts is left out.
 */
export function parseGround(body: unknown): GroundAirport[] | null {
  if (!body || typeof body !== 'object') return null;
  const rows = (body as Json).airports;
  if (!Array.isArray(rows)) return null;
  const out: GroundAirport[] = [];
  for (const row of rows) {
    if (!row || typeof row !== 'object') continue;
    const r = row as Json;
    const icao = typeof r.icao === 'string' ? r.icao.trim() : '';
    const [parked, moving] = [count(r.parked), count(r.moving)];
    if (!icao || typeof r.lat !== 'number' || typeof r.lon !== 'number' || !Number.isFinite(r.lat) || !Number.isFinite(r.lon) || parked === null || moving === null) continue;
    out.push({ icao, lat: r.lat, lon: r.lon, parked, moving });
  }
  return out;
}

/**
 * The `airports_inferred` of an area reply: per airport, how many aircraft were last seen landing
 * there and are not heard on its ground. Empty when the reply has none, as from an older backend.
 * These are never added to an airport's measured count.
 */
export function parseInferredAirports(body: unknown): InferredAirport[] {
  if (!body || typeof body !== 'object') return [];
  const rows = (body as Json).airports_inferred;
  const out: InferredAirport[] = [];
  for (const row of Array.isArray(rows) ? rows : []) {
    if (!row || typeof row !== 'object') continue;
    const r = row as Json;
    const icao = typeof r.icao === 'string' ? r.icao.trim() : '';
    const n = count(r.inferred);
    if (!icao || typeof r.lat !== 'number' || typeof r.lon !== 'number' || !Number.isFinite(r.lat) || !Number.isFinite(r.lon) || !n) continue;
    out.push({ icao, lat: r.lat, lon: r.lon, inferred: n });
  }
  return out;
}

/** A point for each airport with inferred aircraft, carrying `n` and the label `+n`. The fullest first. */
export function inferredPoints(rows: InferredAirport[]): GroundPoints {
  const sorted = [...rows].sort((a, b) => b.inferred - a.inferred || (a.icao < b.icao ? -1 : 1));
  return {
    type: 'FeatureCollection',
    features: sorted.map((a) => ({ type: 'Feature', properties: { icao: a.icao, n: a.inferred }, geometry: { type: 'Point', coordinates: [a.lon, a.lat] } })),
  };
}

export type GroundPoints = { type: 'FeatureCollection'; features: { type: 'Feature'; properties: { icao: string; n: number }; geometry: { type: 'Point'; coordinates: [number, number] } }[] };

/**
 * A point for each airport with somebody on its ground, carrying `n`, parked and moving together.
 * The busiest come first, so they keep their count where two would overlap. Nothing for null.
 */
export function groundPoints(ground: GroundAirport[] | null): GroundPoints {
  const busy = (ground ?? []).filter((a) => a.parked + a.moving > 0).sort((a, b) => b.parked + b.moving - (a.parked + a.moving) || (a.icao < b.icao ? -1 : 1));
  return {
    type: 'FeatureCollection',
    features: busy.map((a) => ({ type: 'Feature', properties: { icao: a.icao, n: a.parked + a.moving }, geometry: { type: 'Point', coordinates: [a.lon, a.lat] } })),
  };
}
