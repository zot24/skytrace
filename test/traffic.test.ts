import { test } from 'node:test';
import assert from 'node:assert/strict';
import { fade, keeps, lookupDue, lookupReplaces, noFilters, parseTraffic, positionAt, SLIP_MS, Traffic } from '../src/traffic.ts';
import { airportBoard } from '../src/board.ts';
import { airportsFromRows, hitsFromSearch, matchRank, searchable, searchAirports, searchKey } from '../src/search.ts';

const NOW = 1_798_151_318_000;

// Rows as the live backend sent them for /v2/point/41.30/2.08/25 on 24 December 2026, cut down.
const point = {
  now: NOW,
  ac: [
    { hex: '3420cc', flight: 'IBE04FR', r: 'EC-IZR', t: 'A320', category: 'A3', alt_baro: 'ground', track: 154.7, lastPosition: { lat: 41.289768, lon: 2.069153, seen_pos: 15264.066 }, parked_since: NOW - 15_264_463, dst: 0.785, dir: 218.5 },
    { hex: '344099', flight: 'VLG1075 ', r: 'EC-LLJ', t: 'A320', category: 'A3', alt_baro: 1825, gs: 168.2, track: 19.1, lat: 41.177444, lon: 2.034424, seen_pos: 4.5 },
    { hex: '344397', flight: 'F10', alt_baro: 'ground', lastPosition: { lat: 41.29034, lon: 2.069901, seen_pos: 272543.673 }, parked_since: NOW - 272_878_921 },
    { hex: 'nopos1', flight: 'X' },
    { flight: 'NOHEX', lat: 1, lon: 1 },
  ],
};

test('point rows: live, parked, and rows without a position', () => {
  const crafts = parseTraffic(point, NOW + 250);
  assert.equal(crafts.length, 3);
  const [parked, live, bare] = crafts;
  assert.equal(parked!.parked, true);
  assert.equal(parked!.alt, 0);
  assert.equal(parked!.lat, 41.289768);
  assert.equal(parked!.parkedSince, NOW + 250 - 15_264_463);
  assert.equal(live!.callsign, 'VLG1075');
  assert.equal(live!.parked, false);
  assert.equal(live!.alt, 1825);
  assert.equal(live!.kind, 'narrow');
  assert.equal(live!.fixAt, NOW + 250 - 4500);
  assert.equal(bare!.kind, 'unknown');
  assert.equal(bare!.reg, '');
});

test('bbox rows from /v1/aircraft', () => {
  const crafts = parseTraffic({ now_ms: NOW, aircraft: [
    { icao: '06432B', callsign: 'APO7575', reg: '5N-CEG', type: 'B772', lat: 41.56, lon: 2.25, alt_ft: 37000, ground: false, gs_kt: 521.7, track: 167.8, fix_ms: NOW - 36_000, state: 'moving' },
    { icao: '344045', callsign: 'TWR', type: 'TWR', lat: 41.28, lon: 2.0, alt_ft: null, ground: true, gs_kt: 0, track: 0, fix_ms: NOW - 1000, state: 'stationary', since_ms: 1 },
  ] }, NOW);
  assert.equal(crafts.length, 2);
  assert.equal(crafts[0]!.hex, '06432b');
  assert.equal(crafts[0]!.kind, 'wide');
  assert.equal(crafts[0]!.fixAt, NOW - 36_000);
  assert.equal(crafts[1]!.ground, true);
  assert.equal(crafts[1]!.parked, false);
});

test('a callsign the transponder never set is no callsign', () => {
  const [a, b] = parseTraffic({ now: NOW, ac: [{ hex: 'aaaaaa', flight: '@@@@@@@@', lat: 1, lon: 1 }, { hex: 'bbbbbb', flight: 'A@B ', lat: 1, lon: 1 }] }, NOW);
  assert.equal(a!.callsign, '');
  assert.equal(b!.callsign, 'A@B');
});

test('junk bodies give nothing', () => {
  assert.deepEqual(parseTraffic(null, NOW), []);
  assert.deepEqual(parseTraffic({ error: 'not found' }, NOW), []);
  assert.deepEqual(parseTraffic({ ac: [null, 3, 'x'] }, NOW), []);
});

test('fade: full when fresh, dim when stale, gone when old', () => {
  assert.equal(fade(0, false), 1);
  assert.equal(fade(30_000, false), 1);
  assert.ok(fade(31_000, false)! < 0.51);
  assert.ok(fade(59_000, false)! > 0.19);
  assert.equal(fade(60_000, false), null);
  assert.equal(fade(60_000, true), 1);
  assert.equal(fade(180_000, true), null);
});

test('a new fix eases in from where the aircraft was drawn', () => {
  const store = new Traffic();
  const a = parseTraffic({ now: NOW, ac: [{ hex: 'aaaaaa', lat: 10, lon: 10, gs: 360, track: 90, alt_baro: 30000, seen_pos: 0 }] }, NOW);
  store.replace(a, NOW, false);
  const drawn = positionAt(store.get('aaaaaa')!, NOW + 5000);
  assert.ok(drawn.lon > 10.008, 'dead reckoned east');
  // The next fix says it is slightly south of where it was drawn.
  const b = parseTraffic({ now: NOW + 5000, ac: [{ hex: 'aaaaaa', lat: 9.99, lon: drawn.lon, gs: 360, track: 90, alt_baro: 30000, seen_pos: 0 }] }, NOW + 5000);
  store.replace(b, NOW + 5000, false);
  const craft = store.get('aaaaaa')!;
  const at0 = positionAt(craft, NOW + 5000);
  assert.ok(Math.abs(at0.lat - drawn.lat) < 1e-9, 'no jump at the moment of the reply');
  const later = positionAt(craft, NOW + 5000 + SLIP_MS);
  assert.ok(Math.abs(later.lat - 9.99) < 1e-9, 'on the new fix once eased');
});

test('reduced motion draws the fix itself', () => {
  const [craft] = parseTraffic({ now: NOW, ac: [{ hex: 'aaaaaa', lat: 10, lon: 10, gs: 360, track: 90, alt_baro: 30000, seen_pos: 0 }] }, NOW);
  assert.deepEqual(positionAt(craft!, NOW + 30_000, false), { lat: 10, lon: 10 });
});

test('an area reply drops what it leaves out, except the pinned aircraft', () => {
  const store = new Traffic();
  store.replace(parseTraffic(point, NOW), NOW, false);
  store.pin('344099');
  store.replace(parseTraffic({ now: NOW + 5000, ac: [point.ac[0]] }, NOW + 5000), NOW + 5000, false);
  assert.deepEqual(store.list.map((c) => c.hex).sort(), ['3420cc', '344099']);
  store.pin(null);
  store.replace(parseTraffic({ now: NOW + 9000, ac: [point.ac[0]] }, NOW + 9000), NOW + 9000, false);
  assert.deepEqual(store.list.map((c) => c.hex), ['3420cc']);
});

test('a reply without type keeps the type already known', () => {
  const store = new Traffic();
  store.replace(parseTraffic(point, NOW), NOW, false);
  store.replace(parseTraffic({ now: NOW + 5000, ac: [{ hex: '344099', lat: 41.2, lon: 2.04, alt_baro: 2500, gs: 170, track: 19, seen_pos: 1 }] }, NOW + 5000), NOW + 5000, false);
  const c = store.get('344099')!;
  assert.equal(c.type, 'A320');
  assert.equal(c.kind, 'narrow');
  assert.equal(c.callsign, 'VLG1075');
});

test('filters: groups, bands, parked switch, and the pinned aircraft always shows', () => {
  const [parked, live] = parseTraffic(point, NOW);
  const f = noFilters();
  assert.ok(keeps(parked!, f) && keeps(live!, f));
  f.parked = false;
  assert.equal(keeps(parked!, f), false);
  f.parked = true;
  f.groups.add('heli');
  assert.equal(keeps(live!, f), false);
  f.groups.add('airliner');
  assert.equal(keeps(live!, f), true);
  f.bands.add('high');
  assert.equal(keeps(live!, f), false);
  live!.pinned = true;
  assert.equal(keeps(live!, f), true);
  f.bands.add('ground');
  assert.equal(keeps(parked!, f), true);
});

test('airport board sorts by ground, heading in, heading out', () => {
  const rows = (ac: object[]) => parseTraffic({ now: NOW, ac }, NOW);
  const LEBL = { lat: 41.2974, lon: 2.0833 };
  const crafts = rows([
    ...point.ac,
    // 20 nm south, low, tracking north: arriving.
    { hex: 'a00001', flight: 'ARR1', lat: 40.964, lon: 2.0833, alt_baro: 6000, gs: 240, track: 2, seen_pos: 1 },
    // 10 nm north, low, tracking north: departing.
    { hex: 'd00001', flight: 'DEP1', lat: 41.464, lon: 2.0833, alt_baro: 7000, gs: 280, track: 355, seen_pos: 1 },
    // Overflying at cruise towards the field: neither.
    { hex: 'c00001', flight: 'CRZ1', lat: 40.964, lon: 2.0833, alt_baro: 37000, gs: 450, track: 0, seen_pos: 1 },
    // Low but passing abeam, 30 nm out: neither.
    { hex: 'p00001', flight: 'PAS1', lat: 41.2974, lon: 1.42, alt_baro: 5000, gs: 200, track: 0, seen_pos: 1 },
    // Taxiing on the field.
    { hex: 'g00001', flight: 'TAX1', lat: 41.296, lon: 2.08, alt_baro: 'ground', gs: 12, track: 70, seen_pos: 1 },
  ]);
  const board = airportBoard(LEBL.lat, LEBL.lon, crafts);
  assert.deepEqual(board.arriving.map((r) => r.craft.callsign), ['VLG1075', 'ARR1']);
  assert.equal(board.arriving[1]!.etaMin, 5);
  assert.deepEqual(board.departing.map((r) => r.craft.callsign), ['DEP1']);
  assert.deepEqual(board.ground.map((r) => r.craft.callsign), ['TAX1', 'F10', 'IBE04FR']);
});

const airports = airportsFromRows([
  ['KJFK', 'JFK', 'John F Kennedy International Airport', 40.6398, -73.7789, 'L', 'New York'],
  ['LEBL', 'BCN', 'Josep Tarradellas Barcelona-El Prat Airport', 41.2971, 2.0785, 'L', 'Barcelona'],
  ['SVBC', 'BLA', 'General José Antonio Anzoategui International Airport', 10.1071, -64.6892, 'M', 'Barcelona'],
  ['LEMD', 'MAD', 'Adolfo Suárez Madrid–Barajas Airport', 40.4719, -3.5626, 'L', 'Madrid'],
  ['EGLL', 'LHR', 'London Heathrow Airport', 51.4706, -0.4619, 'L', 'London'],
]);

test('airport search: codes first, large before medium, accents ignored', () => {
  assert.equal(searchAirports(airports, 'jfk')[0]!.icao, 'KJFK');
  assert.equal(searchAirports(airports, 'LEMD')[0]!.iata, 'MAD');
  assert.deepEqual(searchAirports(airports, 'barcelona').map((a) => a.icao), ['LEBL', 'SVBC']);
  assert.equal(searchAirports(airports, 'suarez')[0]!.icao, 'LEMD');
  assert.equal(searchAirports(airports, 'heathrow')[0]!.icao, 'EGLL');
  assert.deepEqual(searchAirports(airports, 'j'), []);
  assert.deepEqual(searchAirports(airports, 'zzzz'), []);
});

test('search keys and what is worth sending', () => {
  assert.equal(searchKey('ec-mxv '), 'ECMXV');
  assert.equal(searchable('a'), false);
  assert.equal(searchable('fr 1234'), true);
  assert.equal(searchable('x'.repeat(17)), false);
});

test('/v1/search rows become aircraft', () => {
  const hits = hitsFromSearch({ now_ms: NOW, results: [
    { icao: '4CA123', callsign: 'RYR1234', reg: 'EI-ABC', type: 'B738', category: 'A3', state: 'live', lat: 50, lon: 8, alt_ft: 36000, ground: false, gs_kt: 440, track: 120, fix_ms: NOW - 8000, age_s: 8, match: 'exact', field: 'callsign', via: 'FR' },
    { icao: '3420cc', callsign: 'IBE04FR', reg: null, type: null, category: null, state: 'parked', lat: 41.29, lon: 2.07, alt_ft: null, ground: true, gs_kt: null, track: null, fix_ms: NOW - 9_000_000, age_s: 9000, parked_since_ms: NOW - 9_100_000 },
    { icao: 7, lat: 1, lon: 1 },
  ] }, NOW + 100);
  assert.equal(hits.length, 2);
  assert.equal(hits[0]!.via, 'FR');
  assert.equal(hits[0]!.craft.hex, '4ca123');
  assert.equal(hits[0]!.craft.fixAt, NOW + 100 - 8000);
  assert.equal(hits[1]!.state, 'parked');
  assert.equal(hits[1]!.craft.parked, true);
  assert.equal(hits[1]!.craft.parkedSince, NOW + 100 - 9_100_000);
  assert.deepEqual(hitsFromSearch({ error: 'not found' }, NOW), []);
});


test('an open parked aircraft the replies stop listing is looked up, and flies once the lookup hears it', () => {
  const store = new Traffic();
  const [parked] = parseTraffic(point, NOW);
  store.replace([parked!], NOW, false);
  store.pin(parked!.hex);
  // The view moves away: the reply leaves the open aircraft out, and it is kept as it was.
  store.replace([], NOW + 5_000, false);
  const held = store.get('3420cc')!;
  assert.equal(held.parked, true);
  assert.equal(lookupDue(held, NOW + 10_000, 0, 15_000), false);
  assert.equal(lookupDue(held, NOW + 16_000, 0, 15_000), true);
  assert.equal(lookupDue(held, NOW + 16_000, NOW + 10_000, 15_000), false);
  // /v2/hex two minutes after it was heard a moment at its stand: still parked.
  const [old] = parseTraffic({ now: NOW + 16_000, ac: [{ hex: '3420cc', flight: 'IBE04FR', alt_baro: 'ground', gs: 0, lastPosition: { lat: 41.289768, lon: 2.069153, seen_pos: 120 } }] }, NOW + 16_000);
  assert.equal(lookupReplaces(held, old!, NOW + 16_000), false);
  // /v2/hex once it has taken off: the panel must not go on saying parked.
  const [flying] = parseTraffic({ now: NOW + 16_000, ac: [{ hex: '3420cc', flight: 'IBE04FR', alt_baro: 2650, gs: 205.4, track: 190.4, lat: 41.25, lon: 2.1, seen_pos: 3 }] }, NOW + 16_000);
  assert.equal(lookupReplaces(held, flying!, NOW + 16_000), true);
  const now = store.upsert(flying!, NOW + 16_000);
  assert.equal(now.parked, false);
  assert.equal(now.alt, 2650);
  assert.equal(now.pinned, true);
  assert.equal(lookupReplaces(undefined, old!, NOW + 16_000), true);
});

test('an exact match comes first whichever list of the reply holds it', () => {
  // "DAL17" on the live site: eight callsigns that begin with it, then DAL17 itself, estimated, ninth. Enter opened DAL175.
  const live = (callsign: string, icao: string, match: string) => ({ icao, callsign, reg: null, state: 'live', lat: 40, lon: -80, alt_ft: 30000, ground: false, age_s: 2, match, field: 'callsign' });
  const estimated = (callsign: string, icao: string, match: string) => ({ icao, callsign, reg: null, type: 'A339', estimated: true, lat: 50, lon: -40, alt_ft: 38000, gs_kt: 480, track: 70, err_m: 90000,
    last: { fix_ms: NOW - 20 * 60_000, lat: 49, lon: -45 }, destination: { icao: 'EGLL', iata: 'LHR', lat: 51.47, lon: -0.46 }, match, field: 'callsign' });
  const inferred = (reg: string, icao: string, match: string, field: string) => ({ icao, callsign: null, reg, type: 'A320', category: 'A3', inferred: true, basis: 'descent',
    airport: { icao: 'GCTS', iata: 'TFS', lat: 28.0445, lon: -16.5725 }, lat: 28.0445, lon: -16.5725, position: 'airport', since_ms: NOW - 3_600_000, last_heard: { lat: 28.4, lon: -16.2, alt_ft: 9000, km: 54 }, flight_id: `${icao}-1`, match, field });
  const prefixes = ['DAL175', 'DAL1731', 'DAL1741', 'DAL1745', 'DAL1746', 'DAL1751', 'DAL1757', 'DAL1760'].map((c, i) => live(c, `a0000${i}`, 'prefix'));
  const hits = hitsFromSearch({ now_ms: NOW, results: prefixes, estimated: [estimated('DAL17', 'a11111', 'exact'), estimated('DAL1780', 'a22222', 'prefix')], inferred: [] }, NOW);
  assert.deepEqual(hits.map((h) => h.craft.callsign), ['DAL17', 'DAL175', 'DAL1731', 'DAL1741', 'DAL1745', 'DAL1746', 'DAL1751', 'DAL1757', 'DAL1760', 'DAL1780']);
  assert.deepEqual([hits[0]!.state, hits[0]!.rank, hits[9]!.state], ['estimated', 0, 'estimated']);
  // An exact registration of an aircraft landed by inference, over heard callsigns that only contain the text.
  const mixed = hitsFromSearch({ now_ms: NOW, results: [live('XOOSBA1', 'b00001', 'contains')], estimated: [], inferred: [inferred('OO-SBA', '44cc41', 'exact', 'reg')] }, NOW);
  assert.deepEqual(mixed.map((h) => [h.craft.hex, h.state]), [['44cc41', 'inferred'], ['b00001', 'live']]);
  // Matched alike, the one heard is first, and the backend's order within a list stands.
  const tie = hitsFromSearch({ now_ms: NOW, results: [live('DAL17', 'c00002', 'exact'), live('DAL17', 'c00001', 'exact')], estimated: [estimated('DAL17', 'c00000', 'exact')] }, NOW);
  assert.deepEqual(tie.map((h) => h.craft.hex), ['c00002', 'c00001', 'c00000']);
  // A callsign before a registration, and the query as typed before a flight number's callsign.
  assert.equal([matchRank({ match: 'exact', field: 'callsign' }), matchRank({ match: 'exact', field: 'reg' }), matchRank({ match: 'exact', field: 'callsign', via: 'DL' }), matchRank({ match: 'prefix', field: 'callsign' }), matchRank({})].join(), '0,1,10,100,303');
});
