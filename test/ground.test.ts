import { test } from 'node:test';
import assert from 'node:assert/strict';
import { cleanCallsign } from '../src/callsign.ts';
import { groundPoints, inferredPoints, parseGround, parseInferredAirports } from '../src/ground.ts';
import { parseBoard, parseLeg } from '../src/legs.ts';
import { hitsFromSearch } from '../src/search.ts';
import { parseTraffic } from '../src/traffic.ts';

const NOW = 1_800_000_000_000;
const JFK = { icao: 'KJFK', lat: 40.6394, lon: -73.7793, parked: 260, moving: 2 };
const TEB = { icao: 'KTEB', lat: 40.8501, lon: -74.0608, parked: 30, moving: 0 };

test('an area reply says how many aircraft are on each airport\'s ground', () => {
  // The point query lists 200 parked rows at most: the counts are the backend's, not the rows'.
  const point = { now: NOW, ac: [], airports: [JFK, TEB] };
  assert.deepEqual(parseGround(point), [JFK, TEB]);
  assert.deepEqual(parseGround({ now_ms: NOW, count: 0, aircraft: [], airports: [TEB] }), [TEB]);
  // Nobody on any ground is an answer, and not the same as a reply that does not say.
  assert.deepEqual(parseGround({ now: NOW, ac: [], airports: [] }), []);
});

test('a reply without airports, from an older backend or adsb.lol, says nothing about the ground', () => {
  for (const body of [{ now: NOW, ac: [{ hex: 'aaaaaa', lat: 1, lon: 1 }] }, { now_ms: NOW, aircraft: [] }, { now: NOW, ac: [], airports: null }, { airports: 'KJFK' }, null, 'x', 7]) {
    assert.equal(parseGround(body), null, JSON.stringify(body));
  }
  assert.deepEqual(groundPoints(null).features, []);
});

test('a row that is not an airport with two counts is left out', () => {
  const rows = [JFK, null, 4, { icao: 'KLGA', lat: 40.7, lon: -73.9, parked: 3 }, { icao: '', lat: 1, lon: 1, parked: 1, moving: 1 }, { icao: 'KEWR', lat: 'x', lon: -74, parked: 1, moving: 1 },
    { icao: 'KBOS', lat: 42.36, lon: -71, parked: -1, moving: 0 }, { icao: ' KPHL ', lat: 39.87, lon: -75.24, parked: 4.9, moving: 0 }];
  assert.deepEqual(parseGround({ airports: rows }), [JFK, { icao: 'KPHL', lat: 39.87, lon: -75.24, parked: 4, moving: 0 }]);
});

test('the map gets a point for each airport with somebody on its ground, the busiest first', () => {
  const empty = { icao: 'KLGA', lat: 40.7772, lon: -73.8726, parked: 0, moving: 0 };
  const taxiing = { icao: 'KEWR', lat: 40.6894, lon: -74.1705, parked: 0, moving: 30 };
  const points = groundPoints([TEB, empty, JFK, taxiing]);
  assert.deepEqual(points.features.map((f) => [f.properties.icao, f.properties.n]), [['KJFK', 262], ['KEWR', 30], ['KTEB', 30]]);
  assert.deepEqual(points.features[0]!.geometry, { type: 'Point', coordinates: [-73.7793, 40.6394] });
});

test('a callsign of filler is no callsign, whichever reply carries it', () => {
  for (const junk of ['', ' ', '        ', '00000000', '0', ' 000 ', '@@@@@@@@', '????????', '--------', '________', '........', '0-0 0', null, undefined, 7]) {
    assert.equal(cleanCallsign(junk), '', JSON.stringify(junk));
  }
  for (const [given, kept] of [['RYR922  ', 'RYR922'], [' N100AB', 'N100AB'], ['1', '1'], ['A0', 'A0'], ['0001', '0001'], ['A@B ', 'A@B']]) {
    assert.equal(cleanCallsign(given), kept);
  }
  // adsb.lol's shape and an older backend's, the wide view, a search hit, a leg and a board's ground.
  const point = parseTraffic({ now: NOW, ac: [{ hex: 'aaaaaa', flight: '00000000', r: 'EC-ZZZ', lat: 1, lon: 1 }, { hex: 'bbbbbb', flight: '        ', lat: 1, lon: 1 }, { hex: 'cccccc', flight: 'IBE04FR ', lat: 1, lon: 1 }] }, NOW);
  assert.deepEqual(point.map((c) => c.callsign), ['', '', 'IBE04FR']);
  const wide = parseTraffic({ now_ms: NOW, aircraft: [{ icao: 'aaaaaa', callsign: '00000000', lat: 1, lon: 1 }, { icao: 'bbbbbb', callsign: '@@@@@@@@', lat: 1, lon: 1 }] }, NOW);
  assert.deepEqual(wide.map((c) => c.callsign), ['', '']);
  const hit = { icao: 'aaaaaa', callsign: '00000000', reg: 'EC-ZZZ', state: 'live', lat: 1, lon: 1, fix_ms: NOW, age_s: 0, match: 'exact', field: 'reg' };
  assert.deepEqual(hitsFromSearch({ now_ms: NOW, results: [hit] }, NOW)!.map((h) => [h.craft.callsign, h.craft.reg]), [['', 'EC-ZZZ']]);
  assert.equal(parseLeg({ id: 'aaaaaa-5', icao: 'aaaaaa', callsign: '00000000', status: 'landed', first_seen_ms: 5, last_seen_ms: 9 })!.callsign, '');
  const board = parseBoard({ now_ms: 5, arrivals: [], departures: [], ground: [{ icao: 'aaaaaa', callsign: '--------', lat: 1, lon: 2, state: 'parked', since_ms: 3 }] })!;
  assert.equal(board.ground[0]!.callsign, '');
});

test('inferred aircraft are counted by airport apart from the measured ground, and a bad row is left out', () => {
  const TFS = { icao: 'GCTS', lat: 28.0445, lon: -16.5725, inferred: 4 };
  const LPA = { icao: 'GCLP', lat: 27.9319, lon: -15.3866, inferred: 9 };
  const body = { now: NOW, ac: [], airports: [], airports_inferred: [TFS, LPA, { ...TFS, icao: 'GCXO', inferred: 0 }, { ...TFS, icao: '' }, { ...TFS, lat: 'x' }, null] };
  assert.deepEqual(parseInferredAirports(body), [TFS, LPA]);
  // The measured ground is untouched by them.
  assert.deepEqual(parseGround(body), []);
  assert.deepEqual(inferredPoints(parseInferredAirports(body)).features.map((f) => [f.properties.icao, f.properties.n]), [['GCLP', 9], ['GCTS', 4]]);
  for (const none of [{ now: NOW, ac: [] }, { airports_inferred: 'GCTS' }, null, 7]) assert.deepEqual(parseInferredAirports(none), []);
});
