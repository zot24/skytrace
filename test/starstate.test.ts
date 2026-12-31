import { test } from 'node:test';
import assert from 'node:assert/strict';
import { aircraftNow, airportNow, flightNow, wantsLeg } from '../src/starstate.ts';
import { parseLeg, parseBoard, type Leg } from '../src/legs.ts';
import { parseLookup, type Craft } from '../src/traffic.ts';
import { readFileSync } from 'node:fs';

const MIN = 60_000;
const NOW = Date.UTC(2026, 11, 30, 14, 2);
const clock = (ms: number, withDay?: boolean) => `${withDay ? `${['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'][new Date(ms).getUTCDay()]} ` : ''}${new Date(ms).toISOString().slice(11, 16)}`;
const say = { now: NOW, clock, place: (p: { iata: string; icao: string; name?: string }) => (p.name ? p.name : ({ BCN: 'BCN · Barcelona', MAD: 'MAD · Madrid', LHR: 'LHR · London' } as Record<string, string>)[p.iata] ?? p.icao) };
const BCN = { icao: 'LEBL', iata: 'BCN', lat: 41.2971, lon: 2.0785 };
const MAD = { icao: 'LEMD', iata: 'MAD', lat: 40.4719, lon: -3.5626 };

const row = (over: Record<string, unknown>): Craft => parseLookup({ now: NOW, ac: [{ hex: '344099', flight: 'VLG1075', r: 'EC-LLJ', t: 'A320', alt_baro: 36000, gs: 452.4, track: 70, lat: 41, lon: 1, seen_pos: 3, ...over }] }, NOW)[0]!;
function leg(over: Record<string, unknown> = {}): Leg {
  return parseLeg({
    id: '344099-1', icao: '344099', callsign: 'VLG1075', reg: 'EC-LLJ', type: 'A320', status: 'airborne', first_seen_ms: NOW - 50 * MIN, takeoff_ms: NOW - 49 * MIN, landed_ms: null, last_seen_ms: NOW,
    origin: MAD, destination: null, predicted: { destination: BCN, source: 'learned', confidence: 0.86, observations: 12, distance_remaining_km: 200, eta_ms: NOW + 20 * MIN }, ...over,
  })!;
}

test('state of an aircraft in the air: height, speed, and where to when the backend expects it', () => {
  assert.deepEqual(aircraftNow(row({}), leg(), say), { state: 'air', text: 'In the air as VLG1075 · 36,000 ft · 452 kt · from MAD · expected BCN, 86%' });
  // No flight read yet, or none known: what is measured is said, and nothing is made up.
  assert.equal(aircraftNow(row({}), undefined, say).text, 'In the air as VLG1075 · 36,000 ft · 452 kt');
  assert.equal(aircraftNow(row({ flight: '' }), leg({ predicted: null, origin: null }), say).text, 'In the air · 36,000 ft · 452 kt');
  // The flight before is not where it is going now.
  assert.equal(aircraftNow(row({}), leg({ status: 'landed', destination: MAD }), say).text, 'In the air as VLG1075 · 36,000 ft · 452 kt');
  assert.match(aircraftNow(row({ lat: undefined, lon: undefined, seen_pos: undefined, lastPosition: { lat: 41, lon: 1, seen_pos: 150 } }), null, say).text, / · heard 3 min ago$/);
});

test('state of an aircraft on the ground: where and since when', () => {
  const parked = row({ alt_baro: 'ground', lat: undefined, lon: undefined, seen_pos: undefined, lastPosition: { lat: 41.29, lon: 2.07, seen_pos: 600 }, parked_since: NOW - 190 * MIN, parked_at: { ...BCN, kind: 'airport' } });
  assert.deepEqual(aircraftNow(parked, undefined, say), { state: 'ground', text: 'On the ground at BCN · Barcelona · parked since 10:52 · 3 h 10 min' });
  const long = row({ alt_baro: 'ground', lat: undefined, lon: undefined, seen_pos: undefined, lastPosition: { lat: 41.29, lon: 2.07, seen_pos: 12 * 86_400 }, parked_since: NOW - 13 * 86_400_000 });
  assert.equal(aircraftNow(long, undefined, say).text, 'On the ground · parked since Thu 14:02 · 13 d 0 h · not heard for 12 days');
  // Heard on the ground and not parked, or parked with its transponder on: the place and the time are its last flight's.
  const down = leg({ status: 'landed', destination: BCN, landed_ms: NOW - 6 * MIN, last_seen_ms: NOW - 6 * MIN });
  assert.equal(aircraftNow(row({ alt_baro: 'ground', gs: 14 }), down, say).text, 'Taxiing at BCN · Barcelona · landed 13:56');
  assert.equal(aircraftNow(row({ alt_baro: 'ground', gs: 0 }), down, say).text, 'On the ground at BCN · Barcelona · landed 13:56');
  assert.equal(aircraftNow(row({ alt_baro: 'ground', gs: 0 }), leg({ status: 'landed', destination: BCN, landing: 'found', last_seen_ms: NOW - 30 * MIN }), say).text, 'On the ground at BCN · Barcelona · landing not heard');
  assert.equal(aircraftNow(row({ alt_baro: 'ground', gs: 0 }), undefined, say).text, 'On the ground');
});

test('state of an aircraft nobody hears: last heard when, and never a landing made up', () => {
  assert.deepEqual(aircraftNow(null, leg({ status: 'lost', last_seen_ms: NOW - 180 * MIN }), say), { state: 'quiet', text: 'Contact lost · last heard 3 h ago · from MAD' });
  assert.equal(aircraftNow(null, leg({ last_seen_ms: NOW - 8 * MIN }), say).text, 'Not heard now · last heard in the air 8 min ago · from MAD · expected BCN, 86%');
  assert.equal(aircraftNow(null, leg({ status: 'landed', destination: BCN, landed_ms: NOW - 40 * 24 * 60 * MIN, last_seen_ms: NOW - 40 * 24 * 60 * MIN }), say).text, 'Not heard now · last heard 40 d ago, landing at BCN · Barcelona');
  assert.equal(aircraftNow(null, null, say).text, 'Not heard in the last 30 days');
  assert.equal(aircraftNow(null, undefined, say).text, 'Not heard now');
  assert.deepEqual(aircraftNow(undefined, undefined, say), { state: 'wait', text: 'Asking…' });

  const fixture = (name: string): { now: number } => JSON.parse(readFileSync(new URL(`../contract/fixtures/${name}.json`, import.meta.url), 'utf8'));
  const est = fixture('v2_hex_estimated');
  assert.deepEqual(aircraftNow(parseLookup(est, est.now)[0]!, undefined, { ...say, now: est.now }), { state: 'quiet', text: 'Estimated position · last heard 1 h 12 min ago · towards LHR' });
  const inf = fixture('v2_hex_inferred');
  assert.deepEqual(aircraftNow(parseLookup(inf, inf.now)[0]!, undefined, { ...say, now: inf.now }), { state: 'quiet', text: 'Last seen landing at KBKL, not heard on the ground · last heard 45 min ago' });
});

test('state of a flight number and of an airport', () => {
  assert.deepEqual(flightNow(leg(), row({}), say), { state: 'air', text: 'In the air · from MAD · expected BCN, 86% · 36,000 ft · 452 kt · EC-LLJ' });
  assert.equal(flightNow(leg(), undefined, say).text, 'In the air · from MAD · expected BCN, 86% · EC-LLJ');
  // The aircraft that flew it is on another flight by now: its height is not this flight's.
  assert.equal(flightNow(leg({ status: 'landed', destination: BCN, landed_ms: NOW - 60 * MIN, last_seen_ms: NOW - 60 * MIN }), row({}), say).text, 'Not flying · last landed 13:02 · MAD → BCN · EC-LLJ');
  assert.equal(flightNow(leg({ status: 'landed', destination: BCN, landed_ms: NOW - 26 * 60 * MIN, last_seen_ms: NOW - 26 * 60 * MIN }), undefined, say).text, 'Not flying · last landed Tue 12:02 · MAD → BCN · EC-LLJ');
  assert.equal(flightNow(leg({ status: 'lost', last_seen_ms: NOW - 60 * MIN }), undefined, say).text, 'Contact lost · last heard 60 min ago · MAD → — · EC-LLJ');
  assert.equal(flightNow(null, undefined, say).text, 'No flight heard in the last 30 days');
  assert.deepEqual(flightNow(undefined, undefined, say), { state: 'wait', text: 'Asking…' });
  const board = parseBoard(JSON.parse(readFileSync(new URL('../contract/fixtures/v1_board_inferred.json', import.meta.url), 'utf8')))!;
  assert.match(airportNow(board).text, /^\d+ on the ground(, \d+ more last seen landing there)? · \d+ landed and \d+ left in the last 12 hours$/);
  assert.equal(airportNow(null).text, 'This server keeps no board for it');
  assert.equal(airportNow(undefined).text, 'Asking…');
});

test('an aircraft\'s flight is asked for only where the batched reply leaves something unsaid', () => {
  const parked = row({ alt_baro: 'ground', lat: undefined, lon: undefined, seen_pos: undefined, lastPosition: { lat: 41.29, lon: 2.07, seen_pos: 600 }, parked_since: NOW, parked_at: { ...BCN, kind: 'airport' } });
  assert.equal(wantsLeg(parked), false);
  assert.equal(wantsLeg(row({})), true, 'where it is going');
  assert.equal(wantsLeg(row({ alt_baro: 'ground' })), true, 'where it is and since when');
  assert.equal(wantsLeg(null), true, 'when it was last heard');
  assert.equal(wantsLeg(undefined), false, 'not before the batched reply');
});
