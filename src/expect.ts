import { localClock, span, type Clock } from './flight.ts';
import { distanceNm } from './geo.ts';
import type { Accuracy, AirportRoutes, CallsignRoutes, Fact, FlownRoute, Leg, Place, Predicted, PublishedRoute, Tally } from './legs.ts';

/**
 * Words and geometry for what the backend predicts: where a flight in the air is expected to land,
 * and the routes it learned. None of this is observed. Every sentence made here says "expected",
 * "usually" or "published", and carries how sure the backend is, so a reader never takes it for a
 * schedule or for something that was heard.
 */

const KM_PER_NM = 1.852;
const int = (n: number) => Math.round(n).toLocaleString('en-US');
const code = (place: Place) => place.iata || place.icao;

export function kmBetween(aLat: number, aLon: number, bLat: number, bLon: number): number {
  return distanceNm(aLat, aLon, bLat, bLon) * KM_PER_NM;
}

/**
 * How much of the way to the expected airport is behind the aircraft, 0 to 1. From the origin when
 * it is known: the great circle between the two airports, less what is left. Without one, what the
 * leg has flown against what is left. Null when neither can be said.
 */
export function progress(leg: Pick<Leg, 'origin' | 'distanceKm'>, destination: Place, remainingKm: number): number | null {
  if (!Number.isFinite(remainingKm) || remainingKm < 0) return null;
  if (leg.origin) {
    const whole = kmBetween(leg.origin.lat, leg.origin.lon, destination.lat, destination.lon);
    if (!(whole > 1)) return null;
    // A departure that heads away first is farther than the whole route: nothing done yet.
    return Math.max(0, Math.min(1, 1 - remainingKm / whole));
  }
  const whole = leg.distanceKm + remainingKm;
  return whole > 1 ? Math.max(0, Math.min(1, leg.distanceKm / whole)) : null;
}

/**
 * "heard landing there once", "heard landing there 3 times": what stands in for a percentage where the backend
 * says the flights were few. The count is of the landings this backend heard under the flight number, not of its
 * flights: "flown 2 times before" stood beside 28 flights of the archive, which teach no route and are not counted.
 */
const heardBefore = (p: Predicted, where = 'there') => `heard landing ${where} ${p.observations === 1 ? 'once' : `${int(p.observations)} times`}`;

/** "86% confidence". A published route has none: nothing measures how often it is right. Null for a route flown too few times for one. */
export function confidenceText(p: Predicted): string | null {
  if (p.source === 'standing') return 'confidence not measured';
  if (p.few) return null;
  return p.confidence === null ? 'confidence not given' : `${Math.round(p.confidence * 100)}% confidence`;
}

/** Why the backend expects it: what the callsign usually flew, or what is published for it. */
export function basisText(p: Predicted): string {
  const to = code(p.destination);
  const heard = `heard ${int(p.observations)} ${p.observations === 1 ? 'time' : 'times'}`;
  // The count is of every flight since the route was first heard, not of the last 30 days.
  if (p.source === 'learned' && p.few) return `H${heardBefore(p, `at ${to}`).slice(1)} before, archive flights not counted`;
  if (p.source === 'learned') return `Usually flies to ${to}: ${heard}`;
  return `Route published for this flight number (VRS standing data), ${p.observations ? `${heard} here` : 'not heard here before'}`;
}

/**
 * "about 14:32", for a row. An estimate whose time has passed is not a time to wait for: the
 * flight is still in the air, so it is "due now". Null when the backend gave no estimate.
 */
export function etaClock(p: Predicted, now: number, clock: Clock = localClock): string | null {
  if (p.eta === null) return null;
  return p.eta < now ? 'due now' : `about ${clock(p.eta)}`;
}

/** "about 14:32 · in 1 h 12 min". Null when the backend gave no estimate. */
export function etaText(p: Predicted, now: number, clock: Clock = localClock): string | null {
  const at = etaClock(p, now, clock);
  if (at === null || p.eta === null) return null;
  const left = p.eta - now;
  return left >= 60_000 ? `${at} · in ${span(left)}` : at;
}

export const distanceText = (km: number) => `${int(km)} km · ${int(km / KM_PER_NM)} nm`;

/** The lines of the "expected" box. `remainingKm` is from the aircraft's place now, or the leg's last fix. */
export function expectFacts(p: Predicted, remainingKm: number, now: number, place: (p: Place) => string, clock: Clock = localClock): Fact[] {
  return [
    { label: 'Expected to', value: place(p.destination) },
    { label: 'Expected landing', value: etaText(p, now, clock) ?? 'no estimate' },
    { label: 'Still to fly', value: distanceText(remainingKm) },
    { label: 'Based on', value: [basisText(p), confidenceText(p)].filter(Boolean).join(' · ') },
  ];
}

/** For a row of a list: "expected JFK, 86%", "expected JFK, heard landing there once" or "expected JFK, published route". */
export function expectShort(p: Predicted, name: string = code(p.destination)): string {
  if (p.source === 'learned' && p.few) return `expected ${name}, ${heardBefore(p)}`;
  return `expected ${name}, ${p.source === 'learned' && p.confidence !== null ? `${Math.round(p.confidence * 100)}%` : p.source === 'learned' ? 'usual route' : 'published route'}`;
}

/** For a row of an airport's expected arrivals, where the destination is the airport itself. */
export function inboundBasis(p: Predicted): string {
  if (p.source === 'standing') return 'published route';
  if (p.few) return heardBefore(p, 'here');
  return p.confidence === null ? 'usually flies here' : `usually flies here, ${Math.round(p.confidence * 100)}%`;
}

/** "96% landed where expected (8,120 of 8,430)". Null when no predicted leg has landed yet. */
export function tallyText(t: Tally): string | null {
  const landed = t.right + t.wrong;
  if (!landed) return null;
  return `${Math.round((t.right / landed) * 100)}% landed where expected (${int(t.right)} of ${int(landed)})${t.dropped ? `, ${int(t.dropped)} dropped on the way` : ''}`;
}

/**
 * "Destination predicted for 64% of 6,430 flights heard to land in the last 7 days, right for 83% of those · arrival time
 * within 10 min for 61%, half an hour out". The backend measured all three on the flights it heard land, and "right" is
 * of the flights that were given a prediction, which the line says. Null when it has scored none yet.
 */
export function accuracyText(a: Accuracy): string | null {
  if (!a.flights) return null;
  const share = (part: number, of: number) => `${Math.round((part / of) * 100)}%`;
  const flights = (n: number) => `${int(n)} ${n === 1 ? 'flight' : 'flights'}`;
  const destination = a.landed !== null && a.predictedShare !== null
    ? `Destination predicted for ${Math.round(a.predictedShare * 100)}% of ${flights(a.landed)} heard to land in the last 7 days, right for ${share(a.right, a.flights)} of those`
    // A backend that does not say how many flights got no prediction: the line says whose share it is.
    : `Destination right for ${share(a.right, a.flights)} of ${int(a.flights)} predicted ${a.flights === 1 ? 'flight' : 'flights'} in the last 7 days`;
  return a.etaFlights ? `${destination} · arrival time within 10 min for ${share(a.etaWithin10, a.etaFlights)}, half an hour out` : destination;
}

const DAYS = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];

/** "heard 12 times · leaves about 09:01 · about 7 h 39 min · Fri, Sat (UTC)", or "Mon to Fri (UTC)". `today` anchors the UTC minute to a local clock time. */
export function routeDetail(r: FlownRoute, today: number, clock: Clock = localClock): string {
  const parts = [`heard ${r.observations} ${r.observations === 1 ? 'time' : 'times'}`];
  if (r.typicalDepartureUtcMin !== null) parts.push(`leaves about ${clock(Math.floor(today / 86_400_000) * 86_400_000 + r.typicalDepartureUtcMin * 60_000)}`);
  if (r.typicalDurationS !== null) parts.push(`about ${span(r.typicalDurationS * 1000)}`);
  const days = [...new Set(r.daysUtc)].sort((a, b) => a - b);
  // Three or more days in a row are said as a range: "Mon to Fri".
  const inRow = days.length >= 3 && days[days.length - 1]! - days[0]! === days.length - 1;
  if (days.length === 7) parts.push('every day');
  else if (inRow) parts.push(`${DAYS[days[0]! - 1]} to ${DAYS[days[days.length - 1]! - 1]} (UTC)`);
  else if (days.length) parts.push(`${days.map((d) => DAYS[d - 1]).join(', ')} (UTC)`);
  return parts.join(' · ');
}

/** The published steps that no heard route already covers. */
export function publishedOnly(found: CallsignRoutes): PublishedRoute[] {
  return found.standing.filter((s) => !found.routes.some((r) => r.origin.icao === s.origin.icao && r.destination.icao === s.destination.icao));
}

// ---------- lines on the map

const RAD = Math.PI / 180;

/** Points along the great circle from `a` to `b`, the longitudes continuous from `a`'s so the line never runs the long way round. */
export function arc(a: Place, b: Place, steps = 32): [number, number][] {
  const toXyz = (p: Place) => [Math.cos(p.lat * RAD) * Math.cos(p.lon * RAD), Math.cos(p.lat * RAD) * Math.sin(p.lon * RAD), Math.sin(p.lat * RAD)] as const;
  const va = toXyz(a);
  const vb = toXyz(b);
  const dot = Math.max(-1, Math.min(1, va[0] * vb[0] + va[1] * vb[1] + va[2] * vb[2]));
  const angle = Math.acos(dot);
  const out: [number, number][] = [];
  let prev = a.lon;
  for (let i = 0; i <= steps; i++) {
    const k = i / steps;
    let lat: number;
    let lon: number;
    if (angle < 1e-6 || Math.PI - angle < 1e-6) {
      lat = a.lat + (b.lat - a.lat) * k;
      lon = a.lon + (b.lon - a.lon) * k;
    } else {
      const wa = Math.sin((1 - k) * angle) / Math.sin(angle);
      const wb = Math.sin(k * angle) / Math.sin(angle);
      const x = wa * va[0] + wb * vb[0];
      const y = wa * va[1] + wb * vb[1];
      const z = wa * va[2] + wb * vb[2];
      lat = Math.atan2(z, Math.hypot(x, y)) / RAD;
      lon = Math.atan2(y, x) / RAD;
    }
    while (lon - prev > 180) lon -= 360;
    while (lon - prev < -180) lon += 360;
    prev = lon;
    out.push([Number(lon.toFixed(5)), Number(lat.toFixed(5))]);
  }
  return out;
}

type RouteLine = { type: 'Feature'; properties: { w: number; pub: 0 | 1 }; geometry: { type: 'LineString'; coordinates: [number, number][] } };
type RouteEnd = { type: 'Feature'; properties: { w: number; code: string; icao: string }; geometry: { type: 'Point'; coordinates: [number, number] } };
export type RouteMap = { lines: { type: 'FeatureCollection'; features: RouteLine[] }; ends: { type: 'FeatureCollection'; features: RouteEnd[] } };

export const NO_ROUTES: RouteMap = { lines: { type: 'FeatureCollection', features: [] }, ends: { type: 'FeatureCollection', features: [] } };

type Link = { from: Place; to: Place; count: number; published: boolean };

/**
 * Lines for a set of routes. `w`, 0 to 1, is a route's count against the most flown one, taken at
 * the square root so a route flown once still shows beside one flown a hundred times. A published
 * route that was never heard has `pub` 1 and the least weight, and is drawn dashed.
 */
function routeMap(links: Link[]): RouteMap {
  if (!links.length) return NO_ROUTES;
  const top = Math.max(1, ...links.map((l) => l.count));
  const lines: RouteLine[] = [];
  const ends = new Map<string, RouteEnd>();
  // The most flown are drawn last, on top.
  for (const link of [...links].sort((a, b) => a.count - b.count)) {
    const w = link.published ? 0 : Number(Math.sqrt(link.count / top).toFixed(3));
    const coordinates = arc(link.from, link.to);
    lines.push({ type: 'Feature', properties: { w, pub: link.published ? 1 : 0 }, geometry: { type: 'LineString', coordinates } });
    for (const [place, at] of [[link.from, coordinates[0]!], [link.to, coordinates[coordinates.length - 1]!]] as const) {
      const before = ends.get(place.icao);
      if (!before || before.properties.w < w) ends.set(place.icao, { type: 'Feature', properties: { w, code: code(place), icao: place.icao }, geometry: { type: 'Point', coordinates: at } });
    }
  }
  return { lines: { type: 'FeatureCollection', features: lines }, ends: { type: 'FeatureCollection', features: [...ends.values()] } };
}

/** An airport's route map: a line to every destination its departures were heard to land at. */
export function airportRouteMap(found: AirportRoutes): RouteMap {
  return routeMap(found.routes.map((r) => ({ from: found.airport, to: r.destination, count: r.observations, published: false })));
}

/** A flight number's routes: the ones heard, weighted by how often, and the published ones nobody heard, dashed. */
export function callsignRouteMap(found: CallsignRoutes): RouteMap {
  return routeMap([
    ...found.routes.map((r) => ({ from: r.origin, to: r.destination, count: r.observations, published: false })),
    ...publishedOnly(found).map((r) => ({ from: r.origin, to: r.destination, count: 0, published: true })),
  ]);
}

/** The box that holds every line: west, south, east, north. Null without lines. */
export function routeBounds(map: RouteMap): [number, number, number, number] | null {
  const all = map.lines.features.flatMap((f) => f.geometry.coordinates);
  if (!all.length) return null;
  const lons = all.map((c) => c[0]);
  const lats = all.map((c) => c[1]);
  return [Math.min(...lons), Math.min(...lats), Math.max(...lons), Math.max(...lats)];
}
