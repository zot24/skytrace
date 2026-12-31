// When a starred aircraft took off or landed. The rules and the words are the Android app's, in
// android/.../FavouriteAlerts.kt. The page asks for all starred aircraft in one request, and for the flights of
// one only when that reply shows a change: the flights, not the change, say what happened.

import { legSpan, type Leg } from './legs.ts';
import { span } from './flight.ts';
import type { Craft, Place } from './traffic.ts';

/** What the batched reply says of an aircraft, in the backend's time. */
export type Sight = {
  phase: 'air' | 'ground';
  /** The newest fix that shows it. For an estimated or inferred aircraft, when it was last heard. */
  at: number;
  /** When its stay on the ground began, when the backend holds it as parked. */
  since: number | null;
};

/** What the last check left. `phase` is null for an aircraft nobody has heard since alerts were switched on. */
export type Memory = { phase: Sight['phase'] | null; at: number };
export type StarEvent = { kind: 'takeoff' | 'landing'; leg: Leg };
export type Step = { memory: Memory; event: StarEvent | null; ask: boolean };

/** An event older than this is not told, as after a computer slept. */
export const ALERT_MAX_AGE_MS = 3 * 3_600_000;
/** An aircraft unseen for longer may have landed and left again in between, so its flights are asked for. */
export const QUIET_MS = 10 * 60_000;
/** The reply that shows an aircraft and the flight that ends there are not written in the same moment. */
const SLACK_MS = 5_000;

/** `offset` is the backend's clock minus this device's. */
export function sightOf(c: Craft, offset: number): Sight {
  const at = (ms: number) => Math.round(ms + offset);
  if (c.estimated) return { phase: 'air', at: at(c.estimated.lastAt), since: null };
  if (c.inferred) return { phase: 'ground', at: at(c.inferred.since), since: null };
  return { phase: c.ground || c.parked ? 'ground' : 'air', at: at(c.fixAt), since: c.parkedSince === null ? null : at(c.parkedSince) };
}

/**
 * One check of one aircraft. `legs` is undefined before its flights were asked for, and null when that failed.
 * With `ask`, call again with them: `memory` and `event` say nothing yet.
 *
 * - The first check of an aircraft tells nothing: whatever it is doing began before.
 * - An aircraft missing from the reply only went silent. That is never told, and what was known of it is kept.
 * - A change the flights do not bear out is not told, and is looked at again by the next check.
 */
export function checkAircraft(before: Memory | undefined, sight: Sight | null, legs: Leg[] | null | undefined, now: number): Step {
  const quiet = (memory: Memory): Step => ({ memory, event: null, ask: false });
  if (!before) return quiet(sight ? { phase: sight.phase, at: sight.at } : { phase: null, at: now });
  if (!sight) return quiet(before);
  const seen: Memory = { phase: sight.phase, at: Math.max(before.at, sight.at) };
  const gap = sight.at - before.at;
  const sameStay = sight.phase === 'ground' && sight.since !== null && sight.since <= before.at;
  if (before.phase === sight.phase ? gap < QUIET_MS || sameStay : before.phase === null && gap <= 0) return quiet(seen);
  if (legs === undefined) return { memory: before, event: null, ask: true };
  if (legs === null) return quiet(before);

  const leg = legs.find((l) => !l.source);
  if (!leg) return quiet(sight.phase === 'ground' && before.phase === null ? seen : before);
  if (leg.status !== (sight.phase === 'air' ? 'airborne' : 'landed')) return quiet(before);
  const { from, to } = legSpan(leg, now);
  const begun = from > before.at;
  const happened = sight.phase === 'air'
    ? begun
    : begun || (before.phase === 'air' ? to >= before.at - SLACK_MS : before.phase === null && leg.landed !== null && leg.landed > before.at);
  const at = sight.phase === 'air' ? from : to;
  if (!happened || now - at > ALERT_MAX_AGE_MS) return quiet(seen);
  return { memory: seen, event: { kind: sight.phase === 'air' ? 'takeoff' : 'landing', leg }, ask: false };
}

/** The newest flights of an aircraft that the backend heard itself. Its archive is never news, so it is not asked for. */
export const newestLegsPath = (hex: string): string => `/v1/aircraft/${hex}/flights?limit=3`;

/** "VLG1075 (EC-LLJ)", as the Android app names an aircraft in an alert. */
export function aircraftName(leg: Pick<Leg, 'callsign' | 'reg' | 'hex'>): string {
  if (leg.callsign && leg.reg) return `${leg.callsign} (${leg.reg})`;
  return leg.callsign || leg.reg || leg.hex.toUpperCase();
}

export function alertText(event: StarEvent, place: (p: Place) => string, clock: (ms: number) => string): { title: string; body: string } {
  const { leg } = event;
  const name = aircraftName(leg);
  if (event.kind === 'takeoff') {
    if (leg.takeoff !== null) return { title: `${name} took off`, body: `${leg.origin ? `From ${place(leg.origin)} at` : 'At'} ${clock(leg.takeoff)}` };
    return { title: `${name} is in the air`, body: `First heard at ${clock(leg.firstSeen)}${leg.origin ? `, leaving ${place(leg.origin)}` : ''}. The take-off itself was not heard.` };
  }
  if (leg.landed === null) {
    return { title: `${name} is on the ground`, body: `${leg.destination ? `At ${place(leg.destination)}. ` : ''}The landing itself was not heard; last heard in the air at ${clock(leg.lastSeen)}.` };
  }
  const flew = leg.takeoff !== null ? ` · flew ${span(leg.landed - leg.takeoff)}` : '';
  return { title: `${name} landed`, body: `${leg.destination ? `At ${place(leg.destination)} at` : 'At'} ${clock(leg.landed)}${leg.origin ? ` from ${place(leg.origin)}` : ''}${flew}` };
}

/** What the last check saw, kept in this browser so that the tabs of one browser tell an event once. Backend time. */
export type Book = { checkedAt: number; aircraft: Record<string, Memory> };

export const BOOK_KEY = 'skytrace.favourites.seen';
export const NO_BOOK: Book = { checkedAt: 0, aircraft: {} };

export function parseBook(raw: string | null): Book {
  let body: unknown;
  try {
    body = JSON.parse(raw || 'null');
  } catch {
    return NO_BOOK;
  }
  const b = (body && typeof body === 'object' ? body : {}) as Record<string, unknown>;
  if (b.v !== 1 || typeof b.checkedAt !== 'number' || !b.aircraft || typeof b.aircraft !== 'object' || Array.isArray(b.aircraft)) return NO_BOOK;
  const aircraft: Record<string, Memory> = {};
  for (const [hex, row] of Object.entries(b.aircraft as Record<string, unknown>)) {
    const r = (row && typeof row === 'object' ? row : {}) as Record<string, unknown>;
    if (!/^[0-9a-f]{6}$/.test(hex) || typeof r.at !== 'number' || (r.phase !== 'air' && r.phase !== 'ground' && r.phase !== null)) continue;
    aircraft[hex] = { phase: r.phase, at: r.at };
  }
  return { checkedAt: b.checkedAt, aircraft };
}

export const formatBook = (book: Book): string => JSON.stringify({ v: 1, ...book });
