import { localClock, span, type Clock, type TimedPoint } from './flight.ts';
import { craftFromV1, type Craft } from './traffic.ts';

/**
 * The backend's flight routes: an aircraft's legs, one leg with its track, a callsign's legs across
 * days, an airport's board, the emergencies and the statistics. Every parser gives null for a body
 * that is not the reply it reads, so an older or broken backend shows as "not there", never as zeros.
 * All times are the backend's Unix milliseconds.
 */

export type Place = { icao: string; iata: string; lat: number; lon: number };

export type LegStatus = 'airborne' | 'landed' | 'lost';

/** One flight leg: from leaving the ground, or the first fix in the air, to the ground again or lost. */
export type Leg = {
  /** `{hex}-{first_seen_ms}`. It never changes, and `/v1/flights/{id}` takes it. */
  id: string;
  hex: string;
  callsign: string;
  reg: string;
  type: string;
  status: LegStatus;
  firstSeen: number;
  /** The first fix in the air. Null when the take-off was not heard. */
  takeoff: number | null;
  /** The first fix on the ground. Null when the landing was not heard. */
  landed: number | null;
  lastSeen: number;
  origin: Place | null;
  destination: Place | null;
  maxAlt: number | null;
  distanceKm: number;
  touchAndGoes: number;
};

type Json = Record<string, unknown>;

const obj = (v: unknown): Json | null => (v && typeof v === 'object' && !Array.isArray(v) ? (v as Json) : null);
const num = (v: unknown): number | null => (typeof v === 'number' && Number.isFinite(v) ? v : null);
const str = (v: unknown): string => (typeof v === 'string' ? v.trim() : '');

function parsePlace(v: unknown): Place | null {
  const p = obj(v);
  const lat = num(p?.lat);
  const lon = num(p?.lon);
  const icao = str(p?.icao);
  if (!p || !icao || lat === null || lon === null) return null;
  return { icao, iata: str(p.iata), lat, lon };
}

export function parseLeg(v: unknown): Leg | null {
  const r = obj(v);
  const id = str(r?.id);
  const hex = str(r?.icao).toLowerCase();
  const firstSeen = num(r?.first_seen_ms);
  if (!r || !id || !hex || firstSeen === null) return null;
  return {
    id,
    hex,
    callsign: str(r.callsign),
    reg: str(r.reg),
    type: str(r.type),
    status: r.status === 'airborne' ? 'airborne' : r.status === 'lost' ? 'lost' : 'landed',
    firstSeen,
    takeoff: num(r.takeoff_ms),
    landed: num(r.landed_ms),
    lastSeen: num(r.last_seen_ms) ?? firstSeen,
    origin: parsePlace(r.origin),
    destination: parsePlace(r.destination),
    maxAlt: num(r.max_alt_ft),
    distanceKm: num(r.distance_km) ?? 0,
    touchAndGoes: num(r.touch_and_goes) ?? 0,
  };
}

function legList(v: unknown): Leg[] | null {
  if (!Array.isArray(v)) return null;
  const out: Leg[] = [];
  for (const row of v) {
    const leg = parseLeg(row);
    if (leg) out.push(leg);
  }
  return out;
}

/** `/v1/aircraft/{icao}/flights`: the aircraft's legs, newest first. */
export function parseLegs(body: unknown): Leg[] | null {
  return legList(obj(body)?.flights);
}

export type CallsignLegs = { callsign: string; tried: string[]; legs: Leg[] };

/** `/v1/callsign/{callsign}/flights`: the legs under a callsign, newest first, and what was looked up. */
export function parseCallsignLegs(body: unknown): CallsignLegs | null {
  const b = obj(body);
  const legs = legList(b?.flights);
  if (!b || !legs) return null;
  const tried = Array.isArray(b.tried) ? b.tried.filter((x): x is string => typeof x === 'string') : [];
  return { callsign: str(b.callsign), tried, legs };
}

export type LegTrack = { leg: Leg; points: TimedPoint[] };

/** `/v1/flights/{id}`: one leg and its fixes `[t_ms, lat, lon, alt_ft, gs_kt, track]`, oldest first. */
export function parseLegTrack(body: unknown): LegTrack | null {
  const b = obj(body);
  const leg = parseLeg(b?.flight);
  if (!b || !leg || !Array.isArray(b.points)) return null;
  const points: TimedPoint[] = [];
  for (const row of b.points as unknown[]) {
    if (!Array.isArray(row)) continue;
    const [t, lat, lon, alt, gs, track] = row as unknown[];
    const at = num(t);
    const la = num(lat);
    const lo = num(lon);
    if (at === null || la === null || lo === null) continue;
    const last = points[points.length - 1];
    if (last && at <= last.t) continue;
    const point: TimedPoint = { t: at, lat: la, lon: lo, alt: num(alt) ?? 0, gs: num(gs) ?? 0 };
    const heading = num(track);
    if (heading !== null) point.track = heading;
    points.push(point);
  }
  return { leg, points };
}

/** An aircraft on the ground at an airport: parked in an open stay, or heard moving in the last minutes. */
export type GroundRow = {
  hex: string;
  callsign: string;
  reg: string;
  type: string;
  category: string;
  parked: boolean;
  lat: number;
  lon: number;
  /** When the stay began. Null for an aircraft that is not parked. */
  since: number | null;
  lastSeen: number | null;
  gs: number | null;
  /** The leg that brought it here, while that is its latest and it ended in the board's window. */
  leg: Leg | null;
};

export type AirportBoard = {
  serverNow: number;
  windowMs: number;
  /** How long each list is at the backend, before its `limit` cut it. */
  counts: { arrivals: number; departures: number; ground: number };
  arrivals: Leg[];
  departures: Leg[];
  ground: GroundRow[];
};

/** `/v1/airports/{code}/board` without `kind`: all three lists. */
export function parseBoard(body: unknown): AirportBoard | null {
  const b = obj(body);
  const arrivals = legList(b?.arrivals);
  const departures = legList(b?.departures);
  if (!b || !arrivals || !departures || !Array.isArray(b.ground)) return null;
  const ground: GroundRow[] = [];
  for (const row of b.ground as unknown[]) {
    const r = obj(row);
    const hex = str(r?.icao).toLowerCase();
    const lat = num(r?.lat);
    const lon = num(r?.lon);
    if (!r || !hex || lat === null || lon === null) continue;
    ground.push({
      hex,
      callsign: str(r.callsign),
      reg: str(r.reg),
      type: str(r.type),
      category: str(r.category),
      parked: r.state === 'parked',
      lat,
      lon,
      since: num(r.since_ms),
      lastSeen: num(r.last_seen_ms),
      gs: num(r.gs_kt),
      leg: parseLeg(r.flight),
    });
  }
  const counts = obj(b.counts);
  return {
    serverNow: num(b.now_ms) ?? 0,
    windowMs: num(b.window_ms) ?? 12 * 3_600_000,
    counts: {
      arrivals: num(counts?.arrivals) ?? arrivals.length,
      departures: num(counts?.departures) ?? departures.length,
      ground: num(counts?.ground) ?? ground.length,
    },
    arrivals,
    departures,
    ground,
  };
}

/** `ok`: its last poll worked. `failing`: it did not. `off`: never polled, such as a feed without its key. */
export type FeedState = 'ok' | 'failing' | 'off';
export type FeedHealth = { src: string; state: FeedState; lastOk: number | null; failures: number; lastError: string; live: number; polls: number; errors: number; fixes: number };
export type BusyAirport = Place & { departures: number; arrivals: number; movements: number };

export type Stats = {
  serverNow: number;
  tracked: number;
  live: number;
  airborne: number;
  onGround: number;
  parked: number;
  flightsToday: number;
  legsAirborne: number;
  feeds: FeedHealth[];
  busiestWindowMs: number;
  busiest: BusyAirport[];
};

/** `/v1/stats`. */
export function parseStats(body: unknown): Stats | null {
  const b = obj(body);
  const tracked = num(b?.tracked);
  const flights = obj(b?.flights);
  if (!b || tracked === null || !flights || !Array.isArray(b.feeds)) return null;
  const feeds: FeedHealth[] = [];
  for (const row of b.feeds as unknown[]) {
    const f = obj(row);
    const src = str(f?.src);
    if (!f || !src) continue;
    const hour = obj(f.hour);
    const lastOk = num(f.last_ok_ms);
    const failures = num(f.failures) ?? 0;
    const lastError = str(f.last_error);
    feeds.push({
      src,
      state: f.ok === true ? 'ok' : lastOk === null && !failures && !lastError ? 'off' : 'failing',
      lastOk,
      failures,
      lastError,
      live: num(f.live) ?? 0,
      polls: num(hour?.polls) ?? 0,
      errors: num(hour?.errors) ?? 0,
      fixes: num(hour?.fixes) ?? 0,
    });
  }
  const busiest: BusyAirport[] = [];
  for (const row of Array.isArray(b.busiest_airports) ? (b.busiest_airports as unknown[]) : []) {
    const place = parsePlace(row);
    const r = obj(row);
    if (!place || !r) continue;
    const departures = num(r.departures) ?? 0;
    const arrivals = num(r.arrivals) ?? 0;
    busiest.push({ ...place, departures, arrivals, movements: num(r.movements) ?? departures + arrivals });
  }
  return {
    serverNow: num(b.now_ms) ?? 0,
    tracked,
    live: num(b.live) ?? 0,
    airborne: num(b.airborne) ?? 0,
    onGround: num(b.on_ground) ?? 0,
    parked: num(b.parked) ?? 0,
    flightsToday: num(flights.today) ?? 0,
    legsAirborne: num(flights.airborne) ?? 0,
    feeds,
    busiestWindowMs: num(b.busiest_window_ms) ?? 3_600_000,
    busiest,
  };
}

/** `/v1/emergencies`: the aircraft declaring an emergency now, anywhere. A row with no position is left out. */
export function parseEmergencies(body: unknown, clientNow: number): Craft[] | null {
  const b = obj(body);
  if (!b || !Array.isArray(b.aircraft) || num(b.count) === null) return null;
  const serverNow = num(b.now_ms) ?? clientNow;
  const out: Craft[] = [];
  for (const row of b.aircraft as unknown[]) {
    const r = obj(row);
    const craft = r ? craftFromV1(r, clientNow, serverNow) : null;
    if (craft?.emergency) out.push(craft);
  }
  return out;
}

// ---------- the requests

const key = (text: string) => text.toUpperCase().replace(/[^A-Z0-9]/g, '');

export const EMERGENCIES_PATH = '/v1/emergencies';
export const STATS_PATH = '/v1/stats';
export const historyPath = (hex: string) => `/v1/aircraft/${hex}/history`;
export const flightsPath = (hex: string, limit = 8) => `/v1/aircraft/${hex}/flights?limit=${limit}`;
export const legPath = (id: string) => `/v1/flights/${encodeURIComponent(id)}`;
export const callsignPath = (callsign: string, limit = 40) => `/v1/callsign/${key(callsign)}/flights?limit=${limit}`;
export const boardPath = (code: string, limit = 50) => `/v1/airports/${encodeURIComponent(code.toUpperCase())}/board?limit=${limit}`;

// ---------- words for a leg

const code = (place: Place | null) => (place ? place.iata || place.icao : '');

/** "LHR → BCN". A dash stands for an end that was not heard near an airport, or not reached yet. */
export function routeText(leg: Leg): string {
  const from = code(leg.origin);
  const to = code(leg.destination);
  if (!from && !to) return '';
  return `${from || '—'} → ${to || '—'}`;
}

/** When the leg began and ended, as far as it was heard: the take-off or the first fix, the landing or the last fix. */
export function legSpan(leg: Leg, now: number): { from: number; to: number } {
  const from = leg.takeoff ?? leg.firstSeen;
  const to = leg.status === 'airborne' ? Math.max(now, leg.lastSeen) : (leg.landed ?? leg.lastSeen);
  return { from, to: Math.max(from, to) };
}

export const STATUS_LABEL: Record<LegStatus, string> = { airborne: 'In the air', landed: 'Landed', lost: 'Contact lost' };

export type Fact = { label: string; value: string };

/**
 * The facts of a leg for a panel: where from and to, when it started and ended. `place` gives an
 * airport's name for its code. A take-off or landing that nobody heard is said so, never guessed.
 */
export function legFacts(leg: Leg, now: number, place: (p: Place) => string, clock: Clock = localClock): Fact[] {
  const facts: Fact[] = [];
  if (leg.origin) facts.push({ label: 'From', value: place(leg.origin) });
  if (leg.destination) facts.push({ label: 'To', value: place(leg.destination) });
  const { from, to } = legSpan(leg, now);
  facts.push(leg.takeoff !== null ? { label: 'Took off', value: clock(leg.takeoff) } : { label: 'First heard', value: clock(leg.firstSeen) });
  if (leg.status === 'airborne') facts.push({ label: leg.takeoff !== null ? 'Time flying' : 'Tracked for', value: span(to - from) });
  else if (leg.landed !== null) facts.push({ label: 'Landed', value: `${clock(leg.landed)} after ${span(to - from)}` });
  else if (leg.status === 'landed') facts.push({ label: 'Landed', value: 'not heard' });
  else facts.push({ label: 'Last heard', value: `${clock(leg.lastSeen)} after ${span(to - from)}` });
  return facts;
}

/** Legs under the local day they began on, in the order given. */
export function groupByDay<T>(items: T[], at: (item: T) => number, day: (ms: number) => string): { day: string; items: T[] }[] {
  const out: { day: string; items: T[] }[] = [];
  for (const item of items) {
    const name = day(at(item));
    const last = out[out.length - 1];
    if (last && last.day === name) last.items.push(item);
    else out.push({ day: name, items: [item] });
  }
  return out;
}
