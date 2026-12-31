import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { boxFor, boxHolds, dayOf, holeAt, momentOf, nearest, parsePeriod, parseStep, pastCrafts, periodText, placeAt, playbackPath, playOn, sampleText, stepAt, staleBox, type Period, type PastTrack } from '../src/playback.ts';
import { formatLink, parseLink } from '../src/link.ts';

const fixture = (name: string) => JSON.parse(readFileSync(new URL(`../contract/fixtures/${name}.json`, import.meta.url), 'utf8')) as Record<string, unknown>;
const NOON = Date.UTC(2026, 11, 17, 12);
const MIN = 60_000;
const HOUR = 60 * MIN;

const track = (points: number[][], over: Partial<PastTrack> = {}): PastTrack => ({ hex: '4ca7b5', flight: '4ca7b5-1', callsign: 'RYR1', reg: '', type: 'B738', kind: 'narrow', source: 'skytrace', points, ...over });

test('playback: the period of the contract', () => {
  const p = parsePeriod(fixture('v1_playback'))!;
  assert.deepEqual([p.stepMs, p.from, p.to, p.holes, p.complete], [15 * MIN, 1_798_243_200_000, 1_798_247_700_000, [], true]);
  assert.deepEqual(p.sources.map((s) => s.source), ['adsb.lol archive', 'skytrace']);
  assert.match(p.archive!.notice, /Open Database License/);
  // Nothing held yet, an older backend, and a reply that is something else.
  assert.equal(parsePeriod({ step_ms: 900_000, from_ms: null, to_ms: null, holes: [] }), null);
  assert.equal(parsePeriod({ error: 'not found' }), null);
  assert.equal(parsePeriod(null), null);
});

test('playback: a step of the contract', () => {
  const s = parseStep(fixture('v1_playback_step'))!;
  assert.deepEqual([s.from, s.to - s.from, s.oneIn, s.tracks.length], [1_798_244_100_000, 15 * MIN, 1, 2]);
  const archive = s.tracks.find((t) => t.source !== 'skytrace')!;
  assert.deepEqual([archive.hex, archive.callsign, archive.type, archive.source, archive.flight], ['4d20f6', 'VJT861', 'GLEX', 'adsb.lol archive', '4d20f6-1798242037000']);
  assert.match(s.archive!.notice, /adsb\.lol/);
  assert.equal(parseStep({ error: 'nothing is held of that time' }), null);
  // A row that is no track is left out, not the whole reply.
  assert.equal(parseStep({ from_ms: 0, to_ms: 900_000, one_in: 1, tracks: [{ icao: '4ca7b5' }, null, { icao: '4ca7b5', flight: 'x', points: [[0, 1, 2, 3, 4, 5]] }] })!.tracks.length, 1);
});

test('playback: an aircraft is on the line between two points, and nowhere in a silence', () => {
  const t = track([[0, 50, 0, 10_000, 400, 350], [100, 51, 2, 20_000, 500, 10], [701, 55, 3, 20_000, 500, 10], [800, 56, 4, 0, 10, 10]]);
  assert.deepEqual(placeAt(t, 0), { lat: 50, lon: 0, alt: 10_000, gs: 400, track: 350 });
  assert.deepEqual(placeAt(t, 50), { lat: 50.5, lon: 1, alt: 15_000, gs: 450, track: 0 });
  // 601 seconds between two points: nobody heard it, so it is not drawn as if somebody had.
  assert.equal(placeAt(t, 400), null);
  assert.deepEqual(placeAt(t, 800), { lat: 56, lon: 4, alt: 0, gs: 10, track: 10 });
  // Before its first point and after its last it was not heard either.
  assert.equal(placeAt(t, -1), null);
  assert.equal(placeAt(t, 801), null);
  // Ten minutes to the second is still heard.
  assert.ok(placeAt(track([[0, 50, 0, 0, 0, 0], [600, 51, 0, 0, 0, 0]]), 300));
  // Over the antimeridian the short way.
  assert.equal(placeAt(track([[0, 0, 179, 0, 0, 0], [100, 0, -179, 0, 0, 0]]), 75)!.lon, -179.5);
});

test('playback: what the map draws at a moment is one craft an aircraft', () => {
  const step = { from: NOON, to: NOON + 15 * MIN, oneIn: 1, archive: null, tracks: [
    track([[0, 50, 0, 10_000, 400, 90], [300, 51, 0, 0, 5, 90]]),
    // The same aircraft leaves again at the moment its first leg ends.
    track([[300, 51, 0, 0, 5, 90], [900, 52, 0, 9_000, 300, 90]], { flight: '4ca7b5-2', callsign: 'RYR2' }),
    track([[600, 10, 10, 30_000, 450, 90], [900, 11, 10, 30_000, 450, 90]], { hex: '406b2c', flight: '406b2c-1', callsign: '', reg: 'G-ABCD' }),
  ] };
  const at = (s: number) => pastCrafts(step, NOON + s * 1000, 1_000).map((c) => [c.hex, c.callsign || c.reg, c.alt, c.ground, c.legId]);
  assert.deepEqual(at(0), [['4ca7b5', 'RYR1', 10_000, false, '4ca7b5-1']]);
  assert.deepEqual(at(300), [['4ca7b5', 'RYR2', 0, true, '4ca7b5-2']]);
  assert.deepEqual(at(900).map((c) => c[0]), ['4ca7b5', '406b2c']);
  // Drawn where it was, not carried on from there by its speed.
  assert.equal(pastCrafts(step, NOON, 1_000)[0]!.fixAt, 1_000);
});

test('playback: a moment outside what is held becomes the nearest one that is', () => {
  const p: Period = { stepMs: 15 * MIN, from: NOON, to: NOON + 10 * HOUR, holes: [{ from: NOON + 2 * HOUR, to: NOON + 4 * HOUR }], complete: true, sources: [], archive: null };
  assert.equal(nearest(p, NOON + HOUR), NOON + HOUR);
  assert.equal(nearest(p, 0), NOON);
  // The end is no moment to play from: a minute before it is.
  assert.equal(nearest(p, NOON + 99 * HOUR), NOON + 10 * HOUR - MIN);
  assert.equal(nearest(p, NOON + 2.5 * HOUR), NOON + 2 * HOUR - MIN);
  assert.equal(nearest(p, NOON + 3.5 * HOUR), NOON + 4 * HOUR);
  assert.equal(holeAt(p, NOON + 2 * HOUR)?.to, NOON + 4 * HOUR);
  assert.equal(holeAt(p, NOON + 4 * HOUR), null);
  assert.equal(stepAt(p, NOON + 16 * MIN), NOON + 15 * MIN);
});

test('playback: the clock runs at its speed, waits for tracks, jumps a hole and stops at the end', () => {
  const p: Period = { stepMs: 15 * MIN, from: NOON, to: NOON + 2 * HOUR, holes: [{ from: NOON + 30 * MIN, to: NOON + HOUR }], complete: true, sources: [], archive: null };
  const all = () => true;
  assert.deepEqual(playOn(p, NOON, 100, 60, all), { t: NOON + 6_000, state: 'playing' });
  // A hidden tab is not played through.
  assert.deepEqual(playOn(p, NOON, 60_000, 60, all), { t: NOON + 250 * 60, state: 'playing' });
  // The next step is not here yet: the clock stands at its door.
  assert.deepEqual(playOn(p, NOON + 15 * MIN - 1_000, 100, 60, (from) => from < NOON + 15 * MIN), { t: NOON + 15 * MIN - 1, state: 'waiting' });
  assert.deepEqual(playOn(p, NOON, 100, 60, () => false), { t: NOON, state: 'waiting' });
  assert.deepEqual(playOn(p, NOON + 30 * MIN - 1_000, 100, 60, all), { t: NOON + HOUR, state: 'jumped' });
  assert.deepEqual(playOn(p, NOON + 2 * HOUR - 1_000, 100, 60, all), { t: NOON + 2 * HOUR - 1, state: 'ended' });
});

test('playback: views a little apart ask for the same box', () => {
  const view = (west: number, south: number, east: number, north: number) => ({ west, south, east, north });
  assert.deepEqual(boxFor(view(-1.2, 50.3, 1.4, 52.1)), view(-2, 50, 2, 54));
  assert.deepEqual(boxFor(view(-1.9, 50.1, 1.1, 52.3)), view(-2, 50, 2, 54));
  assert.deepEqual(boxFor(view(-12, 36, 28, 59)), view(-20, 30, 30, 60));
  // Half the globe or more is all of it, and the poles are the end.
  assert.deepEqual(boxFor(view(-150, -70, 60, 88)), view(-180, -90, 180, 90));
  assert.deepEqual(boxFor(view(-20, 70, 20, 89)), view(-20, 70, 20, 90));
  // A map moved round the globe asks for where it is.
  assert.deepEqual(boxFor(view(358, 50, 362, 52)), view(-2, 50, 2, 52));
  const pacific = boxFor(view(170, -10, 195, 5));
  assert.deepEqual(pacific, view(170, -10, 200, 10));
  assert.equal(playbackPath(NOON, pacific, 1), `/v1/playback/${NOON}?bbox=170,-10,-160,10`);
  assert.equal(playbackPath(NOON, view(-180, -90, 180, 90), 4), `/v1/playback/${NOON}?bbox=-180,-90,180,90&one_in=4`);

  assert.ok(boxHolds(pacific, view(175, -5, 190, 0)) && boxHolds(pacific, view(-185, -5, -170, 0)));
  assert.ok(!boxHolds(pacific, view(160, -5, 175, 0)));
  // Zoomed in, a sample is asked for again, and all of them are not.
  const europe = view(-20, 30, 30, 60);
  assert.equal(staleBox(europe, 1, view(0, 50, 2, 52)), false);
  assert.equal(staleBox(europe, 2, view(0, 50, 2, 52)), true);
  assert.equal(staleBox(europe, 2, view(-12, 36, 28, 59)), false);
  assert.equal(staleBox(europe, 1, view(25, 36, 45, 59)), true);
});

test('playback: the scrubber holds one day of the reader, whatever its length', () => {
  const { from, to } = dayOf(NOON);
  assert.ok(from <= NOON && NOON < to);
  assert.deepEqual([new Date(from).getHours(), new Date(to).getHours()], [0, 0]);
  assert.equal(momentOf('2026-12-17', '14:05'), new Date(2026, 11, 17, 14, 5).getTime());
  assert.equal(momentOf('2026-12-17', '14:05:30'), new Date(2026, 11, 17, 14, 5, 30).getTime());
  assert.equal(momentOf('', '14:05'), null);
  assert.equal(momentOf('2026-12-17', ''), null);
  assert.equal(momentOf('2026-02-31', '10:00'), null);
});

test('playback: words for the period and the sample', () => {
  assert.equal(sampleText(1), '');
  assert.equal(sampleText(4), '1 in 4 aircraft shown. Zoom in to see them all.');
  const p: Period = { stepMs: 15 * MIN, from: NOON, to: NOON + 50 * HOUR, holes: [], complete: true, sources: [], archive: null };
  assert.match(periodText(p), /17 Dec|Dec 17/);
  assert.match(periodText({ ...p, complete: false }), /still being prepared/);
  assert.match(periodText({ ...p, holes: [{ from: NOON + HOUR, to: NOON + 3 * HOUR }] }), /Nothing was recorded/);
});

test('links: a moment of the past, alone and with what is open in it', () => {
  const at = Date.UTC(2026, 11, 17, 14, 5);
  assert.deepEqual(parseLink('#5.00/50.0000/8.0000/at/2026-12-17T14:05Z'), { zoom: 5, lat: 50, lon: 8, at });
  assert.deepEqual(parseLink('#/at/2026-12-17T14:05:30Z/ac/4CA7B5'), { at: at + 30_000, aircraft: '4ca7b5' });
  assert.deepEqual(parseLink('#at/2026-12-17t14:05z'), { at });
  assert.deepEqual(parseLink('#/at/2026-12-17T14%3A05Z'), { at });
  for (const bad of ['2026-13-17T14:05Z', '2026-02-30T14:05Z', '2026-12-17', '2026-12-17T14:05', 'yesterday', '1797516300000', '']) assert.deepEqual(parseLink(`#/at/${bad}`), {}, bad);
  assert.equal(formatLink({ zoom: 5, lat: 50, lon: 8, at }), '#5.00/50.0000/8.0000/at/2026-12-17T14:05Z');
  assert.equal(formatLink({ at: at + 30_400, aircraft: '4ca7b5' }), '#/at/2026-12-17T14:05:30Z/ac/4ca7b5');
  assert.deepEqual(parseLink(formatLink({ zoom: 5, lat: 50, lon: 8, at, flight: '4ca7b5-1' })), { zoom: 5, lat: 50, lon: 8, at, flight: '4ca7b5-1' });
});
