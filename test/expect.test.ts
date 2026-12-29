import { test } from 'node:test';
import assert from 'node:assert/strict';
import { accuracyText, airportRouteMap, arc, basisText, callsignRouteMap, confidenceText, etaClock, etaText, expectFacts, expectShort, inboundBasis, kmBetween, progress, publishedOnly, routeBounds, routeDetail, tallyText } from '../src/expect.ts';
import { parseBoard, parseLeg, parsePredicted, parseStats, type CallsignRoutes, type Place, type Predicted } from '../src/legs.ts';

const LHR: Place = { icao: 'EGLL', iata: 'LHR', lat: 51.4707, lon: -0.4599 };
const JFK: Place = { icao: 'KJFK', iata: 'JFK', lat: 40.6394, lon: -73.7793 };
const NRT: Place = { icao: 'RJAA', iata: 'NRT', lat: 35.7647, lon: 140.3864 };
const SFO: Place = { icao: 'KSFO', iata: 'SFO', lat: 37.619, lon: -122.375 };
const learned: Predicted = { destination: JFK, source: 'learned', confidence: 0.857, few: false, observations: 12, remainingKm: 3361.7, eta: 1_800_201_360_000 };
const standing: Predicted = { destination: JFK, source: 'standing', confidence: null, few: false, observations: 0, remainingKm: 3361.7, eta: null };
const clock = (ms: number) => `@${new Date(ms).toISOString().slice(11, 16)}`;

test('a prediction is worded as expected, with how sure it is, never as fact', () => {
  // The count is of every flight since the route was first heard, so no window is named.
  assert.equal(basisText(learned), 'Usually flies to JFK: heard 12 times');
  assert.equal(confidenceText(learned), '86% confidence');
  assert.equal(basisText(standing), 'Route published for this flight number (VRS standing data), not heard here before');
  assert.equal(basisText({ ...standing, observations: 1 }), 'Route published for this flight number (VRS standing data), heard 1 time here');
  assert.equal(basisText({ ...standing, observations: 7 }), 'Route published for this flight number (VRS standing data), heard 7 times here');
  // Nothing measures a published route, and the app does not invent a number for it.
  assert.equal(confidenceText(standing), 'confidence not measured');
  assert.equal(confidenceText({ ...learned, confidence: null }), 'confidence not given');
  assert.equal(expectShort(learned), 'expected JFK, 86%');
  assert.equal(expectShort(standing, 'JFK · New York'), 'expected JFK · New York, published route');
  assert.equal(inboundBasis(learned), 'usually flies here, 86%');
  assert.equal(inboundBasis(standing), 'published route');
  // One flight is not "67%": where the backend says the flights were few, the count is said and no percentage.
  const once: Predicted = { ...learned, confidence: 0.67, few: true, observations: 1 };
  const thrice: Predicted = { ...once, confidence: 0.8, observations: 3 };
  // The count is of the landings this backend heard, and says so: beside it a list held 28 flights of the archive.
  assert.equal(basisText(once), 'Heard landing at JFK once before, archive flights not counted');
  assert.equal(basisText(thrice), 'Heard landing at JFK 3 times before, archive flights not counted');
  assert.equal(confidenceText(once), null);
  assert.equal(expectShort(once), 'expected JFK, heard landing there once');
  assert.equal(expectShort(thrice, 'JFK · New York'), 'expected JFK · New York, heard landing there 3 times');
  assert.equal(inboundBasis(once), 'heard landing here once');
  assert.equal(inboundBasis(thrice), 'heard landing here 3 times');
  assert.equal(expectFacts(once, 3361.7, 1_800_184_800_000, (p) => p.iata, clock)[3]!.value, 'Heard landing at JFK once before, archive flights not counted');
  // The backend's word, not a count the app compares: an older backend does not say, and its percentage stands.
  const sent = { destination: JFK, source: 'learned', confidence: 0.75, observations: 2, distance_remaining_km: 10, eta_ms: null };
  assert.equal(parsePredicted({ ...sent, few_observations: true })?.few, true);
  assert.equal(parsePredicted(sent)?.few, false);
  assert.equal(parsePredicted({ ...sent, source: 'standing', few_observations: true })?.few, false);
  const now = 1_800_184_800_000;
  const facts = expectFacts(learned, 3361.7, now, (p) => p.iata, clock);
  assert.deepEqual(facts, [
    { label: 'Expected to', value: 'JFK' },
    { label: 'Expected landing', value: 'about @15:56 · in 4 h 36 min' },
    { label: 'Still to fly', value: '3,362 km · 1,815 nm' },
    { label: 'Based on', value: 'Usually flies to JFK: heard 12 times · 86% confidence' },
  ]);
  // Every line of the box says expected, usually or published, or is the distance left.
  for (const f of [...facts, ...expectFacts(standing, 10, now, (p) => p.iata, clock)]) assert.match(f.label + f.value, /Expected|Usually|published|Still to fly/);
  assert.equal(expectFacts(standing, 10, now, (p) => p.iata, clock)[1]!.value, 'no estimate');
});

test('the expected landing drops "in" once it is under a minute away or past', () => {
  assert.equal(etaText(learned, learned.eta! - 30_000, clock), 'about @15:56');
  // An estimate whose time has passed is not shown as a time still to come.
  assert.equal(etaText(learned, learned.eta! + 300_000, clock), 'due now');
  assert.equal(etaClock(learned, learned.eta! + 1, clock), 'due now');
  assert.equal(etaClock(learned, learned.eta!, clock), 'about @15:56');
  assert.equal(etaClock(standing, 0, clock), null);
  assert.equal(etaText(learned, learned.eta! - 61 * 60_000, clock), 'about @15:56 · in 1 h 1 min');
  assert.equal(etaText(standing, 0, clock), null);
});

test('progress is the share of the great circle behind the aircraft', () => {
  const whole = kmBetween(LHR.lat, LHR.lon, JFK.lat, JFK.lon);
  assert.ok(Math.abs(whole - 5540) < 15, `LHR to JFK is ${whole} km`);
  const leg = { origin: LHR, distanceKm: 2375.8 };
  assert.ok(Math.abs(progress(leg, JFK, 3361.7)! - 0.393) < 0.005);
  assert.equal(progress(leg, JFK, 0), 1);
  // Heading away after take-off, it is farther than the whole route: nothing done, not a negative share.
  assert.equal(progress(leg, JFK, whole + 60), 0);
  // First heard in the air: what it has flown against what is left.
  assert.equal(progress({ origin: null, distanceKm: 1000 }, JFK, 3000), 0.25);
  assert.equal(progress({ origin: null, distanceKm: 0 }, JFK, 0), null);
  assert.equal(progress(leg, JFK, Number.NaN), null);
  assert.equal(progress({ origin: JFK, distanceKm: 5 }, JFK, 3), null, 'a route from an airport to itself has no share');
});

test('a prediction is read only from a leg in the air, and only when it is whole', () => {
  const raw = { destination: JFK, source: 'learned', confidence: 0.86, observations: 3, distance_remaining_km: 12.5, eta_ms: null };
  assert.deepEqual(parsePredicted(raw), { destination: JFK, source: 'learned', confidence: 0.86, few: false, observations: 3, remainingKm: 12.5, eta: null });
  assert.equal(parsePredicted(null), null);
  assert.equal(parsePredicted(undefined), null, 'an older backend sends no key');
  assert.equal(parsePredicted({ ...raw, source: 'schedule' }), null, 'a source this app has no words for is not shown');
  assert.equal(parsePredicted({ ...raw, destination: null }), null);
  // A published route never carries a confidence, whatever the reply says.
  assert.equal(parsePredicted({ ...raw, source: 'standing', confidence: 0.9 })!.confidence, null);
  const leg = { id: 'a-1', icao: 'aaaaaa', first_seen_ms: 1, status: 'landed', predicted: raw };
  assert.equal(parseLeg(leg)!.predicted, null, 'a landed leg has a destination, not a prediction');
  assert.deepEqual(parseLeg({ ...leg, status: 'airborne' })!.predicted!.destination, JFK);
  assert.equal(parseLeg({ ...leg, status: 'airborne', predicted: undefined })!.predicted, null);
});

test('a board from an older backend has no expected arrivals, and says so', () => {
  const old = parseBoard({ now_ms: 1, window_ms: 1, counts: { arrivals: 0, departures: 0, ground: 0 }, arrivals: [], departures: [], ground: [] })!;
  assert.deepEqual([old.predicts, old.inbound, old.counts.inbound], [false, [], 0]);
  const leg = { id: 'a-1', icao: 'aaaaaa', first_seen_ms: 1, status: 'airborne' };
  const raw = { destination: JFK, source: 'standing', confidence: null, observations: 0, distance_remaining_km: 12.5, eta_ms: null };
  const now = parseBoard({ now_ms: 1, counts: {}, arrivals: [], departures: [], ground: [], inbound: [leg, { ...leg, id: 'b-1', predicted: raw }] })!;
  // A row with nothing that says why it is expected here cannot be worded honestly, so it is not listed.
  assert.deepEqual([now.predicts, now.inbound.map((l) => l.id), now.counts.inbound], [true, ['b-1'], 1]);
});

test('statistics carry how the predictions did, or nothing from an older backend', () => {
  const base = { now_ms: 1, tracked: 1, flights: {}, feeds: [] };
  assert.equal(parseStats(base)!.predictions, null);
  const p = parseStats({ ...base, predictions: { routes: 61_200, airborne: { learned: 2950, standing: 2100, none: 990 }, since_start: { learned: { right: 8120, wrong: 310, dropped: 95 }, standing: { right: 0, wrong: 0, dropped: 0 } } } })!.predictions!;
  assert.deepEqual([p.routes, p.airborne, p.learned], [61_200, { learned: 2950, standing: 2100, none: 990 }, { right: 8120, wrong: 310, dropped: 95 }]);
  assert.equal(tallyText(p.learned), '96% landed where expected (8,120 of 8,430), 95 dropped on the way');
  assert.equal(tallyText(p.standing), null, 'no share is given before a predicted flight has landed');
  assert.equal(tallyText({ right: 1, wrong: 1, dropped: 0 }), '50% landed where expected (1 of 2)');
  assert.equal(p.accuracy, null, 'a backend that scores nothing');
});

test('the measured accuracy is worded from what the backend scored, and not at all before a flight landed', () => {
  const base = { now_ms: 1, tracked: 1, flights: {}, feeds: [] };
  const eta = { flights: 3900, within_5_min: 1700, within_10_min: 2379, within_20_min: 3800 };
  const scored = { from_ms: 5, flights: 5020, unpredicted: 900, predicted_share: 0.821, first: { flights: 4120, right: 3420, share: 0.83, eta: {} }, half_hour: { flights: 3950, right: 3900, share: 0.987, eta } };
  const with_ = (accuracy: unknown) => parseStats({ ...base, predictions: { routes: 1, airborne: {}, since_start: {}, accuracy } })!.predictions!.accuracy;
  const a = with_(scored)!;
  assert.deepEqual(a, { fromMs: 5, flights: 4120, right: 3420, etaFlights: 3900, etaWithin10: 2379, landed: 5020, predictedShare: 0.821 });
  // "Right" is of the flights that were given a prediction, and the line says how many were.
  assert.equal(accuracyText(a), 'Destination predicted for 82% of 5,020 flights heard to land in the last 7 days, right for 83% of those · arrival time within 10 min for 61%, half an hour out');
  assert.equal(accuracyText({ ...a, etaFlights: 0, etaWithin10: 0 }), 'Destination predicted for 82% of 5,020 flights heard to land in the last 7 days, right for 83% of those');
  assert.equal(accuracyText({ ...a, flights: 1, right: 1, etaFlights: 0, landed: 1, predictedShare: 1 }), 'Destination predicted for 100% of 1 flight heard to land in the last 7 days, right for 100% of those');
  // A backend that does not say how many got none: the share is still said to be of the predicted flights.
  const unsaid = with_({ ...scored, flights: undefined, predicted_share: undefined })!;
  assert.deepEqual([unsaid.landed, unsaid.predictedShare], [null, null]);
  assert.equal(accuracyText({ ...unsaid, etaFlights: 0 }), 'Destination right for 83% of 4,120 predicted flights in the last 7 days');
  assert.equal(accuracyText({ ...a, flights: 0, right: 0 }), null);
  assert.equal(with_(undefined), null);
});

test('a usual route says how often, when and how long', () => {
  const r = { callsign: 'BAW117', origin: LHR, destination: JFK, observations: 12, lastSeen: 1, share: 0.86, predicts: true, typicalDurationS: 27_540, typicalDepartureUtcMin: 481, daysUtc: [5, 6], distanceKm: 5539.8 };
  assert.equal(routeDetail(r, 1_800_184_800_000, clock), 'heard 12 times · leaves about @08:01 · about 7 h 39 min · Fri, Sat (UTC)');
  assert.equal(routeDetail({ ...r, daysUtc: [5, 1, 3, 2, 4] }, 1_800_184_800_000, clock), 'heard 12 times · leaves about @08:01 · about 7 h 39 min · Mon to Fri (UTC)');
  assert.equal(routeDetail({ ...r, daysUtc: [1, 2, 4] }, 1_800_184_800_000, clock), 'heard 12 times · leaves about @08:01 · about 7 h 39 min · Mon, Tue, Thu (UTC)');
  assert.equal(routeDetail({ ...r, observations: 1, typicalDurationS: null, typicalDepartureUtcMin: null, daysUtc: [1, 2, 3, 4, 5, 6, 7] }, 0, clock), 'heard 1 time · every day');
});

test('an arc follows the great circle and never runs the long way round', () => {
  const line = arc(LHR, JFK, 8);
  assert.equal(line.length, 9);
  assert.deepEqual(line[0], [LHR.lon, LHR.lat]);
  assert.deepEqual(line[8], [JFK.lon, JFK.lat]);
  // The middle of the great circle is well north of both ends.
  assert.ok(line[4]![1] > 52, `the middle is at ${line[4]}`);
  // Tokyo to San Francisco crosses the antimeridian: the longitudes go on past 180, each step small.
  const pacific = arc(NRT, SFO, 16);
  assert.ok(pacific.every((c, i) => i === 0 || Math.abs(c[0] - pacific[i - 1]![0]) < 30));
  assert.ok(Math.abs(pacific[16]![0] - (SFO.lon + 360)) < 1e-4, `it ends at ${pacific[16]}`);
  assert.deepEqual(arc(LHR, LHR, 2), [[LHR.lon, LHR.lat], [LHR.lon, LHR.lat], [LHR.lon, LHR.lat]]);
});

test('route lines weigh more the more a route was flown, and published ones are apart', () => {
  const map = airportRouteMap({ airport: LHR, windowMs: 1, count: 2, observations: 104, routes: [
    { destination: JFK, observations: 100, callsigns: 4, lastSeen: 1, distanceKm: 5540 },
    { destination: NRT, observations: 4, callsigns: 1, lastSeen: 1, distanceKm: 9600 },
  ] });
  // The most flown is drawn last, on top, at full weight. A route flown 25 times less still shows, at a fifth.
  assert.deepEqual(map.lines.features.map((f) => [f.properties.w, f.properties.pub]), [[0.2, 0], [1, 0]]);
  assert.deepEqual(map.ends.features.map((f) => [f.properties.code, f.properties.w]).sort(), [['JFK', 1], ['LHR', 1], ['NRT', 0.2]]);
  const box = routeBounds(map)!;
  assert.ok(box[0] < -73 && box[2] > 140 && box[1] < 36 && box[3] > 60, `the box is ${box}`);
  assert.equal(routeBounds(airportRouteMap({ airport: LHR, windowMs: 1, count: 0, observations: 0, routes: [] })), null);

  const found: CallsignRoutes = {
    callsign: 'BA117', tried: [], windowMs: 1, standingAsOf: '2026-10-24',
    routes: [{ callsign: 'BAW117', origin: LHR, destination: JFK, observations: 2, lastSeen: 1, share: 1, predicts: true, typicalDurationS: null, typicalDepartureUtcMin: null, daysUtc: [], distanceKm: 5540 }],
    standing: [{ callsign: 'BAW117', origin: LHR, destination: JFK, distanceKm: 5540 }, { callsign: 'BAW117', origin: JFK, destination: SFO, distanceKm: 4150 }],
  };
  // A published step that was also heard is listed once, as heard.
  assert.deepEqual(publishedOnly(found).map((r) => r.destination.iata), ['SFO']);
  assert.deepEqual(callsignRouteMap(found).lines.features.map((f) => [f.properties.w, f.properties.pub]), [[0, 1], [1, 0]]);
});
