import { cleanCallsign } from './callsign.ts';
import { bridgedTimes, localClock, span, type Clock, type TimedPoint } from './flight.ts';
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
  /** Where it was heard to land. Null while it flies: a destination is observed, never guessed. */
  destination: Place | null;
  /** Where it is expected to land, while it is in the air and the backend predicts it. Never an observation. */
  predicted: Predicted | null;
  maxAlt: number | null;
  distanceKm: number;
  touchAndGoes: number;
  /**
   * Empty for a leg the backend heard itself. Otherwise where the leg was read from, such as
   * "adsb.lol archive": a flight from before the backend began to record.
   */
  source: string;
};

/**
 * What a reply says about the legs of adsb.lol's archive in it: the notice its licence, ODbL 1.0,
 * asks to be shown with them, and how many of the legs listed are the archive's.
 */
export type ArchiveNotice = { source: string; licence: string; licenceUrl: string; url: string; notice: string; count: number };

/**
 * The backend's guess at where a leg in the air will land. `learned`: this callsign was heard flying
 * there from the same origin before. `standing`: VRS standing data publishes that route for it.
 */
export type Predicted = {
  destination: Place;
  source: 'learned' | 'standing';
  /** 0.5 to 1 for a learned route. Null for a published one: nothing measures it. */
  confidence: number | null;
  /** The backend's word that a learned route was flown too few times for a percentage. False from a backend that does not say. */
  few: boolean;
  /** How many legs the backend heard fly this route under the callsign since it first heard one. A route unflown for 30 days is forgotten. */
  observations: number;
  /** The great circle from the leg's last fix to the airport. */
  remainingKm: number;
  /** The expected landing. Null when the backend gives none. */
  eta: number | null;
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

/** A leg's or an aircraft row's `predicted`. Null when it is missing, as from an older backend, or not one. */
export function parsePredicted(v: unknown): Predicted | null {
  const p = obj(v);
  const destination = parsePlace(p?.destination);
  const remainingKm = num(p?.distance_remaining_km);
  if (!p || !destination || remainingKm === null || (p.source !== 'learned' && p.source !== 'standing')) return null;
  return { destination, source: p.source, confidence: p.source === 'learned' ? num(p.confidence) : null, few: p.source === 'learned' && p.few_observations === true, observations: num(p.observations) ?? 0, remainingKm, eta: num(p.eta_ms) };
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
    callsign: cleanCallsign(r.callsign),
    reg: str(r.reg),
    type: str(r.type),
    status: r.status === 'airborne' ? 'airborne' : r.status === 'lost' ? 'lost' : 'landed',
    firstSeen,
    takeoff: num(r.takeoff_ms),
    landed: num(r.landed_ms),
    lastSeen: num(r.last_seen_ms) ?? firstSeen,
    origin: parsePlace(r.origin),
    destination: parsePlace(r.destination),
    // Only a leg in the air has somewhere it is expected: a landed one has where it landed.
    predicted: r.status === 'airborne' ? parsePredicted(r.predicted) : null,
    maxAlt: num(r.max_alt_ft),
    distanceKm: num(r.distance_km) ?? 0,
    touchAndGoes: num(r.touch_and_goes) ?? 0,
    source: str(r.source),
  };
}

/** A reply's `archive`. Null when it has none, as from a backend older than the archive or a reply with no archive leg asked for. */
export function parseArchive(body: unknown): ArchiveNotice | null {
  const a = obj(obj(body)?.archive);
  const notice = str(a?.notice);
  if (!a || !notice) return null;
  return { source: str(a.source), licence: str(a.licence), licenceUrl: str(a.licence_url), url: str(a.url), notice, count: num(a.count) ?? 0 };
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

/**
 * A reply's `next_before_ms`: what to send as `before_ms` for the flights before these. Null when
 * these are the last, and from a backend older than the pages, which then shows no way to go on.
 */
export function parseNextBefore(body: unknown): number | null {
  const next = num(obj(body)?.next_before_ms);
  return next !== null && next > 0 ? next : null;
}

/**
 * `newer` with the legs of `older` after them that began before the last of `newer` and are not
 * among them. A page of earlier flights joins the list this way, and so do the earlier pages already
 * shown when the first page is asked again. A backend that does not know `before_ms` answers with
 * the first page once more, and nothing is added.
 */
export function joinLegs(newer: Leg[], older: Leg[]): Leg[] {
  const last = newer[newer.length - 1];
  const have = new Set(newer.map((leg) => leg.id));
  return [...newer, ...older.filter((leg) => !have.has(leg.id) && (!last || leg.firstSeen < last.firstSeen))];
}

export type AircraftLegs = { legs: Leg[]; archive: ArchiveNotice | null; nextBefore: number | null };

/** `/v1/aircraft/{icao}/flights` with the notice for the archive legs among them, and where the page before begins. */
export function parseAircraftLegs(body: unknown): AircraftLegs | null {
  const legs = parseLegs(body);
  return legs && { legs, archive: parseArchive(body), nextBefore: parseNextBefore(body) };
}

export type CallsignLegs = { callsign: string; tried: string[]; legs: Leg[]; archive: ArchiveNotice | null; nextBefore: number | null };

/** `/v1/callsign/{callsign}/flights`: the legs under a callsign, newest first, and what was looked up. */
export function parseCallsignLegs(body: unknown): CallsignLegs | null {
  const b = obj(body);
  const legs = legList(b?.flights);
  if (!b || !legs) return null;
  const tried = Array.isArray(b.tried) ? b.tried.filter((x): x is string => typeof x === 'string') : [];
  return { callsign: str(b.callsign), tried, legs, archive: parseArchive(b), nextBefore: parseNextBefore(b) };
}

export type LegTrack = { leg: Leg; points: TimedPoint[]; archive: ArchiveNotice | null };

/**
 * `/v1/flights/{id}`: one leg and its fixes `[t_ms, lat, lon, alt_ft, gs_kt, track]`, oldest first.
 * A point whose time is in `bridged` starts a step to draw as flown, however long.
 */
export function parseLegTrack(body: unknown): LegTrack | null {
  const b = obj(body);
  const leg = parseLeg(b?.flight);
  if (!b || !leg || !Array.isArray(b.points)) return null;
  const points: TimedPoint[] = [];
  const bridged = bridgedTimes(b.bridged);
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
    if (bridged.has(at)) point.bridged = true;
    points.push(point);
  }
  return { leg, points, archive: parseArchive(b) };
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
  /** The backend lists expected arrivals. False for an older one, which has no `inbound`. */
  predicts: boolean;
  /** How long each list is at the backend, before its `limit` cut it. */
  counts: { arrivals: number; inbound: number; departures: number; ground: number };
  arrivals: Leg[];
  /** Legs in the air that are expected here, soonest first. Predictions, each with its `predicted`. Empty from an older backend. */
  inbound: Leg[];
  departures: Leg[];
  ground: GroundRow[];
};

/** `/v1/airports/{code}/board` without `kind`: all four lists. */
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
      callsign: cleanCallsign(r.callsign),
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
  // A row here without a prediction for it is not one this app can word honestly: it is left out.
  const inbound = (legList(b.inbound) ?? []).filter((leg) => leg.predicted !== null);
  return {
    serverNow: num(b.now_ms) ?? 0,
    windowMs: num(b.window_ms) ?? 12 * 3_600_000,
    predicts: Array.isArray(b.inbound),
    counts: {
      arrivals: num(counts?.arrivals) ?? arrivals.length,
      inbound: Math.max(inbound.length, num(counts?.inbound) ?? 0),
      departures: num(counts?.departures) ?? departures.length,
      ground: num(counts?.ground) ?? ground.length,
    },
    arrivals,
    inbound,
    departures,
    ground,
  };
}

/** `ok`: its last poll worked. `failing`: it did not. `off`: never polled, such as a feed without its key. */
export type FeedState = 'ok' | 'failing' | 'off';
export type FeedHealth = { src: string; state: FeedState; lastOk: number | null; failures: number; lastError: string; live: number; polls: number; errors: number; fixes: number };
export type BusyAirport = Place & { departures: number; arrivals: number; movements: number };

/** How the predictions did since the backend started: legs that landed where expected, elsewhere, or whose prediction was dropped on the way. */
export type Tally = { right: number; wrong: number; dropped: number };
/**
 * How the predictions of the flights heard to land turned out, as the backend scored them: the first destination each was
 * given, and the arrival time that stood half an hour before the landing. Counted over the days from `fromMs` on.
 * `flights` and `right` count only the flights that were given a prediction: `landed` is every flight the backend
 * heard land and `predictedShare` the share of them that were given one, both null from a backend that does not say.
 */
export type Accuracy = { fromMs: number; flights: number; right: number; etaFlights: number; etaWithin10: number; landed: number | null; predictedShare: number | null };
export type PredictionStats = {
  routes: number;
  airborne: { learned: number; standing: number; none: number };
  learned: Tally;
  standing: Tally;
  /** Null from a backend that does not score its predictions. */
  accuracy: Accuracy | null;
};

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
  /** Null from a backend that predicts nothing. */
  predictions: PredictionStats | null;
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
  const pred = obj(b.predictions);
  const flying = obj(pred?.airborne);
  const since = obj(pred?.since_start);
  const tally = (v: unknown): Tally => {
    const t = obj(v);
    return { right: num(t?.right) ?? 0, wrong: num(t?.wrong) ?? 0, dropped: num(t?.dropped) ?? 0 };
  };
  const scored = obj(pred?.accuracy);
  const first = obj(scored?.first);
  const eta = obj(obj(scored?.half_hour)?.eta);
  const accuracy: Accuracy | null = scored && first
    ? { fromMs: num(scored.from_ms) ?? 0, flights: num(first.flights) ?? 0, right: num(first.right) ?? 0, etaFlights: num(eta?.flights) ?? 0, etaWithin10: num(eta?.within_10_min) ?? 0, landed: num(scored.flights), predictedShare: num(scored.predicted_share) }
    : null;
  return {
    predictions: pred && flying
      ? { routes: num(pred.routes) ?? 0, airborne: { learned: num(flying.learned) ?? 0, standing: num(flying.standing) ?? 0, none: num(flying.none) ?? 0 }, learned: tally(since?.learned), standing: tally(since?.standing), accuracy }
      : null,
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

/** One route a flight number was heard flying. */
export type FlownRoute = {
  callsign: string;
  origin: Place;
  destination: Place;
  observations: number;
  lastSeen: number | null;
  /** Its share of what the callsign flew from this origin, 0 to 1, recent flights weighing more. */
  share: number;
  /** A leg of this callsign leaving this origin now would be expected here. */
  predicts: boolean;
  typicalDurationS: number | null;
  /** The minute of the UTC day it usually leaves at. */
  typicalDepartureUtcMin: number | null;
  /** UTC days of the week it left on, 1 for Monday to 7 for Sunday. */
  daysUtc: number[];
  distanceKm: number;
};
/** One step of the route VRS standing data publishes for a callsign. Published, not heard. */
export type PublishedRoute = { callsign: string; origin: Place; destination: Place; distanceKm: number };
export type CallsignRoutes = { callsign: string; tried: string[]; windowMs: number; routes: FlownRoute[]; standingAsOf: string; standing: PublishedRoute[] };

/** `/v1/routes/{callsign}`: what a flight number flew, and what is published for it. */
export function parseCallsignRoutes(body: unknown): CallsignRoutes | null {
  const b = obj(body);
  if (!b || !Array.isArray(b.routes)) return null;
  const routes: FlownRoute[] = [];
  for (const row of b.routes as unknown[]) {
    const r = obj(row);
    const origin = parsePlace(r?.origin);
    const destination = parsePlace(r?.destination);
    if (!r || !origin || !destination) continue;
    const days = Array.isArray(r.days_utc) ? r.days_utc.filter((d): d is number => typeof d === 'number' && d >= 1 && d <= 7) : [];
    routes.push({
      callsign: str(r.callsign),
      origin,
      destination,
      observations: num(r.observations) ?? 0,
      lastSeen: num(r.last_seen_ms),
      share: num(r.share) ?? 0,
      predicts: r.predicts === true,
      typicalDurationS: num(r.typical_duration_s),
      typicalDepartureUtcMin: num(r.typical_departure_utc_min),
      daysUtc: days,
      distanceKm: num(r.distance_km) ?? 0,
    });
  }
  const standing: PublishedRoute[] = [];
  for (const row of Array.isArray(b.standing) ? (b.standing as unknown[]) : []) {
    const r = obj(row);
    const origin = parsePlace(r?.origin);
    const destination = parsePlace(r?.destination);
    if (r && origin && destination) standing.push({ callsign: str(r.callsign), origin, destination, distanceKm: num(r.distance_km) ?? 0 });
  }
  const tried = Array.isArray(b.tried) ? b.tried.filter((x): x is string => typeof x === 'string') : [];
  return { callsign: str(b.callsign), tried, windowMs: num(b.window_ms) ?? 30 * 86_400_000, routes, standingAsOf: str(b.standing_as_of), standing };
}

export type AirportRoute = { destination: Place; observations: number; callsigns: number; lastSeen: number | null; distanceKm: number };
export type AirportRoutes = { airport: Place; windowMs: number; count: number; observations: number; routes: AirportRoute[] };

/** `/v1/airports/{code}/routes`: where the legs that left an airport were heard to land, the most flown first. */
export function parseAirportRoutes(body: unknown): AirportRoutes | null {
  const b = obj(body);
  const airport = parsePlace(b?.airport);
  if (!b || !airport || !Array.isArray(b.routes)) return null;
  const routes: AirportRoute[] = [];
  for (const row of b.routes as unknown[]) {
    const r = obj(row);
    const destination = parsePlace(r?.destination);
    if (!r || !destination) continue;
    routes.push({ destination, observations: num(r.observations) ?? 0, callsigns: num(r.callsigns) ?? 0, lastSeen: num(r.last_seen_ms), distanceKm: num(r.distance_km) ?? 0 });
  }
  return { airport, windowMs: num(b.window_ms) ?? 30 * 86_400_000, count: num(b.count) ?? routes.length, observations: num(b.observations) ?? routes.reduce((n, r) => n + r.observations, 0), routes };
}

// ---------- the requests

const key = (text: string) => text.toUpperCase().replace(/[^A-Z0-9]/g, '');

export const EMERGENCIES_PATH = '/v1/emergencies';
export const STATS_PATH = '/v1/stats';
export const historyPath = (hex: string) => `/v1/aircraft/${hex}/history`;
const before = (ms: number | null) => (ms === null ? '' : `&before_ms=${ms}`);
/**
 * `archive=1` asks for the flights of adsb.lol's archive too, and `before_ms` for the page of flights
 * that began before a time. A backend from before either ignores the word.
 */
export const flightsPath = (hex: string, limit = 8, beforeMs: number | null = null) => `/v1/aircraft/${hex}/flights?limit=${limit}&archive=1${before(beforeMs)}`;
export const legPath = (id: string) => `/v1/flights/${encodeURIComponent(id)}`;
export const callsignPath = (callsign: string, limit = 40, beforeMs: number | null = null) => `/v1/callsign/${key(callsign)}/flights?limit=${limit}&archive=1${before(beforeMs)}`;
export const boardPath = (code: string, limit = 50) => `/v1/airports/${encodeURIComponent(code.toUpperCase())}/board?limit=${limit}`;

export const callsignRoutesPath = (callsign: string) => `/v1/routes/${key(callsign)}`;
export const airportRoutesPath = (code: string, limit = 60) => `/v1/airports/${encodeURIComponent(code.toUpperCase())}/routes?limit=${limit}`;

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
