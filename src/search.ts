import { cleanCallsign } from './callsign.ts';
import { craftFromEstimated, craftFromV2, type Craft } from './traffic.ts';
import { kindFor } from './kinds.ts';
import { cleanSquawk, emergencyOf } from './emergency.ts';

export type Airport = { icao: string; iata: string; name: string; lat: number; lon: number; kind: 'L' | 'M'; city: string };
export type AirportRow = [string, string, string, number, number, 'L' | 'M', string];

export function airportsFromRows(rows: AirportRow[]): Airport[] {
  return rows.map((r) => ({ icao: r[0], iata: r[1], name: r[2], lat: r[3], lon: r[4], kind: r[5], city: r[6] }));
}

const fold = (s: string) => s.normalize('NFD').replace(/[\u0300-\u036f]/g, '').toLowerCase();

/** Airports by IATA or ICAO code, city or name. Codes beat names, and large airports beat medium ones. */
export function searchAirports(airports: Airport[], query: string, limit = 5): Airport[] {
  const q = fold(query.trim());
  if (q.length < 2) return [];
  const scored: [number, Airport][] = [];
  for (const a of airports) {
    const iata = a.iata.toLowerCase();
    const icao = a.icao.toLowerCase();
    let score = -1;
    if (iata === q) score = 0;
    else if (icao === q) score = 1;
    else if (q.length >= 3) {
      const city = fold(a.city);
      const name = fold(a.name);
      if (city === q) score = 2;
      else if (city.startsWith(q)) score = 3;
      else if (name.startsWith(q) || name.includes(' ' + q)) score = 4;
      else if (icao.startsWith(q)) score = 5;
      else if (q.length >= 4 && (name.includes(q) || city.includes(q))) score = 6;
    }
    if (score >= 0) scored.push([score * 2 + (a.kind === 'L' ? 0 : 1), a]);
  }
  scored.sort((x, y) => x[0] - y[0] || x[1].name.localeCompare(y[1].name));
  return scored.slice(0, limit).map((s) => s[1]);
}

/** `estimated` is an aircraft nobody hears, at the place the backend reckons: its craft has `estimated` set. */
export type HitState = 'live' | 'parked' | 'quiet' | 'estimated';
export type AircraftHit = { craft: Craft; state: HitState; ageS: number; via: string };

/** Letters and digits only, upper case, as the backend compares. */
export function searchKey(query: string): string {
  return query.toUpperCase().replace(/[^A-Z0-9]/g, '');
}

/** True when the query is worth sending to the backend, which takes 2 to 16 letters and digits. */
export function searchable(query: string): boolean {
  const key = searchKey(query);
  return key.length >= 2 && key.length <= 16;
}

export const searchPath = (query: string, limit = 8) => `/v1/search?q=${encodeURIComponent(searchKey(query))}&limit=${limit}`;

/**
 * True for text that can be a callsign or a flight number: an airline's two or three characters, a
 * number, and at most two letters, such as `BA117`, `RYR6TL` or `U2 8123`. A registration that is
 * flown as a callsign, such as `N123AB`, fits too.
 */
export function flightNumberLike(query: string): boolean {
  return /^([A-Z]{2,3}|[A-Z][0-9]|[0-9][A-Z])[0-9]{1,4}[A-Z]{0,2}$/.test(searchKey(query));
}

type Json = Record<string, unknown>;

/**
 * The reply of `/v1/search`: the aircraft heard, then those of its `estimated`, which an older backend does not
 * send. An estimated aircraft is still a `quiet` row of `results` for its first half hour of silence: it is listed
 * once, as estimated.
 */
export function hitsFromSearch(body: unknown, clientNow: number): AircraftHit[] {
  const b = body as { results?: unknown; estimated?: unknown; now_ms?: unknown } | null;
  if (!b || !Array.isArray(b.results)) return [];
  const serverNow = typeof b.now_ms === 'number' ? b.now_ms : clientNow;
  const estimated = estimatedHits(b.estimated, clientNow, serverNow);
  const reckoned = new Set(estimated.map((hit) => hit.craft.hex));
  const out: AircraftHit[] = [];
  for (const r of b.results as Json[]) {
    if (!r || typeof r.icao !== 'string' || typeof r.lat !== 'number' || typeof r.lon !== 'number') continue;
    if (r.state === 'quiet' && reckoned.has(r.icao.toLowerCase())) continue;
    const state: HitState = r.state === 'parked' ? 'parked' : r.state === 'quiet' ? 'quiet' : 'live';
    const ageS = typeof r.age_s === 'number' ? r.age_s : 0;
    const type = typeof r.type === 'string' ? r.type : '';
    const category = typeof r.category === 'string' ? r.category : '';
    const parkedSince = typeof r.parked_since_ms === 'number' ? r.parked_since_ms : null;
    const ground = r.ground === true || state === 'parked';
    out.push({
      state,
      ageS,
      via: typeof r.via === 'string' ? r.via : '',
      craft: {
        hex: r.icao.toLowerCase(),
        callsign: cleanCallsign(r.callsign),
        reg: typeof r.reg === 'string' ? r.reg : '',
        type,
        category,
        kind: kindFor(type, category),
        lat: r.lat,
        lon: r.lon,
        alt: ground || typeof r.alt_ft !== 'number' ? 0 : r.alt_ft,
        ground,
        gs: typeof r.gs_kt === 'number' ? r.gs_kt : 0,
        track: typeof r.track === 'number' ? r.track : 0,
        vrate: typeof r.vert_rate_fpm === 'number' ? r.vert_rate_fpm : null,
        squawk: cleanSquawk(r.squawk),
        emergency: typeof r.emergency === 'string' ? r.emergency : emergencyOf(cleanSquawk(r.squawk), ''),
        fixAt: clientNow - ageS * 1000,
        parked: state === 'parked',
        parkedSince: parkedSince === null ? null : clientNow - (serverNow - parkedSince),
      },
    });
  }
  const heard = new Set(out.map((hit) => hit.craft.hex));
  return [...out, ...estimated.filter((hit) => !heard.has(hit.craft.hex))];
}

/** Rows of an `estimated` list as hits. A row that does not say it is an estimate is left out. */
function estimatedHits(rows: unknown, clientNow: number, serverNow: number): AircraftHit[] {
  if (!Array.isArray(rows)) return [];
  const out: AircraftHit[] = [];
  for (const row of rows as Json[]) {
    const craft = row && typeof row === 'object' ? craftFromEstimated(row, clientNow, serverNow) : null;
    if (craft?.estimated) out.push({ craft, state: 'estimated', ageS: (clientNow - craft.estimated.lastAt) / 1000, via: typeof row.via === 'string' ? row.via : '' });
  }
  return out;
}

/**
 * What to ask a backend without `/v1/search`: exact lookups in adsb.lol's shape. They find live
 * aircraft only, and only a whole callsign, registration or address.
 */
export function fallbackPaths(query: string): string[] {
  const typed = query.trim().toUpperCase();
  const key = searchKey(query);
  if (key.length < 3) return [];
  const paths: string[] = [];
  if (/^[0-9A-F]{6}$/.test(key)) paths.push(`/v2/hex/${key.toLowerCase()}`);
  paths.push(`/v2/callsign/${encodeURIComponent(key)}`);
  const reg = typed.replace(/[^A-Z0-9-]/g, '');
  paths.push(`/v2/reg/${encodeURIComponent(reg)}`);
  return Array.from(new Set(paths));
}

/** Rows of the fallback lookups, one per aircraft: those heard, then those `/v2/hex` lists as estimated. */
export function hitsFromLookups(bodies: unknown[], clientNow: number): AircraftHit[] {
  const seen = new Set<string>();
  const out: AircraftHit[] = [];
  const estimated: AircraftHit[] = [];
  for (const body of bodies) {
    const b = body as { ac?: unknown; estimated?: unknown; now?: unknown } | null;
    if (!b || !Array.isArray(b.ac)) continue;
    const serverNow = typeof b.now === 'number' ? b.now : clientNow;
    for (const row of b.ac as Json[]) {
      const craft = row && typeof row === 'object' ? craftFromV2(row, clientNow, serverNow) : null;
      if (!craft || seen.has(craft.hex)) continue;
      seen.add(craft.hex);
      out.push({ craft, state: craft.parked ? 'parked' : 'live', ageS: (clientNow - craft.fixAt) / 1000, via: '' });
    }
    estimated.push(...estimatedHits(b.estimated, clientNow, serverNow));
  }
  for (const hit of estimated) {
    if (seen.has(hit.craft.hex)) continue;
    seen.add(hit.craft.hex);
    out.push(hit);
  }
  return out;
}
