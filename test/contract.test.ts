import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { countText, estimatedText, estimateFact, ESTIMATED_ALPHA, fade, inferredText, parseLookup, parseTraffic, positionAt, Traffic } from '../src/traffic.ts';
import { airportBoard } from '../src/board.ts';
import { lookupPath, queryPath } from '../src/geo.ts';
import { groundPoints, inferredPoints, parseGround, parseInferredAirports } from '../src/ground.ts';
import { kindFor } from '../src/kinds.ts';
import { hitsFromSearch, searchPath } from '../src/search.ts';
import { latestFlight, parseHistory, splitAtGaps } from '../src/flight.ts';
import {
  airportRoutesPath, boardPath, callsignPath, callsignRoutesPath, EMERGENCIES_PATH, flightsPath, historyPath, joinLegs, legFacts, legPath, newestFlightPath, newestLegsPath, parseAircraftLegs, landingText, unheardNote, parseAirportRoutes, parseArchive, parseBoard, parseCallsignLegs, parseInferred,
  parseCallsignRoutes, parseEmergencies, parseLegs, parseLegTrack, parsePredicted, parseStats, routeText, STATS_PATH,
} from '../src/legs.ts';
import { airportRouteMap, callsignRouteMap, expectFacts, progress, publishedOnly } from '../src/expect.ts';
import { estimateLine, trailLines } from '../src/trail.ts';
import { replayAt } from '../src/replay.ts';
import { PERIOD_PATH, playbackPath } from '../src/playback.ts';
import { formatLink, parseLink, type Link } from '../src/link.ts';
import { dewpointText, parseWeather, pressureText, reportAge, weatherPath, windText } from '../src/weather.ts';

// Replies the backend itself wrote: its `contract` test fails when one changes, until the files in
// contract/fixtures are written again. A field the backend renames then fails here.
const fixture = (name: string): unknown => JSON.parse(readFileSync(new URL(`../contract/fixtures/${name}.json`, import.meta.url), 'utf8'));

test('contract: /v2/point gives live rows, and parked ones with since when', () => {
  const now = 1_795_826_476_001;
  const live = parseTraffic(fixture('v2_point'), now);
  assert.equal(live.length, 8);
  const baw = live.find((c) => c.hex === '40649f')!;
  assert.deepEqual([baw.callsign, baw.reg, baw.type, baw.category, baw.ground, baw.alt, baw.parked], ['BAW5GU', 'G-EUYK', 'A320', 'A3', true, 0, false]);
  const jet = live.find((c) => c.hex === '408102')!;
  assert.deepEqual([jet.callsign, jet.alt, jet.gs, jet.track, jet.vrate, jet.ground], ['GGVII', 24550, 408, 270.3, -3392, false]);
  // The transponder's own status is "none" here, and the squawk is not one of the three: no emergency.
  assert.deepEqual([jet.squawk, jet.emergency, baw.squawk, baw.vrate], ['6470', '', '2000', null]);
  assert.equal(jet.fixAt, now - 105);

  const later = 1_795_826_716_001;
  const parked = parseTraffic(fixture('v2_point_parked'), later);
  assert.deepEqual(parked.map((c) => [c.hex, c.parked, c.ground]), [['40649f', true, true], ['4081bc', true, true]]);
  assert.deepEqual([parked[0]!.lat, parked[0]!.lon, parked[0]!.parkedSince, parked[0]!.fixAt], [51.472914, -0.480347, 1_795_826_475_371, later - 240_630]);
});

test('contract: both area replies count each airport\'s ground, and a lookup does not', () => {
  const heathrow = { icao: 'EGLL', lat: 51.4707, lon: -0.4599 };
  assert.deepEqual(parseGround(fixture('v2_point')), [{ ...heathrow, parked: 0, moving: 3 }]);
  // The same two aircraft as the parked rows above: here the rows and the count agree.
  assert.deepEqual(parseGround(fixture('v2_point_parked')), [{ ...heathrow, parked: 2, moving: 0 }]);
  assert.deepEqual(groundPoints(parseGround(fixture('v2_point_parked'))).features.map((f) => f.properties), [{ icao: 'EGLL', n: 2 }]);
  assert.deepEqual(parseGround(fixture('v1_aircraft')), []);
  assert.equal(parseGround(fixture('v2_hex')), null);
});

test('contract: /v2/hex gives the one aircraft a lookup asked for', () => {
  const now = 1_795_826_476_001;
  const c = parseTraffic(fixture('v2_hex'), now)[0]!;
  assert.equal(c.parked, false);
  assert.equal(c.estimated, undefined);
  assert.deepEqual([c.hex, c.callsign, c.reg, c.type, c.alt, c.gs, c.track, c.vrate], ['4ca6fb', 'RYR922', 'EI-DYX', 'B738', 32650, 484.5, 102.5, -1024]);
});

test('contract: /v1/aircraft rows are read for a wide view', () => {
  const now = 1_795_826_481_001;
  const crafts = parseTraffic(fixture('v1_aircraft'), now);
  assert.deepEqual(crafts.map((c) => c.hex), ['4ca001', '4ca002', '4ca003']);
  const c = crafts[0]!;
  assert.deepEqual([c.callsign, c.reg, c.type, c.lat, c.lon, c.alt, c.ground, c.gs, c.track, c.fixAt], ['EIN1AB', 'EI-DVM', 'A320', 53, -6, 9000, false, 250, 95, now - 1000]);
  // What the aircraft reports comes from the row: nothing is estimated when the backend sends it.
  assert.deepEqual(crafts.map((x) => [x.squawk, x.emergency, x.vrate]), [['7700', 'general', -2500], ['7600', 'nordo', null], ['1000', 'lifeguard', null]]);
});

test('contract: /v1/emergencies lists the aircraft that declare one', () => {
  const now = 1_795_826_481_001;
  const crafts = parseEmergencies(fixture('v1_emergencies'), now)!;
  assert.deepEqual(crafts.map((c) => [c.hex, c.squawk, c.emergency]), [['4ca001', '7700', 'general'], ['4ca002', '7600', 'nordo'], ['4ca003', '1000', 'lifeguard']]);
  assert.deepEqual([crafts[0]!.callsign, crafts[0]!.alt, crafts[0]!.vrate, crafts[0]!.fixAt], ['EIN1AB', 9000, -2500, now - 1000]);
  // A row without a callsign, altitude or speed is still listed.
  assert.deepEqual([crafts[1]!.callsign, crafts[1]!.alt, crafts[1]!.gs], ['', 0, 0]);
  assert.equal(parseEmergencies(fixture('v1_search'), now), null, 'a reply without `aircraft` is another route');
  assert.equal(parseEmergencies({ error: 'not found' }, now), null);
});

test('contract: /v1/aircraft/{icao}/flights gives the legs with their airports and times', () => {
  const legs = parseLegs(fixture('v1_flights'))!;
  assert.equal(legs.length, 1);
  const leg = legs[0]!;
  assert.deepEqual(
    [leg.id, leg.hex, leg.callsign, leg.reg, leg.type, leg.status, leg.firstSeen, leg.takeoff, leg.landed, leg.lastSeen, leg.maxAlt, leg.distanceKm, leg.touchAndGoes],
    ['4ca6fb-1800000000000', '4ca6fb', 'RYR922', 'EI-DYX', 'B738', 'landed', 1_800_000_000_000, 1_800_000_060_000, 1_800_007_500_000, 1_800_007_500_000, 36000, 1147.9, 0],
  );
  assert.deepEqual(leg.origin, { icao: 'EGLL', iata: 'LHR', lat: 51.4707, lon: -0.4599 });
  assert.deepEqual(leg.destination, { icao: 'LEBL', iata: 'BCN', lat: 41.2971, lon: 2.0785 });
  assert.equal(routeText(leg), 'LHR → BCN');
  const clock = (ms: number) => `@${(ms - 1_800_000_000_000) / 60_000}`;
  assert.deepEqual(legFacts(leg, 1_800_007_740_000, (p) => p.icao, clock), [
    { label: 'From', value: 'EGLL' },
    { label: 'To', value: 'LEBL' },
    { label: 'Took off', value: '@1' },
    { label: 'Landed', value: '@125 after 2 h 4 min' },
  ]);
  assert.equal(parseLegs(fixture('v1_history')), null, 'a reply without `flights` is another route');
});

test('contract: /v1/flights/{id} gives the leg and a track a replay can run over', () => {
  const { leg, points } = parseLegTrack(fixture('v1_flight'))!;
  assert.equal(leg.id, '4ca6fb-1800000000000');
  assert.equal(points.length, 69);
  assert.deepEqual(points[0], { t: 1_800_000_000_000, lat: 51.4707, lon: -0.4599, alt: 0, gs: 15, track: 160 });
  assert.deepEqual(points[68], { t: 1_800_007_500_000, lat: 41.2971, lon: 2.0785, alt: 0, gs: 120, track: 160 });
  assert.ok(points.every((p, i) => i === 0 || p.t > points[i - 1]!.t), 'oldest first, each point once');
  // The aircraft was heard all the way, so no step is long enough to be drawn as a silence.
  assert.deepEqual(splitAtGaps(points).gaps, []);
  // Half way between the take-off roll and the first fix in the air.
  const fix = replayAt(points, 1_800_000_030_000)!;
  assert.deepEqual([fix.alt, fix.gs, fix.track, fix.silent], [1000, 156.25, 160, false]);
  assert.ok(Math.abs(fix.lat - 51.430005) < 1e-6 && Math.abs(fix.lon - -0.449745) < 1e-6);
  assert.equal(parseLegTrack(fixture('v1_flights')), null);
});

test('contract: /v1/callsign/{callsign}/flights gives the same legs under a flight number', () => {
  const found = parseCallsignLegs(fixture('v1_callsign_flights'))!;
  assert.deepEqual([found.callsign, found.tried, found.legs.length, found.legs[0]!.callsign], ['FR922', ['FR922', 'RYR922'], 1, 'RYR922']);
  assert.deepEqual(found.legs, parseLegs(fixture('v1_flights')), 'the same leg as in the aircraft\'s own list');
  assert.equal(parseCallsignLegs({ error: 'not found' }), null);
});

test('contract: flights of adsb.lol\'s archive are marked, carry the licence notice, and replay through midnight', () => {
  // 9H-VJN on 25 and 26 December 2026, from the two real traces in backend/tests/fixtures/archive.
  const list = parseAircraftLegs(fixture('v1_flights_archive'))!;
  assert.deepEqual(list.legs.map((leg) => [leg.id, leg.source, leg.status, routeText(leg)]), [
    ['4d20f6-1798242037000', 'adsb.lol archive', 'landed', 'VNY → APA'],
    ['4d20f6-1798156802000', 'adsb.lol archive', 'landed', '— → VNY'],
  ]);
  assert.deepEqual(list.archive, {
    source: 'adsb.lol archive',
    licence: 'ODbL-1.0',
    licenceUrl: 'https://opendatacommons.org/licenses/odbl/1-0/',
    url: 'https://github.com/adsblol',
    notice: 'Contains information from adsb.lol globe_history, which is made available here under the Open Database License (ODbL).',
    count: 2,
  });
  const byNumber = parseCallsignLegs(fixture('v1_callsign_flights_archive'))!;
  assert.deepEqual([byNumber.callsign, byNumber.legs.length, byNumber.archive?.count], ['VJT861', 2, 2]);
  assert.deepEqual(byNumber.legs, list.legs);

  const { leg, points, archive } = parseLegTrack(fixture('v1_flight_archive'))!;
  assert.deepEqual(leg, list.legs[0]);
  assert.equal(archive?.licence, 'ODbL-1.0');
  const midnight = Date.UTC(2026, 11, 26);
  assert.deepEqual([points[0]!.t, points[points.length - 1]!.t], [leg.firstSeen, leg.lastSeen]);
  assert.ok(leg.takeoff! < midnight && leg.landed! > midnight);
  // adsb.lol heard it all the way: the replay runs over midnight with no silence.
  assert.deepEqual(splitAtGaps(points).gaps, []);
  const over = replayAt(points, midnight)!;
  assert.ok(!over.silent && over.alt > 39_000 && over.gs > 400, JSON.stringify(over));

  // A leg the backend heard itself has no source, and its replies no notice.
  assert.equal(parseLegs(fixture('v1_flights'))![0]!.source, '');
  assert.equal(parseAircraftLegs(fixture('v1_flights'))!.archive, null);
  assert.equal(parseLegTrack(fixture('v1_flight'))!.archive, null);
  assert.equal(parseCallsignLegs(fixture('v1_callsign_flights'))!.archive, null);
  assert.equal(parseArchive(fixture('v1_archive'))?.source, 'adsb.lol archive');
  assert.equal(parseAircraftLegs({ error: 'not found' }), null);
});

test('contract: a list of flights says where the page before it begins, and the pages join into one list', () => {
  const all = parseAircraftLegs(fixture('v1_flights_archive'))!;
  // Both flights fit the page: there is no way on.
  assert.equal(all.nextBefore, null);
  assert.equal(parseCallsignLegs(fixture('v1_callsign_flights_archive'))!.nextBefore, null);
  // The same aircraft a flight at a time: the first page names the time the second begins before.
  const first = parseAircraftLegs(fixture('v1_flights_archive_page'))!;
  assert.deepEqual([first.legs.map((leg) => leg.id), first.nextBefore], [['4d20f6-1798242037000'], 1_798_242_037_000]);
  assert.equal(flightsPath('4d20f6', 20, first.nextBefore), '/v1/aircraft/4d20f6/flights?limit=20&archive=1&before_ms=1798242037000');
  const second = all.legs.slice(1);
  assert.deepEqual(joinLegs(first.legs, second), all.legs);
  // A backend from before the pages ignores before_ms and sends the first page again: nothing is added twice.
  assert.deepEqual(joinLegs(first.legs, first.legs), first.legs);
  assert.deepEqual(joinLegs(all.legs, all.legs), all.legs);
  // The first page asked again, with one flight more: the earlier page already shown stays under it.
  assert.deepEqual(joinLegs(first.legs, all.legs), all.legs);
  assert.deepEqual(joinLegs([], second), second);
  // A reply from before the pages has no cursor, and the app then offers no earlier flights.
  assert.equal(parseAircraftLegs(fixture('v1_flights'))!.nextBefore, null);
  assert.equal(parseCallsignLegs(fixture('v1_callsign_flights'))!.nextBefore, null);
});

test('contract: /v1/airports/{code}/board gives arrivals, departures and the aircraft on the ground', () => {
  const board = parseBoard(fixture('v1_board'))!;
  assert.deepEqual([board.serverNow, board.windowMs, board.counts], [1_800_007_740_000, 43_200_000, { arrivals: 1, arrivalsFound: 0, arrivalsInferred: 0, inbound: 0, departures: 0, ground: 1, groundInferred: 0 }]);
  assert.deepEqual([board.groundInferred, board.arrivals[0]!.landing, board.arrivals[0]!.landingBasis], [[], 'observed', null]);
  assert.deepEqual([board.arrivals.length, board.departures.length, board.ground.length], [1, 0, 1]);
  assert.deepEqual([board.arrivals[0]!.callsign, board.arrivals[0]!.origin!.iata, board.arrivals[0]!.landed], ['RYR922', 'LHR', 1_800_007_500_000]);
  const active = board.ground[0]!;
  assert.deepEqual(
    [active.hex, active.callsign, active.reg, active.type, active.category, active.parked, active.lat, active.lon, active.since, active.lastSeen, active.gs, active.leg!.id],
    ['4ca6fb', 'RYR922', 'EI-DYX', 'B738', 'A3', false, 41.2971, 2.0785, null, 1_800_007_680_000, 15, '4ca6fb-1800000000000'],
  );
  const parked = parseBoard(fixture('v1_board_parked'))!.ground[0]!;
  assert.deepEqual([parked.parked, parked.since, parked.lastSeen, parked.gs], [true, 1_800_007_740_000, 1_800_007_740_000, null]);
  assert.equal(parseBoard(fixture('v1_stats')), null);
});

test('contract: a leg in the air carries where it is expected, apart from where it landed', () => {
  const JFK = { icao: 'KJFK', iata: 'JFK', lat: 40.6394, lon: -73.7793 };
  const expected = { destination: JFK, source: 'learned', confidence: 0.75, few: true, observations: 2, remainingKm: 3361.7, eta: 1_800_201_540_000 };
  const [leg] = parseLegs(fixture('v1_flights_predicted'))!;
  assert.deepEqual([leg!.status, leg!.destination, routeText(leg!)], ['airborne', null, 'LHR → —'], 'the prediction is never written into the destination');
  assert.deepEqual(leg!.predicted, expected);
  // The aircraft's row in /v1/aircraft carries the same object.
  const row = (fixture('v1_aircraft_predicted') as { aircraft: { predicted: unknown }[] }).aircraft[0]!;
  assert.deepEqual(parsePredicted(row.predicted), expected);
  const clock = (ms: number) => `@${(ms - 1_800_184_800_000) / 60_000}`;
  assert.deepEqual(expectFacts(leg!.predicted!, leg!.predicted!.remainingKm, 1_800_184_800_000, (p) => p.icao, clock), [
    { label: 'Expected to', value: 'KJFK' },
    { label: 'Expected landing', value: 'about @279 · in 4 h 39 min' },
    { label: 'Still to fly', value: '3,362 km · 1,815 nm' },
    // Two flights: the backend marks them as few, and no percentage is made of them.
    { label: 'Based on', value: 'Heard landing at JFK 2 times before, archive flights not counted' },
  ]);
  assert.ok(Math.abs(progress(leg!, JFK, leg!.predicted!.remainingKm)! - 0.393) < 0.005);
  // The legs from before the backend predicted have the key as null, and read as before.
  assert.equal(parseLegs(fixture('v1_flights'))![0]!.predicted, null);
});

test('contract: the board lists the flights expected in, each with its prediction', () => {
  const board = parseBoard(fixture('v1_board_inbound'))!;
  assert.deepEqual([board.predicts, board.counts, board.arrivals.length], [true, { arrivals: 0, arrivalsFound: 0, arrivalsInferred: 0, inbound: 1, departures: 0, ground: 0, groundInferred: 0 }, 0]);
  const [leg] = board.inbound;
  assert.deepEqual([leg!.callsign, leg!.origin!.iata, leg!.destination, leg!.predicted!.destination.iata, leg!.predicted!.source, leg!.predicted!.eta], ['BAW117', 'LHR', null, 'JFK', 'learned', 1_800_201_540_000]);
  assert.deepEqual(parseBoard(fixture('v1_board'))!.inbound, []);
});

test('contract: /v1/routes/{callsign} gives the routes heard and the ones published', () => {
  const found = parseCallsignRoutes(fixture('v1_routes'))!;
  assert.deepEqual([found.callsign, found.tried, found.windowMs, found.standingAsOf], ['BA117', ['BA117', 'BAW117', 'SHT117'], 2_592_000_000, '2026-10-24']);
  const [r] = found.routes;
  assert.deepEqual(
    [r!.callsign, r!.origin.iata, r!.destination.iata, r!.observations, r!.lastSeen, r!.share, r!.predicts, r!.typicalDurationS, r!.typicalDepartureUtcMin, r!.daysUtc, r!.distanceKm],
    ['BAW117', 'LHR', 'JFK', 2, 1_800_086_460_000, 1, true, 27_540, 481, [5, 6], 5539.8],
  );
  assert.deepEqual(found.standing.map((s) => [s.callsign, s.origin.iata, s.destination.iata, s.distanceKm]), [['BAW117', 'LHR', 'JFK', 5539.8]]);
  assert.deepEqual(publishedOnly(found), [], 'the published route was heard too');
  assert.equal(callsignRouteMap(found).lines.features.length, 1);
  assert.equal(parseCallsignRoutes(fixture('v1_callsign_flights')), null);
  assert.equal(parseCallsignRoutes({ error: 'not found' }), null);
});

test('contract: a published route with stops lists its steps in the order flown', () => {
  // Dallas to Atlanta and back. `standing_routes`, the stops as one list, is for the Android card and is not read here.
  const found = parseCallsignRoutes(fixture('v1_routes_stops'))!;
  assert.deepEqual(found.routes, []);
  assert.deepEqual(found.standing.map((s) => [s.callsign, s.origin.icao, s.destination.icao]), [['AAL1008', 'KDFW', 'KATL'], ['AAL1008', 'KATL', 'KDFW']]);
  assert.deepEqual(publishedOnly(found).map((s) => s.origin.iata), ['DFW', 'ATL']);
});

test('contract: /v1/airports/{code}/weather gives the report decoded, whole, and whose it is', () => {
  // Heathrow on 27 December 2026, read 10 minutes after it was observed, on a device whose clock is an hour fast.
  const received = 1_798_380_000_000 + 3_600_000;
  const w = parseWeather(fixture('v1_airport_weather'), received)!;
  assert.equal(w.raw, 'METAR EGLL 271350Z COR AUTO 25013KT 9999 BKN023 11/07 Q1019 NOSIG');
  assert.deepEqual([w.conditions, w.tempC, w.dewpointC, w.humidityPct], ['Broken clouds', 11, 7, 76]);
  assert.deepEqual([windText(w.wind), pressureText(w.pressure), dewpointText(w), reportAge(w, received)], ['250° 13 kt', '1019 hPa', '7°C · 76% humidity', '10 min ago']);
  assert.deepEqual([w.source, w.sourceUrl], ['NOAA Aviation Weather Center', 'https://aviationweather.gov/']);
  assert.equal(parseWeather(fixture('v1_board')), null, 'a board is not a weather report');
  assert.equal(parseWeather({ error: 'no weather report for EGLL' }), null);
  // Gusts in inches of mercury, a variable wind, calm air, a report with nothing decoded, and a link that is not one.
  const bare = { now_ms: 2000, observed_ms: null, raw: 'KJFK', conditions: null, temp_c: null, dewpoint_c: null, humidity_pct: null, wind: null, pressure: null, source_url: 'javascript:alert(1)' };
  const odd = parseWeather(bare)!;
  assert.deepEqual([windText(odd.wind), pressureText(odd.pressure), dewpointText(odd), reportAge(odd), odd.sourceUrl], ['—', '', '', '', 'https://aviationweather.gov/']);
  const blows = (wind: object) => windText(parseWeather({ ...bare, wind })!.wind);
  assert.equal(blows({ dir_deg: 50, variable: false, speed: 12, gust: 25, unit: 'kt' }), '050° 12 kt, gusts 25');
  assert.equal(blows({ dir_deg: null, variable: true, speed: 3, gust: null, unit: 'm/s' }), 'Variable 3 m/s');
  assert.equal(blows({ dir_deg: null, variable: false, speed: 0, gust: null, unit: 'kt' }), 'Calm');
  assert.equal(pressureText(parseWeather({ ...bare, pressure: { value: 29.92, unit: 'inHg' } })!.pressure), '29.92 inHg');
  assert.equal(reportAge(parseWeather({ ...bare, now_ms: 9_000_000, observed_ms: 0 }, 9_000_000)!, 9_000_000), '2 h ago');
});

test('contract: /v1/airports/{code}/routes gives where the departures landed', () => {
  const found = parseAirportRoutes(fixture('v1_airport_routes'))!;
  assert.deepEqual([found.airport.iata, found.windowMs, found.count, found.observations], ['LHR', 2_592_000_000, 1, 2]);
  assert.deepEqual(found.routes.map((r) => [r.destination.iata, r.observations, r.callsigns, r.lastSeen, r.distanceKm]), [['JFK', 2, 1, 1_800_086_460_000, 5539.8]]);
  const map = airportRouteMap(found);
  assert.deepEqual(map.ends.features.map((f) => f.properties.code).sort(), ['JFK', 'LHR']);
  assert.equal(parseAirportRoutes(fixture('v1_board')), null, 'a board is not a route list');
});

test('contract: a stretch the older backend simplified is drawn as flown, not as a silence', () => {
  const { points } = parseLegTrack(fixture('v1_flight_bridged'))!;
  const long = points.filter((p, i) => i + 1 < points.length && points[i + 1]!.t - p.t > 600_000);
  assert.ok(long.length >= 4, `the fixture has ${long.length} steps longer than ten minutes`);
  assert.ok(long.every((p) => p.bridged === true), 'every long step of this flight is marked as heard');
  assert.deepEqual(splitAtGaps(points).gaps, []);
  assert.equal(trailLines(points).features.filter((f) => f.properties.gap === 1).length, 0);
  // Half way along a 30 minute step: the replay shows the aircraft, level, not "not heard here".
  const at = long[1]!;
  const fix = replayAt(points, at.t + 900_000)!;
  assert.deepEqual([fix.silent, fix.alt, fix.track], [false, 36000, 160]);
  // Without the list, as a client from before it reads the same reply, the same steps are silences.
  const before = parseLegTrack({ ...(fixture('v1_flight_bridged') as object), bridged: undefined })!.points;
  assert.equal(splitAtGaps(before).gaps.length, long.length);

  // The aircraft's history marks each segment's own steps, and the mark survives the join of two segments.
  const history = parseHistory(fixture('v1_history_bridged'))!;
  assert.deepEqual(splitAtGaps(history.points).gaps, []);
  assert.ok(history.points.filter((p) => p.bridged).length >= long.length);
  assert.deepEqual(splitAtGaps(parseHistory(fixture('v1_history'))!.points).gaps, []);
});

test('contract: /v1/stats gives the counts, each feed and the busiest airports', () => {
  const stats = parseStats(fixture('v1_stats'))!;
  assert.deepEqual(
    [stats.serverNow, stats.tracked, stats.live, stats.airborne, stats.onGround, stats.parked, stats.flightsToday, stats.legsAirborne, stats.busiestWindowMs],
    [1_800_007_740_000, 1, 1, 0, 1, 0, 1, 0, 3_600_000],
  );
  // A feed that was never polled is off, not failing.
  assert.deepEqual(stats.feeds.map((f) => [f.src, f.state]), [['opensky', 'off'], ['adsb.fi', 'ok'], ['adsb.lol', 'failing'], ['flyitaly', 'off']]);
  const lol = stats.feeds[2]!;
  assert.deepEqual([lol.lastOk, lol.failures, lol.lastError, lol.live, lol.polls, lol.errors, lol.fixes], [null, 1, 'HTTP 429', 0, 1, 1, 0]);
  assert.deepEqual([stats.feeds[1]!.lastOk, stats.feeds[1]!.live, stats.feeds[1]!.fixes], [1_800_007_740_000, 1, 38]);
  assert.deepEqual(stats.busiest, [{ icao: 'LEBL', iata: 'BCN', lat: 41.2971, lon: 2.0785, departures: 0, arrivals: 1, movements: 1 }]);
  assert.equal(parseStats(fixture('v1_board')), null);
  // Nothing predicted has landed there. Where two flights have, both were scored.
  assert.deepEqual(stats.predictions!.accuracy, { fromMs: 1_799_452_800_000, flights: 0, right: 0, etaFlights: 0, etaWithin10: 0, landed: 1, predictedShare: 0 });
  const scored = parseStats(fixture('v1_stats_predicted'))!.predictions!.accuracy!;
  assert.deepEqual([scored.flights, scored.right, scored.etaFlights, scored.landed, scored.predictedShare], [2, 2, 2, 2, 1]);
  assert.ok(scored.etaWithin10 <= scored.etaFlights);
});

test('contract: /v1/search gives a live aircraft and a parked one', () => {
  const now = 1_795_826_716_001;
  const [live, parked] = hitsFromSearch(fixture('v1_search'), now);
  assert.deepEqual([live!.state, live!.ageS, live!.via], ['live', 0, '']);
  assert.deepEqual([live!.craft.hex, live!.craft.callsign, live!.craft.alt, live!.craft.gs, live!.craft.track, live!.craft.parked], ['4ca000', 'BAW5GU', 30000, 450, 90, false]);
  assert.deepEqual([parked!.state, parked!.ageS], ['parked', 240.6]);
  const c = parked!.craft;
  assert.deepEqual([c.hex, c.reg, c.type, c.category, c.lat, c.lon, c.alt, c.ground, c.parked, c.parkedSince], ['40649f', 'G-EUYK', 'A320', 'A3', 51.472914, -0.480347, 0, true, true, 1_795_826_475_371]);
});

test('contract: search and the lookup by address give an estimated aircraft, marked as one', () => {
  // BAW176A again, searched for as BA 176A and looked up as 400773, 1 h 12 min after it was last heard.
  const body = fixture('v1_search_estimated') as { now_ms: number; results: unknown[]; estimated: Record<string, unknown>[] };
  const now = body.now_ms;
  assert.deepEqual(body.results, []);
  const hits = hitsFromSearch(body, now);
  assert.deepEqual(hits.map((h) => [h.state, h.craft.hex, h.craft.callsign, h.via, h.ageS]), [['estimated', '400773', 'BAW176A', 'BA', 72 * 60]]);
  const [area] = parseTraffic(fixture('v1_aircraft_estimated'), now);
  assert.deepEqual(hits[0]!.craft, area);
  assert.deepEqual(hits[0]!.craft.estimated, { lastAt: now - 72 * 60_000, lastLat: 48.38846, lastLon: -65.72472, errM: 460290, to: 'LHR' });
  // Opened from the list it goes into the store as the area reply's row does: estimated, not a fix.
  const store = new Traffic();
  assert.ok(store.upsert(hits[0]!.craft, now).estimated);
  // While the backend still holds the aircraft it is also a quiet row: it is listed once, as estimated.
  const quiet = { icao: '400773', callsign: 'BAW176A', state: 'quiet', lat: 48.38846, lon: -65.72472, alt_ft: 38000, ground: false, gs_kt: 626.1, track: 74.4, age_s: 900 };
  assert.deepEqual(hitsFromSearch({ ...body, results: [quiet] }, now).map((h) => h.state), ['estimated']);
  // Heard again in the same reply, it is the heard one. A row that does not say it is an estimate is no hit.
  assert.deepEqual(hitsFromSearch({ ...body, results: [{ ...quiet, state: 'live', age_s: 1 }] }, now).map((h) => h.state), ['live']);
  assert.deepEqual(hitsFromSearch({ ...body, estimated: [{ ...body.estimated[0], estimated: undefined }, 7, null] }, now), []);
  // An older backend sends no list.
  assert.deepEqual(hitsFromSearch({ now_ms: now, results: [quiet] }, now).map((h) => h.state), ['quiet']);

  const hex = fixture('v2_hex_estimated') as { ac: unknown[]; total: number };
  assert.deepEqual([hex.ac, hex.total], [[], 0]);
  const looked = parseTraffic(hex, now);
  assert.deepEqual(looked, [area]);
  assert.deepEqual((fixture('v2_hex') as { estimated: unknown[] }).estimated, []);
  assert.deepEqual((fixture('v1_search') as { estimated: unknown[] }).estimated, []);
});

test('contract: /v1/aircraft/{icao}/history gives the stays and the flight', () => {
  const history = parseHistory(fixture('v1_history'))!;
  assert.deepEqual(history.stays, [{ started: 1_799_982_000_000, ended: 1_799_999_940_000, ground: true }]);
  assert.equal(history.points.length, 72);
  assert.equal(Math.max(...history.points.map((p) => p.alt)), 36000);
  const flight = latestFlight(history)!;
  assert.deepEqual([flight.times.takeoff, flight.times.landed, flight.times.ended], [1_800_000_060_000, 1_800_007_500_000, true]);
});

test('contract: links are written and read as the Android app writes and reads them', () => {
  // contract/links.json is read by ShareLinkTest.kt too: `shared` is what the Android app's share sends,
  // and `opens` is what each link names. The Android app opens the aircraft, airport and flight ones.
  const links = JSON.parse(readFileSync(new URL('../contract/links.json', import.meta.url), 'utf8')) as {
    shared: { hex: string; lat: number; lon: number; zoom: number; hash: string }[];
    opens: { hash: string; link: Link }[];
  };
  for (const s of links.shared) {
    assert.equal(formatLink({ zoom: s.zoom, lat: s.lat, lon: s.lon, aircraft: s.hex }), s.hash);
    assert.equal(parseLink(s.hash).aircraft, s.hex);
  }
  for (const o of links.opens) assert.deepEqual(parseLink(o.hash), o.link, o.hash);
  assert.ok(links.shared.length >= 4 && links.opens.length >= 20);
});

test('contract: the paths the app builds are the ones the backend routes', () => {
  const urls = JSON.parse(readFileSync(new URL('../contract/urls.json', import.meta.url), 'utf8')) as { web: string[]; android: string[] };
  const listed = urls.web;
  const built = [
    queryPath({ kind: 'point', lat: 51.47, lon: -0.45, radiusNm: 10 }),
    queryPath({ kind: 'bbox', bbox: [-12.3, 35.1, 30.5, 60.2] }),
    queryPath({ kind: 'bbox', bbox: null }),
    lookupPath('4ca6fb'),
    // All starred aircraft in one request.
    lookupPath(['4ca6fb', '40649f']),
    searchPath('fr 922'),
    historyPath('4ca6fb'),
    flightsPath('4ca6fb'),
    flightsPath('4ca6fb', 20, 1_800_000_000_000),
    newestLegsPath('4ca6fb'),
    legPath('4ca6fb-1800000000000'),
    // Case and spaces are the backend's to ignore, and the app drops them too.
    callsignPath('ba 117'),
    callsignPath('ba 117', 40, 1_800_000_000_000),
    newestFlightPath('ba 117'),
    boardPath('lebl'),
    boardPath('lebl', 1),
    callsignRoutesPath('ba 117'),
    airportRoutesPath('lebl'),
    weatherPath('lebl'),
    EMERGENCIES_PATH,
    STATS_PATH,
    PERIOD_PATH,
    playbackPath(1_797_519_600_000, { west: -10, south: 45, east: 10, north: 55 }, 2),
  ];
  assert.deepEqual(built, listed);
});

test('contract: an estimated aircraft is listed apart, marked, and never read as a fix', () => {
  // BAW176A, last heard over the Gulf of Saint Lawrence 1 h 12 min before the reply.
  for (const name of ['v2_point_estimated', 'v1_aircraft_estimated']) {
    const body = fixture(name) as { now?: number; now_ms?: number };
    const serverNow = (body.now ?? body.now_ms)!;
    const now = serverNow + 3_000; // this device's clock runs 3 s ahead of the backend's
    const crafts = parseTraffic(body, now);
    assert.equal(crafts.length, 1, name);
    const c = crafts[0]!;
    assert.deepEqual([c.hex, c.callsign, c.type, c.kind, c.alt, c.gs, c.track, c.ground, c.parked, c.vrate], ['400773', 'BAW176A', 'B772', 'wide', 38000, 626.1, 74.4, false, false, null]);
    assert.deepEqual([c.lat, c.lon], [53.274772, -47.407494]);
    assert.deepEqual(c.estimated, { lastAt: now - 72 * 60_000, lastLat: 48.38846, lastLon: -65.72472, errM: 460290, to: 'LHR' });
    assert.equal(estimatedText(c.estimated!, now), 'Estimated position · last heard 1 h 12 min ago');
    assert.equal(estimateFact(c.estimated!), 'towards LHR, within about 460 km');
    // Drawn for as long as the replies list it, dimmer than a live aircraft can be while it is fresh.
    assert.equal(fade(now - c.fixAt, false), 1);
    assert.ok(ESTIMATED_ALPHA < 0.5);
    // The way from the last point of its track is a gap, dashed, never a flown line.
    const line = estimateLine({ lat: 48.38846, lon: -65.72472, alt: 38000 }, positionAt(c, now) && { lat: c.lat, lon: c.lon, alt: c.alt });
    assert.deepEqual(line.features.map((f) => f.properties.gap), [1]);
    // It is on no board: an estimate over an airport is neither arriving nor departing.
    const low = { ...c, alt: 3000, track: 180 };
    assert.deepEqual(airportBoard(c.lat - 0.2, c.lon, [low]), { ground: [], arriving: [], departing: [] });
    assert.equal(airportBoard(c.lat - 0.2, c.lon, [{ ...low, estimated: undefined }]).arriving.length, 1);
  }
  assert.equal(estimatedText({ lastAt: 0, lastLat: 0, lastLon: 0, errM: 0, to: '' }, 14 * 60_000), 'Estimated position · last heard 14 min ago');
  assert.equal(estimateFact({ lastAt: 0, lastLat: 0, lastLon: 0, errM: 64_100, to: '' }), 'within about 64 km');

  // Heard again: the live row replaces the estimate, and nothing of it is kept.
  const body = fixture('v2_point_estimated') as { now: number };
  const store = new Traffic();
  store.replace(parseTraffic(body, body.now), body.now, false);
  assert.ok(store.get('400773')!.estimated);
  const heard = { now: body.now + 60_000, ac: [{ hex: '400773', flight: 'BAW176A', lat: 53.2, lon: -9.5, seen_pos: 1, alt_baro: 38000, gs: 600, track: 100 }], estimated: [] };
  store.replace(parseTraffic(heard, heard.now), heard.now, false);
  assert.equal(store.get('400773')!.estimated, undefined);
  // A row heard and estimated in one reply is the heard one, and a row that does not say it is an estimate is skipped.
  const both = { ...heard, estimated: (fixture('v2_point_estimated') as { estimated: unknown[] }).estimated };
  assert.deepEqual(parseTraffic(both, heard.now).map((c) => [c.hex, c.lat, !!c.estimated]), [['400773', 53.2, false]]);
  assert.deepEqual(parseTraffic({ now: 1, ac: [], estimated: [{ icao: '400773', lat: 1, lon: 1 }, 7, null] }, 1), []);
  // A backend from before estimates, and the fixtures with an empty list, give what they gave.
  assert.equal(parseTraffic(fixture('v2_point'), 1_795_826_476_001).filter((c) => c.estimated).length, 0);
});

test('contract: the status line counts an estimated aircraft apart from those in view', () => {
  const now = Date.now();
  const heard = parseTraffic(fixture('v2_point'), now).filter((c) => !c.estimated);
  const estimated = parseTraffic(fixture('v1_aircraft_estimated'), now);
  assert.ok(heard.length >= 2 && estimated.length === 1 && estimated[0]!.estimated);
  // It read "3 aircraft in view" with two heard and one estimated.
  assert.equal(countText([...heard.slice(0, 2), ...estimated]), '2 in view · 1 estimated');
  assert.equal(countText(heard.slice(0, 2)), '2 aircraft in view');
  assert.equal(countText(estimated), '0 in view · 1 estimated');
  assert.equal(countText([]), '0 aircraft in view');
  assert.equal(countText(Array.from({ length: 1200 }, () => heard[0]!)), '1,200 aircraft in view');
});

test('contract: an aircraft last seen landing where nobody hears the ground is listed apart, as inferred', () => {
  // An EC45 helicopter of adsb.lol's archive, last heard 625 ft up by Cleveland Burke Lakefront and silent for 45 minutes.
  const board = parseBoard(fixture('v1_board_inferred'))!;
  assert.deepEqual(board.counts, { arrivals: 1, arrivalsFound: 0, arrivalsInferred: 1, inbound: 0, departures: 0, ground: 0, groundInferred: 1 });
  assert.deepEqual(board.ground, [], 'never among the aircraft heard on the ground');
  const [leg] = board.arrivals;
  assert.deepEqual([leg!.status, leg!.landed, leg!.landing, leg!.landingBasis, leg!.destination!.icao], ['landed', null, 'inferred', 'approach', 'KBKL']);
  assert.equal(landingText(leg!), 'never heard on the ground: inferred from its approach');
  // The note above the rows is made from the same counts, so it says what the row says.
  assert.equal(unheardNote(board.counts), 'The touchdown of the landing was not heard: 1 was never heard on the ground and is inferred. Each row says which.');
  assert.deepEqual(legFacts(leg!, board.serverNow, (p) => p.icao, (ms) => String(ms)).find((f) => f.label === 'Landed'), { label: 'Landed', value: 'not heard: inferred from its approach' });
  const [row] = board.groundInferred;
  assert.deepEqual(
    [row!.hex, row!.reg, row!.type, row!.category, row!.basis, row!.airport.icao, row!.lat, row!.lon, row!.since, row!.lastKm, row!.lastAlt, row!.legId, row!.leg!.id],
    ['4ca6fb', 'N979CC', 'EC45', 'A7', 'approach', 'KBKL', 41.5175, -81.6833, leg!.lastSeen, 0.1, 625, leg!.id, leg!.id],
  );
  // Drawn as a helicopter, by its type and by its category alone.
  assert.deepEqual([kindFor(row!.type, row!.category), kindFor('', row!.category)], ['heli', 'heli']);
  // An area reply lists the same row and counts it by airport, apart from the measured ground and the aircraft.
  for (const name of ['v2_point_inferred', 'v1_aircraft_inferred']) {
    const body = fixture(name);
    assert.deepEqual(parseInferredAirports(body), [{ icao: 'KBKL', lat: 41.5175, lon: -81.6833, inferred: 1 }], name);
    assert.deepEqual(inferredPoints(parseInferredAirports(body)).features.map((f) => f.properties), [{ icao: 'KBKL', n: 1 }], name);
    assert.deepEqual(parseGround(body), [], name);
    assert.deepEqual(parseTraffic(body, board.serverNow), [], name);
    const [listed] = parseInferred((body as { inferred: unknown }).inferred);
    assert.deepEqual([listed!.hex, listed!.airport.icao, listed!.leg], ['4ca6fb', 'KBKL', null], name);
  }
  const [own] = parseLegs(fixture('v1_flights_inferred'))!;
  assert.deepEqual([own!.landing, own!.landingBasis], ['inferred', 'approach']);
  // The replies from before say nothing of it, and read as none.
  assert.deepEqual(parseInferredAirports(fixture('v2_point')), []);
  assert.deepEqual(parseInferredAirports(fixture('v2_hex')), []);
  assert.deepEqual(parseBoard(fixture('v1_board_parked'))!.groundInferred, []);
});

test('contract: a heliport comes with its name, on a leg and on a parked row', () => {
  const [leg] = parseLegs(fixture('v1_flights_heliport'))!;
  assert.deepEqual(leg!.origin, { icao: 'EGLW', iata: '', lat: 51.4699, lon: -0.1795, name: 'London Heliport', kind: 'heliport' });
  assert.deepEqual(leg!.destination, { icao: 'GB-0343', iata: '', lat: 51.5179, lon: -0.0583, name: 'The Royal London Hospital Helipad', kind: 'heliport' });
  assert.equal(routeText(leg!), 'London Heliport → The Royal London Hospital Helipad');
  // An airport of a leg has neither: the app holds its name.
  const [flown] = parseLegs(fixture('v1_flights'))!;
  assert.deepEqual(Object.keys(flown!.destination!), ['icao', 'iata', 'lat', 'lon']);
  const later = 1_800_003_600_000;
  const [roof] = parseTraffic(fixture('v2_point_heliport'), later);
  assert.deepEqual([roof!.parked, roof!.parkedAt?.name, roof!.parkedAt?.kind], [true, 'The Royal London Hospital Helipad', 'heliport']);
  const [hit] = hitsFromSearch(fixture('v1_search_heliport'), later);
  assert.deepEqual([hit!.state, hit!.craft.parkedAt?.icao, hit!.craft.parkedAt?.name], ['parked', 'GB-0343', 'The Royal London Hospital Helipad']);
  // Parked at an airport, the row names the airport by its codes, and a live row names nothing.
  const [live, parked] = hitsFromSearch(fixture('v1_search'), later);
  assert.deepEqual([live!.craft.parkedAt, parked!.craft.parkedAt], [undefined, { icao: 'EGLL', iata: 'LHR', lat: 51.4707, lon: -0.4599, kind: 'airport' }]);
  assert.deepEqual(parseTraffic(fixture('v2_point_parked'), later).map((c) => c.parkedAt?.icao), ['EGLL', 'EGLL']);
  assert.ok(parseTraffic(fixture('v2_point'), later).every((c) => c.parkedAt === undefined));
});

test('contract: an aircraft landed by inference is found by its address and by its registration, as inferred', () => {
  // The helicopter of the board above, 45 minutes after its last fix: the tracker no longer holds it. On the live
  // site OO-SBA, landed at Tenerife South by inference, was not found by search, and its link said "No aircraft heard".
  const looked = fixture('v2_hex_inferred') as { now: number; ac: unknown[]; inferred: Record<string, unknown>[] };
  const now = looked.now;
  assert.deepEqual(looked.ac, []);
  // An area reply's reader never makes an aircraft of it: nothing was measured.
  assert.deepEqual(parseTraffic(looked, now), []);
  const [craft] = parseLookup(looked, now);
  assert.deepEqual([craft!.hex, craft!.reg, craft!.type, craft!.kind, craft!.parked, craft!.ground, craft!.estimated], ['4ca6fb', 'N979CC', 'EC45', 'heli', false, false, undefined]);
  const at = craft!.inferred!;
  assert.deepEqual([at.airport.icao, at.basis, at.lastKm, at.lastAlt, at.legId, now - at.since], ['KBKL', 'approach', 0.1, 625, '4ca6fb-1798275374000', 45 * 60_000]);
  // Its place is the airport's reference point, and it is counted nowhere and drawn nowhere.
  assert.deepEqual([craft!.lat, craft!.lon], [at.airport.lat, at.airport.lon]);
  assert.equal(countText([craft!]), '0 aircraft in view');
  assert.equal(inferredText(at), 'last seen landing at BKL, not heard on the ground');
  // A row that does not say it is inferred, or lacks its airport, is not shown as one.
  const row = looked.inferred[0]!;
  assert.deepEqual(parseLookup({ ...looked, inferred: [{ ...row, inferred: undefined }, { ...row, airport: null }, { ...row, since_ms: null }, 7, null] }, now), []);
  // Heard again in the same reply, it is the aircraft heard.
  const heard = { hex: '4ca6fb', lat: 41.5, lon: -81.6, alt_baro: 900, seen_pos: 1 };
  assert.deepEqual(parseLookup({ ...looked, ac: [heard] }, now).map((c) => [c.hex, c.inferred]), [['4ca6fb', undefined]]);

  const found = fixture('v1_search_inferred') as { now_ms: number; results: unknown[]; inferred: Record<string, unknown>[] };
  assert.deepEqual(found.results, []);
  const hits = hitsFromSearch(found, found.now_ms);
  assert.deepEqual(hits.map((h) => [h.state, h.craft.hex, h.craft.inferred!.airport.icao, h.rank]), [['inferred', '4ca6fb', 'KBKL', 1]]);
  // For its first half hour of silence the tracker still holds it, quiet: it is listed once, as inferred.
  const quiet = { icao: '4ca6fb', callsign: null, reg: 'N979CC', state: 'quiet', lat: 41.5, lon: -81.6, age_s: 600, match: 'exact', field: 'reg' };
  assert.deepEqual(hitsFromSearch({ ...found, results: [quiet] }, found.now_ms).map((h) => h.state), ['inferred']);
  assert.deepEqual(hitsFromSearch({ ...found, results: [{ ...quiet, state: 'live', age_s: 1 }] }, found.now_ms).map((h) => h.state), ['live']);
  // An older backend sends no such list.
  assert.deepEqual(hitsFromSearch({ now_ms: found.now_ms, results: [] }, found.now_ms), []);
});
