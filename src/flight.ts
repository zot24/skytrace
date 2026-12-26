import { distanceNm } from './geo.ts';

/** A silence longer than this breaks the solid line; the map draws it dashed. */
export const TRACE_GAP_MS = 10 * 60_000;
/** Over a silence, an aircraft that kept flying covers about its own speed. Below this share, it stopped unheard. */
const STOP_SPEED_SHARE = 0.5;

/**
 * One point of a flown track. The backend stores 0 ft for a fix on the ground. `bridged` marks a
 * point that starts a step the older backend simplified away: however long it is, the aircraft was
 * heard along it, so it is drawn as flown and not as a silence.
 */
export type TimedPoint = { t: number; lat: number; lon: number; alt: number; gs: number; track?: number; bridged?: true };

/** True when the step from `a` to `b` is a time the aircraft was not heard: longer than the gap, and not bridged. */
export function isSilence(a: TimedPoint, b: TimedPoint, maxGap = TRACE_GAP_MS): boolean {
  return b.t - a.t > maxGap && a.bridged !== true;
}

/** The times in a reply's `bridged` list. A backend from before the list sends none. */
export function bridgedTimes(v: unknown): Set<number> {
  const out = new Set<number>();
  if (Array.isArray(v)) for (const t of v) if (typeof t === 'number' && Number.isFinite(t)) out.add(t);
  return out;
}
export type Stay = { started: number; ended: number | null; ground: boolean };
export type History = { stays: Stay[]; points: TimedPoint[] };

const onGround = (p: TimedPoint) => p.alt === 0;

/** The reply of `/v1/aircraft/{icao}/history`. Null when the body is not one. */
export function parseHistory(body: unknown): History | null {
  if (!body || typeof body !== 'object') return null;
  const b = body as { stays?: unknown; segments?: unknown };
  if (!Array.isArray(b.segments)) return null;
  const stays: Stay[] = [];
  if (Array.isArray(b.stays)) {
    for (const s of b.stays as Record<string, unknown>[]) {
      if (!s || typeof s.started_ms !== 'number') continue;
      stays.push({ started: s.started_ms, ended: typeof s.ended_ms === 'number' ? s.ended_ms : null, ground: s.ground === true });
    }
  }
  const all: TimedPoint[] = [];
  for (const seg of b.segments as { points?: unknown; bridged?: unknown }[]) {
    if (!seg || !Array.isArray(seg.points)) continue;
    const bridged = bridgedTimes(seg.bridged);
    for (const row of seg.points as unknown[]) {
      if (!Array.isArray(row) || row.length < 4) continue;
      const [t, lat, lon, alt, gs] = row as number[];
      if (![t, lat, lon].every(Number.isFinite)) continue;
      const point: TimedPoint = { t: t!, lat: lat!, lon: lon!, alt: Number.isFinite(alt) ? alt! : 0, gs: Number.isFinite(gs) ? gs! : 0 };
      if (bridged.has(t!)) point.bridged = true;
      all.push(point);
    }
  }
  all.sort((a, b2) => a.t - b2.t);
  // A segment starts on the point the one before it ended on. The mark is on the copy that starts a step.
  const points: TimedPoint[] = [];
  for (const p of all) {
    const last = points[points.length - 1];
    if (!last || last.t !== p.t) points.push(p);
    else if (p.bridged) last.bridged = true;
  }
  return { stays, points };
}

/**
 * When the flight started and ended, as far as the backend heard it. `takeoff` is set only when the
 * aircraft was heard on the ground just before; otherwise it was first heard in the air at `firstSeen`.
 * `ended` is true once it is back on the ground or parked; `landed` is null if the landing was not heard.
 */
export type FlightTimes = { takeoff: number | null; firstSeen: number; firstSeenAlt: number; ended: boolean; landed: number | null };

export type Flight = { points: TimedPoint[]; times: FlightTimes };

/**
 * The latest flight in the history: the one in the air now, or, on the ground, the last one flown.
 * It starts after the last of: the end of a parked stay, a fix on the ground, or a silence too slow to
 * have been spent flying. The same rules as the Android app.
 */
export function latestFlight(history: History): Flight | null {
  const { points } = history;
  const parked = history.stays.filter((s) => s.ground);
  let lastAir = -1;
  for (let i = points.length - 1; i >= 0; i--) {
    if (!onGround(points[i]!)) {
      lastAir = i;
      break;
    }
  }
  if (lastAir < 0) return null;
  const airT = points[lastAir]!.t;
  let lower: number | null = null;
  for (const s of parked) if (s.ended !== null && s.ended <= airT && (lower === null || s.ended > lower)) lower = s.ended;
  let first = 0;
  if (lower !== null) {
    first = points.findIndex((p) => p.t >= lower!);
    if (first < 0) first = lastAir;
  }

  let start = lastAir;
  while (start > first && !onGround(points[start - 1]!) && !stopped(points[start - 1]!, points[start]!)) start--;
  const before = start > first ? points[start - 1]! : null;
  const takeoffSeen = before
    ? onGround(before) && points[start]!.t - before.t <= TRACE_GAP_MS
    : lower !== null && points[start]!.t - lower <= TRACE_GAP_MS;
  const from = takeoffSeen && before ? start - 1 : start;

  const ended = lastAir < points.length - 1 || parked.some((s) => s.ended === null);
  let to = lastAir;
  let landed: number | null = null;
  if (ended) {
    const touchdown = points[lastAir + 1];
    let nextStay: Stay | null = null;
    for (const s of parked) if (s.started >= airT && (!nextStay || s.started < nextStay.started)) nextStay = s;
    if (touchdown && touchdown.t - airT <= TRACE_GAP_MS) {
      to = lastAir + 1;
      landed = touchdown.t;
    } else if (nextStay && nextStay.started - airT <= TRACE_GAP_MS) {
      landed = nextStay.started;
    }
  }
  const firstAir = points[start]!;
  return {
    points: points.slice(from, to + 1),
    times: { takeoff: takeoffSeen ? firstAir.t : null, firstSeen: firstAir.t, firstSeenAlt: firstAir.alt, ended, landed },
  };
}

function stopped(a: TimedPoint, b: TimedPoint): boolean {
  const gap = b.t - a.t;
  if (!isSilence(a, b)) return false;
  const impliedKt = distanceNm(a.lat, a.lon, b.lat, b.lon) / (gap / 3_600_000);
  return impliedKt < (STOP_SPEED_SHARE * (a.gs + b.gs)) / 2;
}

/** Solid runs, and the pair of points either side of each silence longer than the gap. A bridged step stays in its run. */
export function splitAtGaps(points: TimedPoint[], maxGap = TRACE_GAP_MS): { runs: TimedPoint[][]; gaps: [TimedPoint, TimedPoint][] } {
  const runs: TimedPoint[][] = [];
  const gaps: [TimedPoint, TimedPoint][] = [];
  let run: TimedPoint[] = [];
  for (const p of points) {
    const prev = run[run.length - 1];
    if (prev && isSilence(prev, p, maxGap)) {
      runs.push(run);
      gaps.push([prev, p]);
      run = [];
    }
    run.push(p);
  }
  if (run.length) runs.push(run);
  return { runs, gaps };
}

/**
 * Feet per minute over the last stretch of the track, to the nearest 50. Null without two airborne
 * points 20 s to 4 minutes apart, or when the newest is older than 3 minutes.
 */
export function climbRate(points: TimedPoint[], now: number): number | null {
  const b = points[points.length - 1];
  const a = points[points.length - 2];
  if (!a || !b || onGround(b) || now - b.t > 180_000) return null;
  const dt = b.t - a.t;
  if (dt < 20_000 || dt > 240_000) return null;
  return Math.round((b.alt - a.alt) / (dt / 60_000) / 50) * 50;
}

export function span(ms: number): string {
  const minutes = Math.max(0, Math.floor(ms / 60_000));
  if (minutes >= 48 * 60) return `${Math.floor(minutes / 1440)} d ${Math.floor((minutes % 1440) / 60)} h`;
  if (minutes >= 60) return `${Math.floor(minutes / 60)} h ${minutes % 60} min`;
  return `${minutes} min`;
}

export type Clock = (ms: number, withDay?: boolean) => string;

export const localClock: Clock = (ms, withDay) =>
  new Intl.DateTimeFormat(undefined, withDay ? { weekday: 'short', hour: '2-digit', minute: '2-digit', hour12: false } : { hour: '2-digit', minute: '2-digit', hour12: false }).format(ms);

/** "Fri 25 Dec", in the reader's own language and time zone. */
export const localDay = (ms: number): string => new Intl.DateTimeFormat(undefined, { weekday: 'short', day: 'numeric', month: 'short' }).format(ms);

/** The two facts under the flight strip: when it started, and how long it has flown or when it landed. */
export function flightFacts(times: FlightTimes, now: number, clock: Clock = localClock): { label: string; value: string }[] {
  const alt = Math.round(times.firstSeenAlt).toLocaleString('en-US');
  const start = times.takeoff !== null
    ? { label: 'Took off', value: clock(times.takeoff) }
    : { label: 'First heard', value: `${clock(times.firstSeen)} at ${alt} ft` };
  const from = times.takeoff ?? times.firstSeen;
  if (times.landed !== null) return [start, { label: 'Landed', value: `${clock(times.landed)} after ${span(times.landed - from)}` }];
  if (times.ended) return [start, { label: 'Landed', value: 'not heard' }];
  return [start, { label: times.takeoff !== null ? 'Time flying' : 'Tracked for', value: span(now - from) }];
}

/** "14:02 · 3 h 10 min". A stay that began on an earlier day names the weekday. */
export function parkedFact(since: number, now: number, clock: Clock = localClock): string {
  const sameDay = new Date(since).toDateString() === new Date(now).toDateString();
  return `${clock(since, !sameDay)} · ${span(now - since)}`;
}
