import { test } from 'node:test';
import assert from 'node:assert/strict';
import { groupByDay, landingText, legFacts, legSpan, parseBoard, parseInferred, parseLeg, parseLegTrack, parseStats, routeText, type Leg } from '../src/legs.ts';
import { silentFor } from '../src/format.ts';
import { cleanSquawk, emergencyLabel, emergencyOf, isDistress } from '../src/emergency.ts';
import { flightNumberLike } from '../src/search.ts';
import { craftFromV2 } from '../src/traffic.ts';

const T0 = 1_800_000_000_000;
const MIN = 60_000;
const clock = (ms: number) => `@${Math.round((ms - T0) / MIN)}`;
const name = (p: { icao: string }) => p.icao;

const row = (over: Record<string, unknown> = {}) => ({
  id: 'abc123-1800000000000', icao: 'ABC123', callsign: 'TST1 ', reg: null, type: null, status: 'airborne',
  first_seen_ms: T0, takeoff_ms: null, takeoff_observed: false, landed_ms: null, landing_observed: false, last_seen_ms: T0 + 30 * MIN,
  origin: null, destination: null, max_alt_ft: null, distance_km: 210.4, touch_and_goes: 0, last: { lat: 1, lon: 2, alt_ft: null },
  ...over,
});
const leg = (over: Record<string, unknown> = {}): Leg => parseLeg(row(over))!;

test('a leg: nulls become empty text, and a row without an id or a start is not a leg', () => {
  const l = leg();
  assert.deepEqual([l.hex, l.callsign, l.reg, l.type, l.takeoff, l.landed, l.origin, l.destination, l.maxAlt], ['abc123', 'TST1', '', '', null, null, null, null, null]);
  assert.equal(parseLeg(row({ id: '' })), null);
  assert.equal(parseLeg(row({ first_seen_ms: null })), null);
  assert.equal(parseLeg(null), null);
  assert.equal(parseLeg([1, 2]), null);
  // An airport without its position cannot be put on the map, so it is no airport.
  assert.equal(leg({ origin: { icao: 'EGLL', iata: 'LHR' } }).origin, null);
  assert.equal(leg({ origin: { icao: 'LFXY', iata: null, lat: 1, lon: 2 } }).origin!.iata, '');
});

test('a leg in the air first heard flying: tracked for, no origin, no destination', () => {
  const l = leg();
  assert.equal(routeText(l), '');
  assert.deepEqual(legFacts(l, T0 + 45 * MIN, name, clock), [
    { label: 'First heard', value: '@0' },
    { label: 'Tracked for', value: '45 min' },
  ]);
  assert.deepEqual(legSpan(l, T0 + 45 * MIN), { from: T0, to: T0 + 45 * MIN });
});

test('a leg in the air whose take-off was heard: from, took off, time flying', () => {
  const l = leg({ takeoff_ms: T0 + MIN, origin: { icao: 'EGLL', iata: 'LHR', lat: 51.47, lon: -0.46 } });
  assert.equal(routeText(l), 'LHR → —');
  assert.deepEqual(legFacts(l, T0 + 61 * MIN, name, clock), [
    { label: 'From', value: 'EGLL' },
    { label: 'Took off', value: '@1' },
    { label: 'Time flying', value: '1 h 0 min' },
  ]);
});

test('a leg that ended: landed with or without the landing heard, or lost', () => {
  const dest = { icao: 'LEBL', iata: 'BCN', lat: 41.3, lon: 2.08 };
  const heard = leg({ status: 'landed', takeoff_ms: T0 + MIN, landed_ms: T0 + 121 * MIN, last_seen_ms: T0 + 121 * MIN, destination: dest });
  assert.deepEqual(legFacts(heard, T0 + 500 * MIN, name, clock).slice(-2), [{ label: 'Took off', value: '@1' }, { label: 'Landed', value: '@121 after 2 h 0 min' }]);
  assert.equal(routeText(heard), '— → BCN');
  const unheard = leg({ status: 'landed', last_seen_ms: T0 + 90 * MIN, destination: dest });
  assert.deepEqual(legFacts(unheard, T0 + 500 * MIN, name, clock).slice(-1), [{ label: 'Landed', value: 'not heard' }]);
  assert.deepEqual(legSpan(unheard, T0 + 500 * MIN), { from: T0, to: T0 + 90 * MIN });
  const lost = leg({ status: 'lost', last_seen_ms: T0 + 200 * MIN });
  assert.deepEqual(legFacts(lost, T0 + 500 * MIN, name, clock).slice(-1), [{ label: 'Last heard', value: '@200 after 3 h 20 min' }]);
  // An airport with no IATA code goes by its ICAO code.
  assert.equal(routeText(leg({ origin: { icao: 'LFXY', iata: null, lat: 1, lon: 2 }, destination: dest })), 'LFXY → BCN');
});

test('a track: rows out of order or repeated are dropped, and a missing track stays missing', () => {
  const body = { now_ms: T0, flight: row(), points: [[T0, 1, 2, 0, 10, 90], [T0, 1, 2, 0, 10, 90], [T0 + 1000, 1.1, 2.1, null, null, null], [T0 + 500, 9, 9, 0, 0, 0], 'junk', [T0 + 2000, 'x', 2, 0, 0, 0]] };
  assert.deepEqual(parseLegTrack(body)!.points, [{ t: T0, lat: 1, lon: 2, alt: 0, gs: 10, track: 90 }, { t: T0 + 1000, lat: 1.1, lon: 2.1, alt: 0, gs: 0 }]);
  assert.equal(parseLegTrack({ flight: row() }), null);
  assert.equal(parseLegTrack({ points: [] }), null);
});

test('a board or statistics reply that is something else is not read as empty', () => {
  for (const body of [null, 'x', [], {}, { error: 'not found' }, { arrivals: [], departures: [] }]) {
    assert.equal(parseBoard(body), null);
    assert.equal(parseStats(body), null);
  }
  const board = parseBoard({ now_ms: 5, arrivals: [row(), { junk: 1 }], departures: [], ground: [{ icao: 'AAA111', lat: 1, lon: 2, state: 'parked', since_ms: 3 }, { icao: 'x' }] })!;
  assert.deepEqual([board.arrivals.length, board.ground.length, board.ground[0]!.hex, board.ground[0]!.parked, board.ground[0]!.leg], [1, 1, 'aaa111', true, null]);
  // Without `counts`, the lists are as long as they are.
  assert.deepEqual(board.counts, { arrivals: 1, arrivalsInferred: 0, inbound: 0, departures: 0, ground: 1, groundInferred: 0 });
});

test('legs are grouped under the day they began on, keeping their order', () => {
  const items = [5, 4, 3, 1].map((d) => ({ at: d * 86_400_000 + (d === 4 ? 0 : 1000) }));
  const day = (ms: number) => `day ${Math.floor(ms / 86_400_000) === 4 ? 5 : Math.floor(ms / 86_400_000)}`;
  assert.deepEqual(groupByDay(items, (x) => x.at, day).map((g) => [g.day, g.items.length]), [['day 5', 2], ['day 3', 1], ['day 1', 1]]);
  assert.deepEqual(groupByDay([], () => 0, day), []);
});

test('emergency: the squawk decides first, then the status the transponder sends', () => {
  assert.equal(emergencyOf('7500', 'none'), 'unlawful');
  assert.equal(emergencyOf('7600', ''), 'nordo');
  assert.equal(emergencyOf('7700', 'lifeguard'), 'general');
  assert.equal(emergencyOf('2000', 'none'), '');
  assert.equal(emergencyOf('', ''), '');
  assert.equal(emergencyOf('1000', 'minfuel'), 'minfuel');
  assert.equal(isDistress('general') && isDistress('nordo') && isDistress('unlawful') && isDistress('downed'), true);
  assert.equal(isDistress('lifeguard') || isDistress('minfuel') || isDistress(''), false);
  assert.equal(emergencyLabel('nordo'), 'Radio failure');
  assert.equal(emergencyLabel('something new'), 'Emergency status');
  assert.deepEqual([cleanSquawk('0237'), cleanSquawk(' 7700 '), cleanSquawk('78'), cleanSquawk('9999'), cleanSquawk(7700), cleanSquawk(null)], ['0237', '7700', '', '', '', '']);
});

test('a /v2 row with squawk 7700 is an emergency whatever its status says', () => {
  const craft = craftFromV2({ hex: 'abc123', lat: 1, lon: 2, alt_baro: 9000, squawk: '7700', emergency: 'none' }, T0, T0)!;
  assert.deepEqual([craft.squawk, craft.emergency, craft.vrate], ['7700', 'general', null]);
  const calm = craftFromV2({ hex: 'abc124', lat: 1, lon: 2, alt_baro: 9000, geom_rate: 640 }, T0, T0)!;
  assert.deepEqual([calm.squawk, calm.emergency, calm.vrate], ['', '', 640]);
});

test('what looks like a flight number or callsign, and what does not', () => {
  for (const yes of ['BA117', 'ba 117', 'RYR6TL', 'FR1234', 'U2 8123', '4U9', 'EZY12KP', 'N123AB', 'IBE0317']) assert.equal(flightNumberLike(yes), true, yes);
  for (const no of ['', 'BA', 'BCN', 'LEBL', 'EC-MXV', '4CA6FB', 'LONDON', '12345', 'G-EUYK', 'BA12345']) assert.equal(flightNumberLike(no), false, no);
});

test('an older backend says nothing of how a landing is known, and a board of it has no inferred aircraft', () => {
  const old = leg({ status: 'landed', destination: { icao: 'LEBL', iata: 'BCN', lat: 41.2971, lon: 2.0785 } });
  assert.deepEqual([old.landing, old.landingBasis], [null, null]);
  assert.equal(landingText(old), 'landing not heard');
  // A basis is read only with an inferred landing, and one this app does not know is not guessed at.
  assert.deepEqual([leg({ landing: 'found', landing_basis: 'approach' }).landingBasis, leg({ landing: 'inferred', landing_basis: 'tea leaves' }).landingBasis], [null, null]);
  assert.equal(landingText(leg({ status: 'landed', landing: 'inferred', landing_basis: 'descent' })), 'landing not heard: inferred from its descent towards here');
  assert.equal(landingText(leg({ status: 'landed', landing: 'inferred', landing_basis: 'departure' })), 'landing not heard: inferred: it next left from here');
  assert.equal(landingText(leg({ status: 'airborne', landing: 'inferred' })), '');
  const board = parseBoard({ now_ms: T0, arrivals: [], departures: [], ground: [], counts: { arrivals: 0, inbound: 0, departures: 0, ground: 0 } })!;
  assert.deepEqual([board.groundInferred, board.counts.groundInferred, board.counts.arrivalsInferred], [[], 0, 0]);
});

test('a row is inferred only when it says so, with its airport and when it was last heard', () => {
  const airport = { icao: 'GCTS', iata: 'TFS', lat: 28.0445, lon: -16.5725 };
  const good = { icao: '4CA6FB', inferred: true, basis: 'descent', airport, since_ms: T0, type: 'EC35', category: 'A7' };
  const rows = parseInferred([good, { ...good, inferred: false }, { ...good, inferred: undefined }, { ...good, airport: null }, { ...good, since_ms: null }, null, 7]);
  assert.equal(rows.length, 1);
  // With no place of its own it is put at the airport's reference point.
  assert.deepEqual([rows[0]!.hex, rows[0]!.basis, rows[0]!.lat, rows[0]!.lon, rows[0]!.lastKm, rows[0]!.legId, rows[0]!.leg], ['4ca6fb', 'descent', 28.0445, -16.5725, null, '', null]);
  assert.deepEqual(parseInferred(undefined), []);
});

test('a parked aircraft silent for a day or longer says for how many days', () => {
  const DAY = 86_400_000;
  assert.deepEqual([silentFor(0), silentFor(DAY - 1), silentFor(DAY), silentFor(12 * DAY + 5 * 3_600_000), silentFor(29.9 * DAY)], ['', '', 'not heard for 1 day', 'not heard for 12 days', 'not heard for 29 days']);
});
