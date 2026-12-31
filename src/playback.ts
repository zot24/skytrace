/**
 * The map at a past moment: what `/v1/playback` answers, where an aircraft was at one moment of it, and
 * which moments there are. Nothing here touches the page; `past.ts` does.
 */
import { cleanCallsign } from './callsign.ts';
import { TRACE_GAP_MS } from './flight.ts';
import { kindFor, type Kind } from './kinds.ts';
import { parseArchive, type ArchiveNotice } from './legs.ts';
import { MAX_FRAME_MS } from './replay.ts';
import type { Craft } from './traffic.ts';

export const PERIOD_PATH = '/v1/playback';
/** Seconds of the past in one second: as it was, then the speeds of a flight's replay. */
export const PAST_SPEEDS = [1, 15, 60, 240] as const;
export const DEFAULT_PAST_SPEED = 60;

export type Span = { from: number; to: number };

/** The time that can be played. `holes` are the parts of it nothing was recorded in. */
export type Period = Span & {
  stepMs: number;
  holes: Span[];
  /** False while the backend is still making the tracks of some of it ready. */
  complete: boolean;
  sources: (Span & { source: string })[];
  archive: ArchiveNotice | null;
};

/** One leg in one step. A point is `[seconds since the step began, lat, lon, feet, knots, degrees]`. */
export type PastTrack = { hex: string; flight: string; callsign: string; reg: string; type: string; kind: Kind; source: string; points: number[][] };

export type Step = Span & { oneIn: number; tracks: PastTrack[]; archive: ArchiveNotice | null };

/** A box of whole degrees. `east` passes 180 when it crosses the antimeridian. */
export type Box = { west: number; south: number; east: number; north: number };

type Json = Record<string, unknown>;
const obj = (v: unknown): Json | null => (v && typeof v === 'object' ? (v as Json) : null);
const num = (v: unknown): number | null => (typeof v === 'number' && Number.isFinite(v) ? v : null);
const str = (v: unknown): string => (typeof v === 'string' ? v.trim() : '');

function parseSpan(v: unknown): Span | null {
  const from = num(obj(v)?.from_ms);
  const to = num(obj(v)?.to_ms);
  return from !== null && to !== null && to > from ? { from, to } : null;
}

/** Null when the backend holds nothing to play, or is one from before the route. */
export function parsePeriod(body: unknown): Period | null {
  const b = obj(body);
  const span = parseSpan(b);
  const stepMs = num(b?.step_ms);
  if (!b || !span || !stepMs || stepMs <= 0) return null;
  const list = (v: unknown) => (Array.isArray(v) ? v : []);
  return {
    ...span,
    stepMs,
    holes: list(b.holes).map(parseSpan).filter((s) => s !== null),
    complete: b.complete !== false,
    sources: list(b.sources).flatMap((s) => {
      const of = parseSpan(s);
      return of ? [{ ...of, source: str(obj(s)?.source) }] : [];
    }),
    archive: parseArchive(b),
  };
}

export function parseStep(body: unknown): Step | null {
  const b = obj(body);
  const span = parseSpan(b);
  if (!b || !span || !Array.isArray(b.tracks)) return null;
  const tracks: PastTrack[] = [];
  for (const row of b.tracks) {
    const t = obj(row);
    const hex = str(t?.icao).toLowerCase();
    if (!t || !hex || !Array.isArray(t.points) || !t.points.length) continue;
    const type = str(t.type);
    tracks.push({ hex, flight: str(t.flight), callsign: cleanCallsign(t.callsign), reg: str(t.reg), type, kind: kindFor(type, ''), source: str(t.source), points: t.points as number[][] });
  }
  return { ...span, oneIn: Math.max(1, num(b.one_in) ?? 1), tracks, archive: parseArchive(b) };
}

export type PastPlace = { lat: number; lon: number; alt: number; gs: number; track: number };

/**
 * Where the aircraft was `s` seconds into the step, on the straight line between the points either side.
 * Null when nobody heard it then: before its first point, after its last, and in a silence of over ten
 * minutes, which is never drawn as if it had been heard.
 */
export function placeAt(track: PastTrack, s: number): PastPlace | null {
  const points = track.points;
  const n = points.length;
  if (!n || s < points[0]![0]! || s > points[n - 1]![0]!) return null;
  let i = 1;
  while (i < n && points[i]![0]! < s) i++;
  const b = points[Math.min(i, n - 1)]!;
  const a = s === b[0] ? b : points[i - 1]!;
  const [ta, latA, lonA, altA, gsA, trackA] = a as [number, number, number, number, number, number];
  const [tb, latB, lonB, altB, gsB, trackB] = b as [number, number, number, number, number, number];
  if ((tb - ta) * 1000 > TRACE_GAP_MS) return null;
  const k = tb > ta ? (s - ta) / (tb - ta) : 0;
  let east = lonB - lonA;
  if (east > 180) east -= 360;
  else if (east < -180) east += 360;
  let lon = lonA + east * k;
  if (lon > 180) lon -= 360;
  else if (lon < -180) lon += 360;
  const turn = ((((trackB - trackA) % 360) + 540) % 360) - 180;
  return { lat: latA + (latB - latA) * k, lon, alt: altA + (altB - altA) * k, gs: gsA + (gsB - gsA) * k, track: (trackA + turn * k + 360) % 360 };
}

/** An aircraft as the map draws it, with the leg it was on and who heard it. */
export type PastCraft = Craft & { legId: string; source: string };

/** Every aircraft heard at `t`, once. `now` is this device's clock: the map takes the place as measured then. */
export function pastCrafts(step: Step, t: number, now: number): PastCraft[] {
  const s = (t - step.from) / 1000;
  const out = new Map<string, PastCraft>();
  for (const track of step.tracks) {
    const p = placeAt(track, s);
    if (!p) continue;
    // A later leg of the same aircraft begins where the one before it ended: the later is the one it is on.
    out.set(track.hex, {
      hex: track.hex, callsign: track.callsign, reg: track.reg, type: track.type, category: '', kind: track.kind,
      lat: p.lat, lon: p.lon, alt: Math.round(p.alt), ground: p.alt <= 0, gs: Math.round(p.gs), track: p.track, vrate: null,
      fixAt: now, parked: false, parkedSince: null, legId: track.flight, source: track.source,
    });
  }
  return Array.from(out.values());
}

// ---------- moments

const MIN_MS = 60_000;

export const holeAt = (p: Period, t: number): Span | null => p.holes.find((h) => t >= h.from && t < h.to) ?? null;

/** The start of the step that holds `t`. */
export const stepAt = (p: Period, t: number): number => Math.floor(t / p.stepMs) * p.stepMs;

/** The moment nearest to `t` that can be shown. An end is no moment to play from, so a minute before it is taken. */
export function nearest(p: Period, t: number): number {
  if (t < p.from) return p.from;
  if (t >= p.to) return p.to - MIN_MS;
  const hole = holeAt(p, t);
  if (!hole) return t;
  return t - hole.from < hole.to - t ? hole.from - MIN_MS : hole.to;
}

export type Played = { t: number; state: 'playing' | 'waiting' | 'jumped' | 'ended' };

/**
 * The clock after a frame of `frameMs`. It never runs into a step whose tracks are not here: it waits on the
 * last moment before it. Over a hole it goes to the hole's end, and at the end of the period it stops.
 */
export function playOn(p: Period, t: number, frameMs: number, speed: number, ready: (stepFrom: number) => boolean): Played {
  if (!ready(stepAt(p, t))) return { t, state: 'waiting' };
  const next = t + Math.max(0, Math.min(MAX_FRAME_MS, frameMs)) * speed;
  if (next >= p.to) return { t: p.to - 1, state: 'ended' };
  const hole = holeAt(p, next);
  if (hole) return { t: hole.to, state: 'jumped' };
  const door = stepAt(p, next);
  return door > t && !ready(door) ? { t: door - 1, state: 'waiting' } : { t: next, state: 'playing' };
}

/** The reader's own day that holds `t`: 23 or 25 hours long where the clocks change. */
export function dayOf(t: number): Span {
  const d = new Date(t);
  return { from: new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime(), to: new Date(d.getFullYear(), d.getMonth(), d.getDate() + 1).getTime() };
}

/** The moment a date field and a time field name in the reader's own time zone. Null when either is empty or no such day exists. */
export function momentOf(date: string, time: string): number | null {
  const d = /^(\d{4})-(\d{2})-(\d{2})$/.exec(date);
  const c = /^(\d{2}):(\d{2})(?::(\d{2}))?/.exec(time);
  if (!d || !c) return null;
  const at = new Date(Number(d[1]), Number(d[2]) - 1, Number(d[3]), Number(c[1]), Number(c[2]), Number(c[3] ?? 0));
  return at.getDate() === Number(d[3]) ? at.getTime() : null;
}

/** What the date and the time field hold for a moment. */
export function fieldsOf(t: number): { date: string; time: string } {
  const d = new Date(t);
  const two = (n: number) => String(n).padStart(2, '0');
  return { date: `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}`, time: `${two(d.getHours())}:${two(d.getMinutes())}` };
}

// ---------- boxes

/** The box to ask for around a view, on a grid, so that moving the map a little asks for the same one again. */
export function boxFor(view: Box): Box {
  const width = view.east - view.west;
  if (width >= 180) return { west: -180, south: -90, east: 180, north: 90 };
  const span = Math.max(width, view.north - view.south);
  const grid = span <= 5 ? 2 : span <= 20 ? 5 : 10;
  const low = (v: number) => Math.floor(v / grid) * grid;
  const high = (v: number) => Math.ceil(v / grid) * grid;
  const turns = Math.floor((view.west + 180) / 360) * 360;
  const west = Math.max(-180, low(view.west - turns));
  return { west, south: Math.max(-90, low(view.south)), east: Math.min(west + 360, high(view.east - turns)), north: Math.min(90, high(view.north)) };
}

export function boxHolds(box: Box, view: Box): boolean {
  if (view.south < box.south || view.north > box.north) return false;
  if (box.east - box.west >= 360) return true;
  return [-360, 0, 360].some((turn) => view.west + turn >= box.west && view.east + turn <= box.east);
}

/** Whether the tracks of `box` no longer serve `view`: it left the box, or a box half the size would show more of the aircraft. */
export function staleBox(box: Box, oneIn: number, view: Box): boolean {
  if (!boxHolds(box, { ...view, south: Math.max(-90, view.south), north: Math.min(90, view.north) })) return true;
  const size = (b: Box) => (b.east - b.west) * (b.north - b.south);
  return oneIn > 1 && size(boxFor(view)) <= size(box) / 2;
}

/** `one_in` keeps a sample from growing and shrinking between steps: the same aircraft stay on the map. */
export function playbackPath(from: number, box: Box, oneIn: number): string {
  const east = box.east > 180 ? box.east - 360 : box.east;
  return `${PERIOD_PATH}/${from}?bbox=${box.west},${box.south},${east},${box.north}${oneIn > 1 ? `&one_in=${oneIn}` : ''}`;
}

// ---------- words

export const sampleText = (oneIn: number): string => (oneIn > 1 ? `1 in ${oneIn} aircraft shown. Zoom in to see them all.` : '');

const dayTime = (t: number) => new Intl.DateTimeFormat(undefined, { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit', hour12: false }).format(t);

/** What can be played, in the reader's own time. */
export function periodText(p: Period): string {
  const holes = p.holes.map((h) => `${dayTime(h.from)} to ${dayTime(h.to)}`);
  return [
    `Recorded from ${dayTime(p.from)} to ${dayTime(p.to)}, your time.`,
    holes.length ? `Nothing was recorded from ${holes.slice(0, 3).join(', from ')}${holes.length > 3 ? `, and in ${holes.length - 3} more gaps` : ''}.` : '',
    p.complete ? '' : 'Some of it is still being prepared.',
  ].filter(Boolean).join(' ');
}
