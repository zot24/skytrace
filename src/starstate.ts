// What the list of favourites says of each one now. Only what the backend measured or predicted, in the words
// the panels use: a silent aircraft is "not heard now", and nothing is guessed about it.

import { expectShort } from './expect.ts';
import { parkedFact, type Clock } from './flight.ts';
import { ageText, altText, silentFor, speedText } from './format.ts';
import { routeText, type AirportBoard, type Leg } from './legs.ts';
import { estimatedText, inferredText, type Craft, type Place } from './traffic.ts';

/** `wait`: not asked yet. `quiet`: nobody hears it now. */
export type StarState = { state: 'air' | 'ground' | 'quiet' | 'wait'; text: string };
export type Say = { now: number; clock: Clock; place: (p: Place) => string };

const HEARD_NOW_MS = 60_000;
const DAY_MS = 86_400_000;
const code = (p: Place) => p.iata || p.name || p.icao;
const line = (...parts: (string | null | false | undefined)[]) => parts.filter(Boolean).join(' · ');
const ahead = (leg: Leg) => [leg.origin && `from ${code(leg.origin)}`, leg.predicted && expectShort(leg.predicted)] as const;
const WAIT: StarState = { state: 'wait', text: 'Asking…' };

/** "13:56", "Tue 12:02", and "12 d ago" once a weekday could be either of two. */
function when(ms: number, { now, clock }: Say): string {
  if (now - ms > 6 * DAY_MS) return ageText(now - ms);
  return clock(ms, new Date(ms).toDateString() !== new Date(now).toDateString());
}

/**
 * `craft` is the aircraft in the batched reply: null when that lists it nowhere, undefined before it came.
 * `leg` is its newest flight: null when it has none, undefined when it was not asked for or not answered yet.
 */
export function aircraftNow(craft: Craft | null | undefined, leg: Leg | null | undefined, say: Say): StarState {
  if (craft === undefined) return WAIT;
  const { now, clock, place } = say;
  if (craft === null) {
    if (leg === null) return { state: 'quiet', text: 'Not heard in the last 30 days' };
    if (!leg) return { state: 'quiet', text: 'Not heard now' };
    const ago = `last heard ${leg.status === 'airborne' ? 'in the air ' : ''}${ageText(now - leg.lastSeen)}`;
    if (leg.status === 'landed') return { state: 'quiet', text: line('Not heard now', leg.destination ? `${ago}, landing at ${place(leg.destination)}` : ago) };
    return { state: 'quiet', text: line(leg.status === 'lost' ? 'Contact lost' : 'Not heard now', ago, ...ahead(leg)) };
  }
  if (craft.estimated) return { state: 'quiet', text: line(estimatedText(craft.estimated, now), craft.estimated.to && `towards ${craft.estimated.to}`) };
  if (craft.inferred) {
    const text = inferredText(craft.inferred, place(craft.inferred.airport));
    return { state: 'quiet', text: line(text[0]!.toUpperCase() + text.slice(1), `last heard ${ageText(now - craft.inferred.since)}`) };
  }
  if (craft.parked) {
    return {
      state: 'ground',
      text: line(craft.parkedAt ? `On the ground at ${place(craft.parkedAt)}` : 'On the ground', craft.parkedSince !== null && `parked since ${parkedFact(craft.parkedSince, now, clock)}`, silentFor(now - craft.fixAt)),
    };
  }
  if (craft.ground) {
    const doing = craft.gs > 3 ? 'Taxiing' : 'On the ground';
    const down = leg?.status === 'landed' ? leg : null;
    return { state: 'ground', text: line(down?.destination ? `${doing} at ${place(down.destination)}` : doing, down && (down.landed !== null ? `landed ${when(down.landed, say)}` : 'landing not heard')) };
  }
  const flying = leg?.status === 'airborne' ? leg : null;
  const age = now - craft.fixAt;
  return {
    state: 'air',
    text: line(craft.callsign ? `In the air as ${craft.callsign}` : 'In the air', altText(craft), speedText(craft), ...(flying ? ahead(flying) : []), age > HEARD_NOW_MS && `heard ${ageText(age)}`),
  };
}

/** `leg` is the newest flight under the number, and `craft` the aircraft that flies it now, when it is known. */
export function flightNow(leg: Leg | null | undefined, craft: Craft | null | undefined, say: Say): StarState {
  if (leg === undefined) return WAIT;
  if (leg === null) return { state: 'quiet', text: 'No flight heard in the last 30 days' };
  const who = leg.reg || leg.hex.toUpperCase();
  if (leg.status === 'airborne') {
    const heard = craft && craft.hex === leg.hex && !craft.ground && !craft.parked && !craft.estimated && !craft.inferred ? craft : null;
    return { state: 'air', text: line('In the air', ...ahead(leg), heard && altText(heard), heard && speedText(heard), who) };
  }
  if (leg.status === 'lost') return { state: 'quiet', text: line('Contact lost', `last heard ${ageText(say.now - leg.lastSeen)}`, routeText(leg), who) };
  return { state: 'ground', text: line('Not flying', leg.landed !== null ? `last landed ${when(leg.landed, say)}` : `last heard ${when(leg.lastSeen, say)}, landing not heard`, routeText(leg), who) };
}

/** An airport by the counts of its board. Null when the backend keeps none for it. */
export function airportNow(board: AirportBoard | null | undefined): StarState {
  if (board === undefined) return WAIT;
  if (board === null) return { state: 'quiet', text: 'This server keeps no board for it' };
  const { arrivals, departures, ground, groundInferred } = board.counts;
  const n = (v: number) => v.toLocaleString('en-US');
  return {
    state: 'ground',
    text: line(`${n(ground)} on the ground${groundInferred ? `, ${n(groundInferred)} more last seen landing there` : ''}`, `${n(arrivals)} landed and ${n(departures)} left in the last ${Math.round(board.windowMs / 3_600_000)} hours`),
  };
}

/** Whether the aircraft's newest flight says what the batched reply cannot: where to, where it stands, or when it was last heard. */
export function wantsLeg(craft: Craft | null | undefined): boolean {
  return craft === null || (craft !== undefined && !craft.parked && !craft.estimated && !craft.inferred);
}
