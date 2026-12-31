import { deadReckon, type LatLon } from './geo.ts';
import { kindFor, groupOf, type Group, type Kind } from './kinds.ts';
import { bandOf, type Band } from './altitude.ts';
import { cleanCallsign } from './callsign.ts';
import { cleanSquawk, emergencyOf } from './emergency.ts';

export type Craft = {
  hex: string;
  callsign: string;
  reg: string;
  type: string;
  category: string;
  kind: Kind;
  lat: number;
  lon: number;
  /** Feet. 0 on the ground. */
  alt: number;
  ground: boolean;
  gs: number;
  track: number;
  /** Feet per minute, when a feed row carries it. */
  vrate: number | null;
  /** The transponder code, four digits, when a row carries it. */
  squawk?: string;
  /** What the aircraft declares, as in emergency.ts. Empty or missing when nothing. */
  emergency?: string;
  /** When the position was measured, on this device's clock. */
  fixAt: number;
  /** The backend holds the aircraft as parked, with its transponder quiet. */
  parked: boolean;
  /** When the stay began, on this device's clock. */
  parkedSince: number | null;
  /** Where a parked aircraft stands, when the backend says: an airport, a heliport or a small airfield. */
  parkedAt?: Place;
  /**
   * Set when nobody hears the aircraft and the backend worked out where it should be: `lat`, `lon` and
   * `track` are then an estimate along the great circle to its expected destination, and `alt` and `gs`
   * are as last heard. `fixAt` is when the estimate was made, not a fix.
   */
  estimated?: Estimate;
  /**
   * Set when nobody hears the aircraft and the backend takes it to stand at an airport: its last leg
   * was closed as landed there from its last fixes in the air. `lat` and `lon` are then the airport's
   * reference point, never a position of the aircraft, and it is not drawn on the map. `fixAt` is when
   * it was last heard, in the air.
   */
  inferred?: InferredAt;
  /** When a reply last listed it, on this device's clock. Set by the store. */
  heardAt?: number;
  /** Kept through replies that leave it out: the selected aircraft, or one opened from search or a link. */
  pinned?: boolean;
  slipLat?: number;
  slipLon?: number;
  slipAt?: number;
};

/** What an estimated position rests on. */
export type Estimate = {
  /** When the aircraft was last heard, on this device's clock, and where. */
  lastAt: number;
  lastLat: number;
  lastLon: number;
  /** How far from the estimate the aircraft may be, in metres. */
  errM: number;
  /** The airport it is estimated towards: IATA code, or else ICAO. */
  to: string;
};

/** Where an aircraft was last seen landing, and what that rests on. */
export type InferredAt = {
  airport: Place;
  /** `approach`, `descent` or `departure`. Empty from a backend that names another. */
  basis: string;
  /** When it was last heard, in the air, on this device's clock. */
  since: number;
  /** How far from the airport it was last heard, and how high. Null when the backend gives neither. */
  lastKm: number | null;
  lastAlt: number | null;
  /** The leg that came down there. */
  legId: string;
};

type Json = Record<string, unknown>;

/**
 * An airport, a heliport or a small airfield, as the backend names one. The app holds the names of the
 * airports, so only a heliport or a small airfield comes with its `name`. `kind` is `heliport` or
 * `airfield` for those, `airport` in a parked row, and missing for an airport of a leg.
 */
export type Place = { icao: string; iata: string; lat: number; lon: number; name?: string; kind?: string };

export function parsePlace(v: unknown): Place | null {
  const p = (v && typeof v === 'object' ? v : null) as Json | null;
  const lat = num(p?.lat);
  const lon = num(p?.lon);
  const icao = str(p?.icao);
  if (!p || !icao || lat === null || lon === null) return null;
  const place: Place = { icao, iata: str(p.iata), lat, lon };
  if (str(p.name)) place.name = str(p.name);
  if (str(p.kind)) place.kind = str(p.kind);
  return place;
}

const num = (v: unknown): number | null => (typeof v === 'number' && Number.isFinite(v) ? v : null);
const str = (v: unknown): string => (typeof v === 'string' ? v.trim() : '');

/** One row of `/v2/point`, `/v2/hex`, `/v2/callsign` or `/v2/reg`. Null when it has no usable position. */
export function craftFromV2(row: Json, clientNow: number, serverNow: number): Craft | null {
  const hex = str(row.hex).toLowerCase();
  if (!hex) return null;
  const last = (row.lastPosition && typeof row.lastPosition === 'object' ? row.lastPosition : null) as Json | null;
  const lat = num(row.lat) ?? num(last?.lat);
  const lon = num(row.lon) ?? num(last?.lon);
  if (lat === null || lon === null) return null;
  const seen = num(row.seen_pos) ?? num(last?.seen_pos) ?? 0;
  const parkedSince = num(row.parked_since);
  const ground = row.alt_baro === 'ground';
  const type = str(row.t);
  const category = str(row.category);
  return {
    hex,
    callsign: cleanCallsign(row.flight),
    reg: str(row.r),
    type,
    category,
    kind: kindFor(type, category),
    lat,
    lon,
    alt: ground ? 0 : (num(row.alt_baro) ?? num(row.alt_geom) ?? 0),
    ground,
    gs: num(row.gs) ?? 0,
    track: num(row.track) ?? num(row.true_heading) ?? 0,
    vrate: num(row.baro_rate) ?? num(row.geom_rate),
    squawk: cleanSquawk(row.squawk),
    emergency: emergencyOf(cleanSquawk(row.squawk), str(row.emergency)),
    fixAt: clientNow - seen * 1000,
    parked: parkedSince !== null,
    parkedSince: parkedSince === null ? null : clientNow - (serverNow - parkedSince),
    ...(parsePlace(row.parked_at) ? { parkedAt: parsePlace(row.parked_at)! } : {}),
  };
}

/**
 * One row of `/v1/aircraft` or `/v1/emergencies`. It has no emitter category and never a quiet parked
 * aircraft. The vertical rate, the squawk and the emergency are there only when a feed gave them.
 */
export function craftFromV1(row: Json, clientNow: number, serverNow: number): Craft | null {
  const hex = str(row.icao).toLowerCase();
  const lat = num(row.lat);
  const lon = num(row.lon);
  if (!hex || lat === null || lon === null) return null;
  const ground = row.ground === true;
  const type = str(row.type);
  const category = str(row.category);
  const fix = num(row.fix_ms) ?? serverNow;
  return {
    hex,
    callsign: cleanCallsign(row.callsign),
    reg: str(row.reg),
    type,
    category,
    kind: kindFor(type, category),
    lat,
    lon,
    alt: ground ? 0 : (num(row.alt_ft) ?? 0),
    ground,
    gs: num(row.gs_kt) ?? 0,
    track: num(row.track) ?? 0,
    vrate: num(row.vert_rate_fpm),
    squawk: cleanSquawk(row.squawk),
    emergency: str(row.emergency) || emergencyOf(cleanSquawk(row.squawk), ''),
    fixAt: clientNow - Math.max(0, serverNow - fix),
    parked: false,
    parkedSince: null,
  };
}

/**
 * One row of `estimated`, in `/v2/point` and `/v1/aircraft`: an aircraft silent at cruise, at the place the
 * backend estimates. Null unless the row says it is an estimate and when the aircraft was last heard.
 */
export function craftFromEstimated(row: Json, clientNow: number, serverNow: number): Craft | null {
  const hex = str(row.icao).toLowerCase();
  const lat = num(row.lat);
  const lon = num(row.lon);
  const last = (row.last && typeof row.last === 'object' ? row.last : null) as Json | null;
  const lastMs = num(last?.fix_ms);
  if (!hex || lat === null || lon === null || row.estimated !== true || lastMs === null) return null;
  const to = (row.destination && typeof row.destination === 'object' ? row.destination : {}) as Json;
  const type = str(row.type);
  return {
    hex,
    callsign: cleanCallsign(row.callsign),
    reg: str(row.reg),
    type,
    category: '',
    kind: kindFor(type, ''),
    lat,
    lon,
    alt: num(row.alt_ft) ?? 0,
    ground: false,
    gs: num(row.gs_kt) ?? 0,
    track: num(row.track) ?? 0,
    vrate: null,
    fixAt: clientNow,
    parked: false,
    parkedSince: null,
    estimated: {
      lastAt: clientNow - Math.max(0, serverNow - lastMs),
      lastLat: num(last?.lat) ?? lat,
      lastLon: num(last?.lon) ?? lon,
      errM: num(row.err_m) ?? 0,
      to: str(to.iata) || str(to.icao),
    },
  };
}

/**
 * One row of `inferred`, in `/v2/hex` and `/v1/search`: an aircraft last seen landing at an airport and
 * not heard on its ground. Null unless the row says it is inferred and names the airport and when the
 * aircraft was last heard: it is never shown as something else.
 */
export function craftFromInferred(row: Json, clientNow: number, serverNow: number): Craft | null {
  const hex = str(row.icao).toLowerCase();
  const airport = parsePlace(row.airport);
  const since = num(row.since_ms);
  if (!hex || !airport || since === null || row.inferred !== true) return null;
  const heard = (row.last_heard && typeof row.last_heard === 'object' ? row.last_heard : null) as Json | null;
  const type = str(row.type);
  const category = str(row.category);
  const at = clientNow - Math.max(0, serverNow - since);
  return {
    hex,
    callsign: cleanCallsign(row.callsign),
    reg: str(row.reg),
    type,
    category,
    kind: kindFor(type, category),
    lat: airport.lat,
    lon: airport.lon,
    alt: 0,
    ground: false,
    gs: 0,
    track: 0,
    vrate: null,
    fixAt: at,
    parked: false,
    parkedSince: null,
    inferred: {
      airport,
      basis: row.basis === 'approach' || row.basis === 'descent' || row.basis === 'departure' ? row.basis : '',
      since: at,
      lastKm: num(heard?.km),
      lastAlt: num(heard?.alt_ft),
      legId: str(row.flight_id),
    },
  };
}

/** The rows of a lookup's or a search's `inferred`. Empty when there is none, as from an older backend. */
export function inferredCrafts(rows: unknown, clientNow: number, serverNow: number): Craft[] {
  const out: Craft[] = [];
  for (const row of Array.isArray(rows) ? rows : []) {
    const craft = row && typeof row === 'object' ? craftFromInferred(row as Json, clientNow, serverNow) : null;
    if (craft) out.push(craft);
  }
  return out;
}

/**
 * The reply of `/v2/hex` for the aircraft that is open: the aircraft heard or estimated, as `parseTraffic`
 * reads them, or else the ones of its `inferred`. An area reply's `inferred` is not read this way: there it
 * is up to 200 aircraft that stand at the airports in view, which the map marks at the airport and never draws.
 */
export function parseLookup(body: unknown, clientNow: number): Craft[] {
  const found = parseTraffic(body, clientNow);
  if (!body || typeof body !== 'object') return found;
  const b = body as Json;
  const have = new Set(found.map((c) => c.hex));
  return [...found, ...inferredCrafts(b.inferred, clientNow, num(b.now) ?? num(b.now_ms) ?? clientNow).filter((c) => !have.has(c.hex))];
}

/** "Last seen landing at TFS, not heard on the ground": what a row and a panel say of such an aircraft. */
export function inferredText(at: InferredAt, name: string = at.airport.iata || at.airport.name || at.airport.icao): string {
  return `last seen landing at ${name}, not heard on the ground`;
}

/** "Estimated position · last heard 1 h 12 min ago": what a panel says of an estimated aircraft. */
export function estimatedText(e: Estimate, now: number): string {
  const min = Math.max(0, Math.round((now - e.lastAt) / 60_000));
  const ago = min < 60 ? `${min} min` : `${Math.floor(min / 60)} h ${min % 60} min`;
  return `Estimated position · last heard ${ago} ago`;
}

/** "towards LHR, within about 460 km": where the estimate heads and how far off it may be. */
/**
 * The status line's count of what the map shows. An estimated aircraft is not one in view: nobody hears
 * it, so it is counted apart, as the Android header does.
 */
export function countText(crafts: Iterable<Craft>): string {
  let heard = 0;
  let estimated = 0;
  for (const craft of crafts) {
    if (craft.inferred) continue;
    if (craft.estimated) estimated++;
    else heard++;
  }
  const n = (v: number) => v.toLocaleString('en-US');
  return estimated ? `${n(heard)} in view · ${n(estimated)} estimated` : `${n(heard)} aircraft in view`;
}

export function estimateFact(e: Estimate): string {
  const km = e.errM / 1000;
  const within = `within about ${(km < 100 ? Math.max(1, Math.round(km)) : Math.round(km / 10) * 10).toLocaleString('en-US')} km`;
  return e.to ? `towards ${e.to}, ${within}` : within;
}

/** Rows of either reply shape, then the estimated ones. `now` and `now_ms` are the backend's clock. */
export function parseTraffic(body: unknown, clientNow: number): Craft[] {
  if (!body || typeof body !== 'object') return [];
  const b = body as Json;
  const out: Craft[] = [];
  // An older backend, and adsb.lol, send no `estimated`. One heard in the same reply is not estimated.
  const estimated = (serverNow: number) => {
    if (!Array.isArray(b.estimated)) return;
    const heard = new Set(out.map((c) => c.hex));
    for (const row of b.estimated) {
      const craft = row && typeof row === 'object' ? craftFromEstimated(row as Json, clientNow, serverNow) : null;
      if (craft && !heard.has(craft.hex)) out.push(craft);
    }
  };
  if (Array.isArray(b.ac)) {
    const serverNow = num(b.now) ?? clientNow;
    for (const row of b.ac) {
      const craft = row && typeof row === 'object' ? craftFromV2(row as Json, clientNow, serverNow) : null;
      if (craft) out.push(craft);
    }
    estimated(serverNow);
  } else if (Array.isArray(b.aircraft)) {
    const serverNow = num(b.now_ms) ?? clientNow;
    for (const row of b.aircraft) {
      const craft = row && typeof row === 'object' ? craftFromV1(row as Json, clientNow, serverNow) : null;
      if (craft) out.push(craft);
    }
    estimated(serverNow);
  }
  return out;
}

export const SLIP_MS = 1200;
/** Dead reckoning stops here: past it the aircraft may have turned anywhere. */
export const RECKON_CAP_MS = 90_000;

/** Where to draw the aircraft now: its fix moved along its track, eased from where it was drawn before the last reply. */
export function positionAt(craft: Craft, now: number, reckon = true): LatLon {
  let p: LatLon = { lat: craft.lat, lon: craft.lon };
  if (reckon && !craft.parked && craft.gs > 1) {
    const dt = Math.max(0, Math.min(RECKON_CAP_MS, now - craft.fixAt)) / 1000;
    p = deadReckon(craft.lat, craft.lon, craft.gs, craft.track, dt);
  }
  if (craft.slipAt !== undefined) {
    const left = 1 - (now - craft.slipAt) / SLIP_MS;
    if (left > 0) {
      const ease = left * left;
      p = { lat: p.lat + (craft.slipLat ?? 0) * ease, lon: p.lon + (craft.slipLon ?? 0) * ease };
    }
  }
  return p;
}

/** How an estimated aircraft is drawn: dimmer than any live one, so it is never taken for a fix. */
export const ESTIMATED_ALPHA = 0.4;

/** Opacity for a fix of this age, or null when it is too old to draw. A wide view holds fixes longer. */
export function fade(ageMs: number, wide: boolean): number | null {
  const fresh = wide ? 75_000 : 30_000;
  const drop = wide ? 180_000 : 60_000;
  const age = Math.max(0, ageMs);
  if (age >= drop) return null;
  if (age <= fresh) return 1;
  return 0.5 - (0.3 * (age - fresh)) / (drop - fresh);
}

/**
 * True when the open aircraft is due a lookup of its own: no reply has listed it for `every` ms. A parked one
 * too. The area reply keeps the open aircraft when it leaves it out, so one that was parked when the view moved
 * away stayed "parked" in its panel after it took off.
 */
export function lookupDue(craft: Craft, now: number, lookupAt: number, every: number): boolean {
  return now - (craft.heardAt ?? 0) > every && now - lookupAt > every;
}

/**
 * Whether a lookup's row replaces what is held. A parked aircraft gives way only to a fix new enough to draw:
 * `/v2/hex` lists a fix up to 180 s old, and one heard a moment at its stand two minutes ago is still parked.
 */
export function lookupReplaces(held: Craft | undefined, row: Craft, now: number): boolean {
  return !held?.parked || row.parked || now - row.fixAt < 60_000;
}

export class Traffic {
  private byHex = new Map<string, Craft>();
  list: Craft[] = [];
  /** A wide view is fed by `/v1/aircraft`, whose fixes are up to 180 s old. */
  wide = false;

  get(hex: string): Craft | undefined {
    return this.byHex.get(hex);
  }

  /** Keeps `hex` in the list whatever the area replies say. One aircraft at a time. */
  pin(hex: string | null) {
    for (const craft of this.list) craft.pinned = craft.hex === hex;
  }

  /** Adds or refreshes one aircraft without touching the rest, such as a search hit. */
  upsert(next: Craft, now: number, reckon = true): Craft {
    const prev = this.byHex.get(next.hex);
    const merged = merge(prev, next, now, reckon);
    merged.heardAt = now;
    this.byHex.set(next.hex, merged);
    if (!prev) this.list = [...this.list, merged];
    return merged;
  }

  /** Holds these and no others, as they are: the moments of a playback, which nothing carries on from. */
  show(rows: Craft[]) {
    this.byHex = new Map(rows.map((craft) => [craft.hex, craft]));
    this.list = rows;
  }

  /** Takes an area reply as the whole truth for the view, except a pinned aircraft it leaves out. */
  replace(rows: Craft[], now: number, wide: boolean, reckon = true) {
    this.wide = wide;
    const next = new Map<string, Craft>();
    for (const row of rows) {
      const merged = merge(this.byHex.get(row.hex), row, now, reckon);
      merged.heardAt = now;
      next.set(row.hex, merged);
    }
    for (const old of this.byHex.values()) if (old.pinned && !next.has(old.hex)) next.set(old.hex, old);
    this.byHex = next;
    this.list = Array.from(next.values());
  }
}

function merge(prev: Craft | undefined, next: Craft, now: number, reckon: boolean): Craft {
  if (!prev) return next;
  // A reply can repeat an older fix than the one held, when a lookup and an area reply cross.
  if (next.fixAt + 500 < prev.fixAt && !next.parked) {
    prev.callsign = next.callsign || prev.callsign;
    return prev;
  }
  next.pinned = prev.pinned;
  next.callsign ||= prev.callsign;
  next.reg ||= prev.reg;
  if (!next.type && prev.type) {
    next.type = prev.type;
    next.kind = prev.kind;
  }
  if (!next.category && prev.category) {
    next.category = prev.category;
    if (next.kind === 'unknown') next.kind = prev.kind;
  }
  const was = positionAt(prev, now, reckon);
  const is = positionAt({ ...next, slipAt: undefined }, now, reckon);
  const dLat = was.lat - is.lat;
  let dLon = was.lon - is.lon;
  if (dLon > 180) dLon -= 360;
  else if (dLon < -180) dLon += 360;
  // A jump of over 0.2 degrees is a correction, not movement: show it at once.
  if (Math.abs(dLat) + Math.abs(dLon) < 0.2) {
    next.slipLat = dLat;
    next.slipLon = dLon;
    next.slipAt = now;
  }
  return next;
}

export type Filters = { groups: Set<Group>; bands: Set<Band>; parked: boolean };

export function noFilters(): Filters {
  return { groups: new Set(), bands: new Set(), parked: true };
}

export function filtersActive(f: Filters): boolean {
  return f.groups.size > 0 || f.bands.size > 0 || !f.parked;
}

/** An empty set means every group or band. Parked aircraft have their own switch. */
export function keeps(craft: Craft, f: Filters): boolean {
  if (craft.pinned) return true;
  if (craft.parked && !f.parked) return false;
  if (f.groups.size && !f.groups.has(groupOf(craft.kind))) return false;
  if (f.bands.size && !f.bands.has(bandOf(craft.ground || craft.parked, craft.alt))) return false;
  return true;
}

/** Simulated traffic for performance checks. No feed is called. */
export function synthetic(count: number, now: number): Craft[] {
  let a = 0x51c7ace;
  const rnd = () => {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
  const types = ['A320', 'B738', 'B77W', 'A359', 'E190', 'AT76', 'C172', 'GLF6', 'EC35', 'B744'];
  const airlines = ['SKY', 'TRC', 'ABC', 'XYZ', 'QQA', 'ZZT'];
  const out: Craft[] = [];
  for (let i = 0; i < count; i++) {
    const type = types[i % types.length]!;
    out.push({
      hex: (i + 1).toString(16).padStart(6, '0'),
      callsign: airlines[i % airlines.length]! + String(100 + Math.floor(rnd() * 8900)),
      reg: 'SIM' + i.toString(36).toUpperCase(),
      type,
      category: '',
      kind: kindFor(type, ''),
      lat: -55 + ((rnd() + rnd()) / 2) * 120,
      lon: -180 + rnd() * 360,
      alt: Math.round((1 + rnd() * 42) * 1000),
      ground: false,
      gs: Math.round(90 + rnd() * 470),
      track: Math.round(rnd() * 360),
      vrate: null,
      fixAt: now,
      parked: false,
      parkedSince: null,
    });
  }
  return out;
}
