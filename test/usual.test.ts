import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { parseBoard, parseStats, type AirportBoard } from '../src/legs.ts';
import { habitTallyText, offText, seenText, usualDetail, usualEmpty, usualNote, usualTime } from '../src/usual.ts';

const fixture = (name: string): unknown => JSON.parse(readFileSync(new URL(`../contract/fixtures/${name}.json`, import.meta.url), 'utf8'));
const clock = (ms: number) => new Date(ms).toISOString().slice(11, 16);
const weekday = (ms: number) => new Date(ms).toLocaleDateString('en-GB', { weekday: 'long', timeZone: 'UTC' });
const place = (p: { iata: string }) => p.iata;
const board = parseBoard(fixture('v1_board_usual')) as AirportBoard;
const usual = board.usual!;
const now = board.serverNow;

test('contract: a board says what usually leaves and arrives, apart from the flights heard', () => {
  assert.deepEqual([usual.counts, usual.departuresHeard, usual.arrivalsHeard, usual.aheadMs], [{ departures: 3, arrivals: 1 }, true, true, 4 * 3_600_000]);
  const [late, due, weekly] = usual.departures;
  assert.deepEqual(
    [late!.callsign, late!.origin.iata, late!.destination!.iata, late!.usual - now, late!.window, late!.late, late!.seen, late!.of, late!.weekday],
    ['BAW283', 'LHR', 'JFK', -50 * 60_000, 25, true, 7, 7, null],
  );
  assert.deepEqual([due!.callsign, due!.late, weekly!.callsign, weekly!.weekday], ['RYR922', false, 'TOM9CB', { seen: 2, of: 2 }]);
  assert.deepEqual([usual.arrivals[0]!.callsign, usual.arrivals[0]!.leaves - now], ['BAW2773', 40 * 60_000]);
  // None of them is among the flights heard, and none is counted there.
  assert.deepEqual([board.counts.departures, board.departures.map((l) => l.callsign)], [1, ['BAW117']]);
  assert.deepEqual(board.departures[0]!.habit, { usual: now - 35 * 60_000, off: 14, window: 25 });
  // A backend from before the lists says nothing about them, and neither does the app.
  const { usual: _, ...older } = fixture('v1_board_usual') as Record<string, unknown>;
  assert.equal(parseBoard(older)!.usual, null);
  assert.equal(parseBoard(fixture('v1_board'))!.arrivals[0]!.habit, null);
});

test('a usual flight is worded as a habit: about when, how wide, and on how many days', () => {
  const [late, due, weekly] = usual.departures;
  assert.equal(usualTime(due!, clock), 'about 11:05');
  assert.equal(usualDetail(due!, 'departures', now, place, weekday), 'usually to BCN · within 25 min of that time · seen on 7 of the last 7 days');
  assert.equal(usualDetail(late!, 'departures', now, place, weekday), 'not heard leaving, 50 min past its usual time · usually to JFK · seen on 7 of the last 7 days');
  assert.match(usualDetail(weekly!, 'departures', now, place, weekday), /seen on the last 2 Tuesdays$/);
  assert.equal(usualDetail(usual.arrivals[0]!, 'arrivals', now, place, weekday), 'usually from BCN · within 25 min of that time · seen on 7 of the last 7 days');
  assert.match(usualDetail({ ...late!, usual: now + 60_000 }, 'arrivals', now, place, weekday), /^not heard leaving LHR, 50 min past its usual time · usually from LHR/);
  assert.match(usualDetail({ ...due!, destination: null }, 'departures', now, place, weekday), /^to more than one place · /);
});

test('the days are counted as they were: of a week, of one weekday, or of one day', () => {
  const row = usual.departures[2]!;
  assert.equal(seenText({ ...row, weekday: null, seen: 4, of: 5 }, weekday), 'seen on 4 of the last 5 days');
  assert.equal(seenText({ ...row, weekday: null, seen: 1, of: 1 }, weekday), 'seen on the last day heard');
  assert.equal(seenText({ ...row, weekday: { seen: 1, of: 1 } }, weekday), 'seen last Tuesday');
  assert.equal(seenText({ ...row, weekday: { seen: 2, of: 3 } }, weekday), 'seen on 2 of the last 3 Tuesdays');
});

test('how far a flight left from its usual time is said of the usual time, not of a plan', () => {
  assert.equal(offText({ usual: 0, off: 14, window: 25 }), 'left 14 min after its usual time');
  assert.equal(offText({ usual: 0, off: -9, window: 25 }), 'left 9 min before its usual time');
  // The usual time is known to 5 minutes.
  assert.equal(offText({ usual: 0, off: 5, window: 25 }), 'left at its usual time');
  assert.equal(offText({ usual: 0, off: 75, window: 25 }), 'left 1 h 15 min after its usual time');
});

test('the lists say what they are, why they are empty, and when little is heard', () => {
  assert.match(usualNote(usual, 'departures'), /not a schedule/);
  assert.match(usualNote({ ...usual, departuresHeard: false }, 'departures'), /Take-offs are not heard well here now, so a flight listed may have left already\.$/);
  assert.match(usualNote({ ...usual, arrivalsHeard: false }, 'arrivals'), /may be on its way already\.$/);
  assert.match(usualEmpty(usual, 'departures'), /^No flight number is known to leave here in the next 4 hours/);
  assert.match(usualEmpty(usual, 'departures'), /two days or more/);
  assert.match(usualEmpty({ ...usual, departuresHeard: false }, 'departures'), /Take-offs are not heard well here/);
  const said = [
    ...(['departures', 'arrivals'] as const).flatMap((way) => [usualNote(usual, way), usualEmpty(usual, way), ...usual[way].map((r) => usualDetail(r, way, now, place, weekday))]),
    offText({ usual: 0, off: 14, window: 25 }),
  ];
  for (const text of said) assert.doesNotMatch(text, /delayed|cancell?ed|scheduled|on time/i);
});

test('the statistics say how many of the listed flights left within their window', () => {
  assert.equal(habitTallyText({ listed: 1660, inWindow: 1372, outside: 142, unheard: 146 }), '83% of 1,660 flights listed as usually leaving in the last 7 days left within the time given. 9% left outside it and 9% were not heard leaving.');
  assert.equal(habitTallyText({ listed: 0, inWindow: 0, outside: 0, unheard: 0 }), null);
  assert.deepEqual(parseStats(fixture('v1_stats'))!.habits, { listed: 0, inWindow: 0, outside: 0, unheard: 0 });
  const { habits: _, ...older } = fixture('v1_stats') as Record<string, unknown>;
  assert.equal(parseStats(older)!.habits, null);
});
