const DEG = Math.PI / 180;
const EARTH_NM = 3440.065;

export type LatLon = { lat: number; lon: number };

/** Great-circle distance in nautical miles. */
export function distanceNm(aLat: number, aLon: number, bLat: number, bLon: number): number {
  const dLat = (bLat - aLat) * DEG;
  const dLon = (bLon - aLon) * DEG;
  const h = Math.sin(dLat / 2) ** 2 + Math.cos(aLat * DEG) * Math.cos(bLat * DEG) * Math.sin(dLon / 2) ** 2;
  return 2 * EARTH_NM * Math.asin(Math.min(1, Math.sqrt(h)));
}

/** Initial bearing from a to b, 0 to 360 degrees. */
export function bearing(aLat: number, aLon: number, bLat: number, bLon: number): number {
  const dLon = (bLon - aLon) * DEG;
  const y = Math.sin(dLon) * Math.cos(bLat * DEG);
  const x = Math.cos(aLat * DEG) * Math.sin(bLat * DEG) - Math.sin(aLat * DEG) * Math.cos(bLat * DEG) * Math.cos(dLon);
  return (Math.atan2(y, x) / DEG + 360) % 360;
}

/** The smaller angle between two headings, 0 to 180. */
export function angleBetween(a: number, b: number): number {
  const d = Math.abs(a - b) % 360;
  return d > 180 ? 360 - d : d;
}

export function wrapLon(lon: number): number {
  return ((((lon + 180) % 360) + 360) % 360) - 180;
}

/** Moves a fix along its track at its ground speed. Flat-earth step, good for the seconds between polls. */
export function deadReckon(lat: number, lon: number, gsKt: number, trackDeg: number, seconds: number): LatLon {
  if (!(gsKt > 0) || seconds === 0) return { lat, lon };
  const distNm = (gsKt * seconds) / 3600;
  const rad = trackDeg * DEG;
  const cosLat = Math.max(0.15, Math.abs(Math.cos(lat * DEG)));
  return {
    lat: Math.max(-85, Math.min(85, lat + (distNm * Math.cos(rad)) / 60)),
    lon: wrapLon(lon + (distNm * Math.sin(rad)) / (60 * cosLat)),
  };
}

export function mercY(lat: number): number {
  const s = Math.sin(Math.max(-85, Math.min(85, lat)) * DEG);
  return 0.5 - Math.log((1 + s) / (1 - s)) / (4 * Math.PI);
}

export type Bounds = { west: number; south: number; east: number; north: number };

/** What to ask the backend for a map view. */
export type ViewQuery =
  | { kind: 'point'; lat: number; lon: number; radiusNm: number }
  | { kind: 'bbox'; bbox: [number, number, number, number] | null };

export const MAX_POINT_NM = 250;

/**
 * A view that fits in the backend's largest circle is asked for as a point, which also lists parked
 * aircraft. A wider one is asked for as a box, and the whole world when the view wraps it.
 * The centre is rounded to 0.01 degrees so people watching the same place share the backend's polls.
 */
export function viewQuery(b: Bounds): ViewQuery {
  const lonSpan = b.east - b.west;
  const lat = (Math.max(-85, b.south) + Math.min(85, b.north)) / 2;
  const lon = wrapLon((b.west + b.east) / 2);
  if (lonSpan < 180) {
    const corner = distanceNm(lat, lon, Math.min(85, b.north), wrapLon(b.east));
    const other = distanceNm(lat, lon, Math.max(-85, b.south), wrapLon(b.east));
    const radius = Math.max(corner, other);
    if (radius <= MAX_POINT_NM) {
      return { kind: 'point', lat: round(lat, 2), lon: round(lon, 2), radiusNm: Math.max(5, Math.ceil(radius / 5) * 5) };
    }
  }
  if (lonSpan >= 340) return { kind: 'bbox', bbox: null };
  return {
    kind: 'bbox',
    bbox: [round(wrapLon(b.west), 1), round(Math.max(-90, b.south), 1), round(wrapLon(b.east), 1), round(Math.min(90, b.north), 1)],
  };
}

/** True when two queries ask for nearly the same place, so a small pan does not start a new fetch cycle. */
export function sameQuery(a: ViewQuery | null, b: ViewQuery | null): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

export function queryPath(q: ViewQuery): string {
  if (q.kind === 'point') return `/v2/point/${q.lat.toFixed(2)}/${q.lon.toFixed(2)}/${q.radiusNm}`;
  return q.bbox ? `/v1/aircraft?bbox=${q.bbox.join(',')}` : '/v1/aircraft';
}

/** One aircraft by its address, or several in one request. */
export function lookupPath(hex: string | string[]): string {
  return `/v2/hex/${Array.isArray(hex) ? hex.join(',') : hex}`;
}

function round(value: number, places: number): number {
  const k = 10 ** places;
  return Math.round(value * k) / k;
}
