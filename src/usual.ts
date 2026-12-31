import { localClock, span, type Clock } from './flight.ts';
import type { Habit, HabitTally, Place, Usual, UsualRow } from './legs.ts';

/**
 * Words for what usually leaves an airport and arrives there. The backend learned it from the
 * flights it heard on the days before, and nothing here is a schedule: every sentence says
 * "usually" or "seen", and none says what a flight should do today.
 */

export type Way = 'departures' | 'arrivals';

const int = (n: number) => Math.round(n).toLocaleString('en-US');
const localWeekday = (ms: number) => new Date(ms).toLocaleDateString('en-GB', { weekday: 'long' });

/** "about 08:05". */
export const usualTime = (row: UsualRow, clock: Clock = localClock): string => `about ${clock(row.usual)}`;

/** "seen on 4 of the last 5 days", or for a flight that keeps to some days of the week "seen on the last 2 Tuesdays". */
export function seenText(row: UsualRow, weekday: (ms: number) => string = localWeekday): string {
  if (row.weekday) {
    const { seen, of } = row.weekday;
    const day = weekday(row.leaves);
    if (of === 1) return `seen last ${day}`;
    return seen === of ? `seen on the last ${of} ${day}s` : `seen on ${seen} of the last ${of} ${day}s`;
  }
  return row.of === 1 ? 'seen on the last day heard' : `seen on ${row.seen} of the last ${row.of} days`;
}

/** The line of a row: where it usually goes or comes from, how wide its time is, and what that rests on. */
export function usualDetail(row: UsualRow, way: Way, now: number, place: (p: Place) => string, weekday: (ms: number) => string = localWeekday): string {
  const other = way === 'arrivals' ? `usually from ${place(row.origin)}` : row.destination ? `usually to ${place(row.destination)}` : 'to more than one place';
  const past = `${span(Math.max(0, now - row.leaves))} past its usual time`;
  return [
    row.late ? `not heard leaving${way === 'arrivals' ? ` ${row.origin.iata || row.origin.icao}` : ''}, ${past}` : '',
    other,
    row.late ? '' : `within ${row.window} min of that time`,
    seenText(row, weekday),
  ].filter(Boolean).join(' · ');
}

/** "left 12 min after its usual time". The usual time is known to 5 minutes, so nearer than that is at it. */
export function offText(habit: Habit): string {
  if (Math.abs(habit.off) <= 5) return 'left at its usual time';
  return `left ${span(Math.abs(habit.off) * 60_000)} ${habit.off > 0 ? 'after' : 'before'} its usual time`;
}

const unheard = (usual: Usual, way: Way): string => {
  if (way === 'departures') return usual.departuresHeard ? '' : ' Take-offs are not heard well here now, so a flight listed may have left already.';
  return usual.arrivalsHeard ? '' : ' Flights to here are not heard well now, so one listed may be on its way already.';
};

/** The sentence over a list that has rows. */
export function usualNote(usual: Usual, way: Way): string {
  return `Learned from the flights heard on the days before, not a schedule: nothing here knows whether a flight goes today.${unheard(usual, way)}`;
}

/** The sentence in place of an empty list. */
export function usualEmpty(usual: Usual, way: Way): string {
  const hours = Math.round(usual.aheadMs / 3_600_000);
  const what = `No flight number is known to ${way === 'departures' ? 'leave' : 'arrive'} here in the next ${hours} hours that was not heard yet.`;
  const why = way === 'departures' && !usual.departuresHeard
    ? ' Take-offs are not heard well here, so little is learned of them.'
    : ' One is listed once it was heard around the same time on two days or more.';
  return what + why;
}

/** How the flights listed as usually leaving turned out, as the backend counted them. Null before it counted any. */
export function habitTallyText(t: HabitTally): string | null {
  if (!t.listed) return null;
  const share = (n: number) => `${Math.round((n / t.listed) * 100)}%`;
  return `${share(t.inWindow)} of ${int(t.listed)} ${t.listed === 1 ? 'flight' : 'flights'} listed as usually leaving in the last 7 days left within the time given. ${share(t.outside)} left outside it and ${share(t.unheard)} were not heard leaving.`;
}
