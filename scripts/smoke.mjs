// Headless end-to-end check of the built web app. Nothing leaves this machine: the backend, the map
// styles and the tiles are all answered here, so the live backend and the feeds are never touched.
// Run `npm run build` first, or `npm run check` for everything.
import { spawn } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { inflateSync } from 'node:zlib';
import { launch } from './chromium.mjs';

const port = 4173;
const base = `http://127.0.0.1:${port}`;
const OLD_API = 'http://old-backend.test'; // answers 404 for /v1/search, as the backend on main does
const NEW_API = 'http://new-backend.test';
const shots = join(tmpdir(), 'skytrace-smoke');

const server = spawn(process.execPath, ['node_modules/vite/bin/vite.js', 'preview', '--host', '127.0.0.1', '--port', String(port), '--strictPort'], {
  stdio: 'inherit',
  detached: true,
});

let done = false;
function finish(code) {
  if (done) return;
  done = true;
  try {
    process.kill(-server.pid, 'SIGTERM');
  } catch {
    server.kill('SIGTERM');
  }
  setTimeout(() => process.exit(code), 300);
}
server.on('exit', (code) => {
  if (!done) {
    console.error(`preview server exited early (${code})`);
    process.exit(code || 1);
  }
});

// ---------- a pretend backend

const LIVE = [
  { hex: 'aaa002', flight: 'POLICE1 ', r: 'EC-HEL', t: 'EC35', category: 'A7', alt_baro: 1200, gs: 90, track: 270, lat: 41.36, lon: 2.1 },
  { hex: '344099', flight: 'VLG1075 ', r: 'EC-LLJ', t: 'A320', category: 'A3', alt_baro: 1825, gs: 168, track: 19, lat: 41.22, lon: 2.05 },
  { hex: 'aaa001', flight: 'RYR6TL  ', r: 'EI-DAC', t: 'B738', category: 'A3', alt_baro: 36000, gs: 450, track: 80, lat: 41.37, lon: 1.95 },
  { hex: 'aaa003', flight: '', r: 'EC-ZZZ', category: 'A1', alt_baro: 3500, gs: 105, track: 140, lat: 41.25, lon: 1.93 },
  { hex: 'aaa004', flight: 'QTR146  ', r: 'A7-ALA', t: 'A359', category: 'A5', alt_baro: 38000, gs: 480, track: 255, lat: 41.23, lon: 2.18 },
  { hex: 'aaa005', flight: 'DEP123  ', r: 'EC-DEP', t: 'B738', category: 'A3', alt_baro: 6000, gs: 250, track: 5, lat: 41.39, lon: 2.085 },
  { hex: 'aaa006', flight: 'OLD45   ', r: 'EC-OLD', t: 'AT76', alt_baro: 9000, gs: 230, track: 200, lat: 41.33, lon: 1.9, seen_pos: 45 },
  { hex: 'aaa007', flight: 'TAXI7   ', r: 'EC-TAX', t: 'A21N', category: 'A3', alt_baro: 'ground', gs: 12, track: 70, lat: 41.3, lon: 2.078 },
];
const PARKED = { hex: '3420cc', flight: 'IBE04FR', r: 'EC-IZR', t: 'A320', category: 'A3', alt_baro: 'ground', track: 154.7 };

function pointBody() {
  const now = Date.now();
  return {
    now,
    msg: 'No error',
    total: LIVE.length + 1,
    ac: [
      ...LIVE.map((row) => ({ seen_pos: 2.5, ...row })),
      { ...PARKED, lastPosition: { lat: 41.2898, lon: 2.0692, seen_pos: 14_400 }, parked_since: now - 4 * 3_600_000 },
    ],
  };
}

function historyBody(hex) {
  const now = Date.now();
  const min = 60_000;
  if (hex === '344099') {
    const t0 = now - 50 * min;
    const leg = [[0, 0, 8], [2, 0, 30], [3, 1800, 160], [8, 12000, 290], [15, 30000, 420], [22, 36000, 450], [34, 36000, 452], [40, 21000, 380], [45, 9000, 250], [49, 1825, 168]];
    return {
      icao: hex,
      stays: [{ started_ms: t0 - 300 * min, ended_ms: t0, last_seen_ms: t0, lat: 40.49, lon: -3.57, ground: true, callsign: 'VLG1074' }],
      segments: [{ started_ms: t0, ended_ms: null, open: true, points: leg.map(([m, alt, gs]) => [t0 + m * min, 40.49 + (m / 49) * 0.73, -3.57 + (m / 49) * 5.62, alt, gs, 70]) }],
    };
  }
  if (hex === '3420cc') {
    const t0 = now - 5 * 60 * min;
    const leg = [[0, 0, 20], [1, 2000, 160], [20, 34000, 440], [45, 3000, 180], [50, 0, 90]];
    return {
      icao: hex,
      stays: [{ started_ms: now - 4 * 60 * min, ended_ms: null, last_seen_ms: now - 4 * 60 * min, lat: 41.2898, lon: 2.0692, ground: true, callsign: 'IBE04FR' }],
      segments: [{ started_ms: t0, ended_ms: t0 + 50 * min, open: false, points: leg.map(([m, alt, gs]) => [t0 + m * min, 40.49 + (m / 50) * 0.8, -3.57 + (m / 50) * 5.64, alt, gs, 70]) }],
    };
  }
  return null;
}

const calls = [];
let failPoint = false;

function answer(url) {
  const path = url.pathname;
  const json = (status, body) => ({ status, contentType: 'application/json', headers: { 'access-control-allow-origin': '*', 'cache-control': 'no-store' }, body: JSON.stringify(body) });
  const now = Date.now();
  let m;
  if (path.startsWith('/v2/point/')) return failPoint ? json(500, { error: 'boom' }) : json(200, pointBody());
  if (path === '/v1/aircraft') {
    return json(200, { now_ms: now, count: 2, aircraft: [
      { icao: 'bbb001', callsign: 'WIDE1', reg: 'D-AAAA', type: 'A320', lat: 48, lon: 9, alt_ft: 35000, ground: false, gs_kt: 430, track: 90, fix_ms: now - 20_000, state: 'moving' },
      { icao: 'bbb002', callsign: 'WIDE2', reg: 'F-BBBB', type: 'B77W', lat: 45, lon: 3, alt_ft: 39000, ground: false, gs_kt: 480, track: 200, fix_ms: now - 40_000, state: 'moving' },
    ] });
  }
  if ((m = path.match(/^\/v1\/aircraft\/([0-9a-f]{6})\/history$/))) {
    const body = historyBody(m[1]);
    return body ? json(200, body) : json(404, { error: 'not found' });
  }
  if (path === '/v1/search') {
    if (url.origin === OLD_API) return json(404, { error: 'not found' });
    const q = (url.searchParams.get('q') || '').toUpperCase();
    const results = [];
    if ('IBE04FR'.includes(q) || q === '3420CC') {
      results.push({ icao: '3420cc', callsign: 'IBE04FR', reg: 'EC-IZR', type: 'A320', category: 'A3', state: 'parked', lat: 41.2898, lon: 2.0692, alt_ft: null, ground: true, gs_kt: null, track: 154.7, fix_ms: now - 14_400_000, age_s: 14_400, parked_since_ms: now - 14_400_000, match: 'prefix', field: 'callsign' });
    }
    return json(200, { now_ms: now, q, tried: [q], airlines: [], total: results.length, results });
  }
  if ((m = path.match(/^\/v2\/(callsign|reg|hex)\/(.+)$/))) {
    const want = decodeURIComponent(m[2]).toUpperCase();
    const key = m[1] === 'callsign' ? 'flight' : m[1] === 'reg' ? 'r' : 'hex';
    const ac = LIVE.filter((row) => String(row[key] || '').trim().toUpperCase() === want).map((row) => ({ seen_pos: 2.5, ...row }));
    return json(200, { now, msg: 'No error', total: ac.length, ac });
  }
  return json(404, { error: 'not found' });
}

const blankStyle = (background) => JSON.stringify({ version: 8, glyphs: 'https://tiles.openfreemap.org/fonts/{fontstack}/{range}.pbf', sources: {}, layers: [{ id: 'bg', type: 'background', paint: { 'background-color': background } }] });

const steps = [];
function ok(name, detail = '') {
  steps.push(name);
  console.log(`ok  ${name}${detail ? `  (${detail})` : ''}`);
}
function must(cond, message) {
  if (!cond) throw new Error(message);
}

try {
  await waitForServer(base);
  const browser = await launch();
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  const outside = [];
  await context.route('**/*', (route) => {
    const url = new URL(route.request().url());
    if (url.origin === base) return route.continue();
    if (url.origin === OLD_API || url.origin === NEW_API) {
      calls.push({ at: Date.now(), origin: url.origin, path: url.pathname + url.search });
      return route.fulfill(answer(url));
    }
    if (url.href === 'https://tiles.openfreemap.org/styles/dark') return route.fulfill({ contentType: 'application/json', headers: { 'access-control-allow-origin': '*' }, body: blankStyle('#0b1016') });
    if (url.href === 'https://tiles.openfreemap.org/styles/positron') return route.fulfill({ contentType: 'application/json', headers: { 'access-control-allow-origin': '*' }, body: blankStyle('#e9edf0') });
    if (url.hostname === 'tiles.openfreemap.org' || url.hostname === 'tiles.maps.eox.at') return route.abort();
    outside.push(url.href);
    return route.abort();
  });
  const errors = [];
  const open = async (path, viewport) => {
    const page = await context.newPage();
    if (viewport) await page.setViewportSize(viewport);
    page.on('pageerror', (error) => errors.push(String(error)));
    await page.goto(base + path, { waitUntil: 'domcontentloaded', timeout: 60_000 });
    await page.waitForFunction(() => window.__skytrace && window.__skytrace.ready === true, null, { timeout: 45_000 });
    return page;
  };
  const pointCalls = () => calls.filter((c) => c.path.startsWith('/v2/point/'));
  const shot = async (page, name) => {
    mkdirSync(shots, { recursive: true });
    const png = await page.screenshot({ type: 'png' });
    writeFileSync(join(shots, `${name}.png`), png);
    return png;
  };
  const clickPlane = async (page, hex) => {
    const point = await page.evaluate((h) => window.__samplePlane(h), hex);
    must(point, `aircraft ${hex} is not drawn where it can be clicked`);
    await page.mouse.click(point.x, point.y);
    return point;
  };
  const panelText = async (page) => (await page.textContent('#panel')) || '';

  // --- 1. Live map on a backend without /v1/search
  const page = await open(`/?api=${encodeURIComponent(OLD_API)}#11.00/41.3000/2.0800`);
  await page.waitForFunction(() => window.__skytrace.count >= 9, null, { timeout: 15_000 });
  const first = pointCalls()[0];
  must(first && /^\/v2\/point\/41\.30\/2\.08\/\d+$/.test(first.path), `first request was ${first?.path}`);
  must(await page.evaluate(() => window.__skytrace.api) === OLD_API, '?api= was not used');
  ok('map loads and asks the backend for the view', first.path);

  const sample = await page.evaluate(() => window.__samplePlane('aaa002'));
  const world = await shot(page, 'map');
  const icon = iconAt(world, sample.x, sample.y);
  must(icon.ok, `no aircraft drawn at ${Math.round(sample.x)},${Math.round(sample.y)} (peak ${icon.peak}, background ${icon.bg})`);
  ok('aircraft are drawn on the map', `peak ${icon.peak} over ${icon.bg}`);

  // --- 2. Select a flying aircraft: details, track, profile, link
  await clickPlane(page, '344099');
  await page.waitForSelector('#v-aircraft:not([hidden])', { timeout: 5000 });
  await page.waitForSelector('#p-profile svg.plot', { timeout: 10_000 });
  let text = await panelText(page);
  for (const want of ['VLG1075', 'EC-LLJ', 'A320', '1,825 ft', '168 kt', '019°', 'Took off', 'Time flying', '47 min', 'Vertical rate']) {
    must(text.includes(want), `aircraft panel lacks "${want}": ${text.slice(0, 400)}`);
  }
  must((await page.locator('#p-profile svg.plot').count()) === 2, 'expected an altitude chart and a speed chart');
  const trail = await page.evaluate(async () => (await window.__map.getSource('trail').getData()).features.length);
  must(trail >= 5, `trail has ${trail} lines`);
  must(page.url().endsWith('/ac/344099'), `link is ${page.url()}`);
  await page.focus('#p-profile .plots');
  await page.keyboard.press('Home');
  must(((await page.textContent('#p-profile .readout')) || '').includes('On ground'), 'chart cursor did not move to the take-off');
  // The track is read again once a minute. That must not take the chart away from someone reading it.
  await page.evaluate(() => (document.querySelector('#p-profile details').open = true));
  const firstChart = await page.evaluateHandle(() => document.querySelector('#p-profile .plots'));
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await page.waitForFunction((old) => document.querySelector('#p-profile .plots') !== old, firstChart, { timeout: 10_000 });
  const reading = await page.evaluate(() => ({
    focus: document.activeElement?.className,
    table: document.querySelector('#p-profile details').open,
    cursor: !document.querySelector('#p-profile .cursor').hasAttribute('hidden'),
    readout: document.querySelector('#p-profile .readout').textContent,
  }));
  must(reading.focus === 'plots' && reading.table && reading.cursor && reading.readout.includes('On ground'), `a track refresh lost the chart's focus, cursor or table: ${JSON.stringify(reading)}`);
  await shot(page, 'aircraft');
  ok('selecting an aircraft shows details, take-off time, track and profile', `${trail} track lines`);

  // --- 3. Parked aircraft
  await clickPlane(page, '3420cc');
  await page.waitForFunction(() => (document.querySelector('#p-facts')?.textContent || '').includes('Landed'), null, { timeout: 10_000 });
  text = await panelText(page);
  for (const want of ['IBE04FR', 'Parked', 'Parked since', '4 h 0 min', 'On ground', 'Last flight']) must(text.includes(want), `parked panel lacks "${want}": ${text.slice(0, 400)}`);
  ok('a parked aircraft says since when and shows its last flight');

  // --- 4. Keyboard: Escape closes, / focuses search, arrows and Enter pick an airport
  await page.keyboard.press('Escape');
  await page.waitForSelector('#panel', { state: 'hidden' });
  await page.keyboard.press('/');
  must(await page.evaluate(() => document.activeElement?.id === 'q'), '/ did not focus the search box');
  await page.keyboard.type('bcn');
  await page.waitForSelector('#hits [role="option"]');
  await page.keyboard.press('ArrowDown');
  must(await page.getAttribute('#q', 'aria-activedescendant'), 'no active option after ArrowDown');
  await page.keyboard.press('Enter');
  await page.waitForSelector('#v-airport:not([hidden])');
  text = await panelText(page);
  for (const want of ['Barcelona', 'BCN / LEBL', 'Likely arriving', 'VLG1075', 'Likely departing', 'DEP123', 'On the ground', 'TAXI7', 'IBE04FR', 'METAR']) {
    must(text.includes(want), `airport panel lacks "${want}": ${text.slice(0, 600)}`);
  }
  must(page.url().includes('/apt/LEBL'), `airport link is ${page.url()}`);
  await page.waitForFunction(() => (document.querySelector('#ap-note')?.textContent || '').startsWith('Arriving and departing are read'), null, { timeout: 10_000 });
  must(pointCalls().some((c) => Number(c.path.split('/').pop()) >= 40), 'the airport did not widen the request to cover its approaches');
  await shot(page, 'airport');
  ok('search by keyboard opens an airport with arriving, departing and ground lists');

  // --- 5. Aircraft search falls back to exact lookups when /v1/search is missing
  await page.fill('#q', 'vlg1075');
  await page.waitForFunction(() => [...document.querySelectorAll('#hits [role="option"] b')].some((b) => b.textContent === 'VLG1075'), null, { timeout: 10_000 });
  must(calls.some((c) => c.path.startsWith('/v1/search')) && calls.some((c) => c.path === '/v2/callsign/VLG1075'), 'fallback lookups were not made');
  await page.click('#hits [role="option"]');
  await page.waitForFunction(() => document.querySelector('#p-title')?.textContent === 'VLG1075');
  const searchCalls = calls.filter((c) => c.path.startsWith('/v1/search')).length;
  await page.fill('#q', 'ryr6tl');
  await page.waitForFunction(() => [...document.querySelectorAll('#hits [role="option"] b')].some((b) => b.textContent === 'RYR6TL'), null, { timeout: 10_000 });
  must(calls.filter((c) => c.path.startsWith('/v1/search')).length === searchCalls, '/v1/search was asked again after its 404');
  await page.keyboard.press('Escape');
  await page.keyboard.press('Escape');
  ok('aircraft search falls back to /v2 lookups after a 404, and remembers it');

  // --- 6. Filters
  await page.click('#close');
  await page.evaluate(() => window.__map.jumpTo({ center: [2.08, 41.3], zoom: 11 }));
  await page.waitForFunction(() => window.__skytrace.count >= 9, null, { timeout: 10_000 });
  await page.click('#b-filter');
  await page.getByText('Helicopters', { exact: true }).click();
  await page.waitForFunction(() => window.__skytrace.count === 1, null, { timeout: 5000 });
  must(await page.isVisible('#filter-dot'), 'no mark that a filter is on');
  await page.click('#f-reset');
  await page.waitForFunction(() => window.__skytrace.count >= 9, null, { timeout: 5000 });
  await page.getByText('Above 30,000 ft', { exact: true }).click();
  await page.waitForFunction(() => window.__skytrace.count === 2, null, { timeout: 5000 });
  await page.click('#f-reset');
  await page.uncheck('#f-parked');
  await page.waitForFunction(() => window.__skytrace.count === 8, null, { timeout: 5000 });
  await page.click('#f-reset');
  await page.click('#b-filter');
  ok('filters by kind, altitude band and parked');

  // --- 7. List of aircraft in view, for people without a pointer
  await page.click('#b-list');
  await page.waitForFunction(() => document.querySelectorAll('#l-rows button').length === 8, null, { timeout: 5000 });
  await page.click('#l-rows button[data-hex="aaa005"]');
  await page.waitForFunction(() => document.querySelector('#p-title')?.textContent === 'DEP123');
  await page.click('#close');
  ok('aircraft in view are listed and selectable');

  // --- 8. Style switch keeps the aircraft
  await page.click('#b-map');
  must((await page.locator('#legend li').count()) >= 10, 'legend is missing');
  await page.getByText('Light', { exact: true }).click();
  await page.waitForFunction(() => document.documentElement.dataset.map === 'light' && !!window.__map.getLayer('planes') && !!window.__map.getSource('airports'), null, { timeout: 10_000 });
  await page.waitForFunction(() => window.__skytrace.count >= 9, null, { timeout: 10_000 });
  must(((await page.textContent('#map-credit')) || '').includes('OpenFreeMap'), 'map credit missing');
  await shot(page, 'light');
  await page.getByText('Satellite', { exact: true }).click();
  await page.waitForFunction(() => (document.querySelector('#map-credit')?.textContent || '').includes('EOX IT Services GmbH') && !!window.__map.getLayer('planes'), null, { timeout: 10_000 });
  await page.getByText('Dark', { exact: true }).click();
  await page.waitForFunction(() => !!window.__map.getLayer('planes'), null, { timeout: 10_000 });
  await page.click('#b-map');
  ok('dark, light and satellite styles switch and keep the aircraft and credits');

  // --- 9. Polling: about every 5 s, paused when hidden, backing off on errors
  const gaps = (list) => list.slice(1).map((c, i) => c.at - list[i].at);
  const t0 = Date.now();
  await page.waitForTimeout(11_000);
  const steady = pointCalls().filter((c) => c.at >= t0);
  must(steady.length >= 2 && steady.length <= 3, `${steady.length} polls in 11 s`);
  must(gaps(steady).every((g) => g > 4500 && g < 6500), `poll gaps ${gaps(steady)}`);
  await page.evaluate(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => true });
    document.dispatchEvent(new Event('visibilitychange'));
  });
  const hiddenAt = Date.now();
  await page.waitForTimeout(7000);
  const whileHidden = pointCalls().filter((c) => c.at > hiddenAt + 200).length;
  must(whileHidden === 0, `${whileHidden} polls while the tab was hidden`);
  await page.evaluate(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => false });
    document.dispatchEvent(new Event('visibilitychange'));
  });
  await page.waitForFunction((n) => window.__skytrace.polls > n, await page.evaluate(() => window.__skytrace.polls), { timeout: 5000 });
  const failFrom = Date.now();
  failPoint = true;
  await page.waitForFunction(() => (document.querySelector('#stat')?.textContent || '').includes('Server answered 500'), null, { timeout: 10_000 });
  await page.waitForTimeout(12_000);
  const failed = pointCalls().filter((c) => c.at >= failFrom);
  const failGaps = gaps(failed);
  must(failed.length >= 3 && failed.length <= 4, `${failed.length} attempts in the first seconds of errors`);
  must(failGaps[0] > 2500 && failGaps.every((g, i) => i === 0 || g > failGaps[i - 1] * 1.5), `error gaps did not grow: ${failGaps}`);
  failPoint = false;
  await page.waitForFunction(() => (document.querySelector('#stat')?.textContent || '').includes('aircraft in view'), null, { timeout: 30_000 });
  ok('polls every 5 s, stops while hidden, backs off on errors and recovers', `steady gaps ${gaps(steady)} ms, error gaps ${failGaps} ms`);

  // --- 10. Moving the map asks for the new place, once it settles
  const before = pointCalls().length;
  await page.evaluate(() => window.__map.jumpTo({ center: [-3.56, 40.47], zoom: 10 }));
  await page.waitForFunction(() => location.hash.startsWith('#10.00/40.47'), null, { timeout: 5000 });
  await page.waitForTimeout(2500);
  const moved = pointCalls().slice(before);
  const there = moved.filter((c) => c.path.startsWith('/v2/point/40.47/-3.56/'));
  must(there.length === 1 && moved.length <= 2, `after the move: ${moved.map((c) => c.path)}`);
  await page.close();
  ok('a new view is fetched once after the map settles', there[0].path);

  // --- 11. A shared link reopens the aircraft; a wide view asks for a box
  const linked = await open(`/?api=${encodeURIComponent(OLD_API)}#11.00/41.3000/2.0800/ac/344099`);
  await linked.waitForFunction(() => document.querySelector('#p-title')?.textContent === 'VLG1075', null, { timeout: 15_000 });
  await linked.waitForSelector('#p-profile svg.plot', { timeout: 10_000 });
  await linked.close();
  const wide = await open(`/?api=${encodeURIComponent(OLD_API)}#3.50/47.0000/8.0000`);
  await wide.waitForFunction(() => window.__skytrace.count === 2, null, { timeout: 15_000 });
  must(calls.some((c) => c.path.startsWith('/v1/aircraft?bbox=')), 'a wide view did not ask for a bbox');
  await wide.close();
  ok('deep links reopen an aircraft, and a wide view uses /v1/aircraft?bbox=');

  // --- 12. Phone: bottom sheet, and search on a backend with /v1/search finds a parked aircraft
  const phone = await open(`/?api=${encodeURIComponent(NEW_API)}#11.00/41.3000/2.0800`, { width: 390, height: 800 });
  await phone.waitForFunction(() => window.__skytrace.count >= 5, null, { timeout: 15_000 });
  await phone.fill('#q', 'ibe04');
  await phone.waitForFunction(() => [...document.querySelectorAll('#hits [role="option"]')].some((li) => li.textContent.includes('IBE04FR') && li.textContent.includes('parked')), null, { timeout: 10_000 });
  await phone.click('#hits [role="option"]');
  await phone.waitForFunction(() => (document.querySelector('#p-facts')?.textContent || '').includes('Parked since'), null, { timeout: 10_000 });
  // The sheet rises 6px over 0.18 s when it opens: measure it once it has settled.
  await phone.evaluate(() => Promise.all(document.querySelector('#panel').getAnimations().map((a) => a.finished)));
  const sheet = await phone.evaluate(() => {
    const r = document.querySelector('#panel').getBoundingClientRect();
    const foot = document.querySelector('#credits').getBoundingClientRect();
    return { left: r.left, width: r.width, top: r.top, gap: Math.abs(r.bottom - foot.top), overflow: document.documentElement.scrollWidth - innerWidth };
  });
  must(sheet.left === 0 && sheet.width === 390 && sheet.top > 350 && sheet.gap < 2, `panel is not a bottom sheet: ${JSON.stringify(sheet)}`);
  must(sheet.overflow <= 0, `page scrolls sideways by ${sheet.overflow}px`);
  await phone.click('#grip');
  must(await phone.evaluate(() => document.querySelector('#panel').getBoundingClientRect().height > 500), 'the sheet did not grow');
  await shot(phone, 'phone');
  await phone.close();
  ok('on a phone the panel is a bottom sheet; /v1/search finds a parked aircraft', JSON.stringify(sheet));

  // --- 13. Installable: manifest, and a service worker that keeps the shell and nothing from the API
  const pwa = await open(`/?api=${encodeURIComponent(OLD_API)}#11.00/41.3000/2.0800`);
  await pwa.waitForFunction(() => window.__skytrace.polls >= 1, null, { timeout: 15_000 });
  await pwa.waitForFunction(async () => !!(await navigator.serviceWorker.getRegistration())?.active, null, { timeout: 15_000 });
  await pwa.waitForFunction(async () => {
    const names = (await caches.keys()).filter((name) => name.startsWith('skytrace-shell-'));
    return names.length === 1 && (await (await caches.open(names[0])).keys()).some((r) => r.url.includes('/assets/'));
  }, null, { timeout: 15_000 });
  const kept = await pwa.evaluate(async () => {
    const out = [];
    for (const name of await caches.keys()) for (const req of await (await caches.open(name)).keys()) out.push(req.url);
    const manifest = await (await fetch(document.querySelector('link[rel=manifest]').href)).json();
    return { urls: out, icons: manifest.icons.length, display: manifest.display };
  });
  must(kept.urls.every((url) => url.startsWith(base)), `cache holds another origin: ${kept.urls.filter((u) => !u.startsWith(base))}`);
  must(!kept.urls.some((url) => /\/v[12]\//.test(url)), 'cache holds API data');
  must(kept.display === 'standalone' && kept.icons >= 3, 'manifest is incomplete');
  await context.setOffline(true);
  await pwa.reload({ waitUntil: 'domcontentloaded' });
  await pwa.waitForSelector('#q', { timeout: 10_000 });
  await context.setOffline(false);
  await pwa.close();
  ok('manifest and service worker: shell kept, no API data, opens offline', `${kept.urls.length} files kept`);

  // --- 14. Reduced motion: aircraft sit on their fix
  const calm = await context.newPage();
  await calm.emulateMedia({ reducedMotion: 'reduce' });
  await calm.goto(`${base}/?api=${encodeURIComponent(OLD_API)}#11.00/41.3000/2.0800`);
  await calm.waitForFunction(() => window.__skytrace?.count >= 9, null, { timeout: 30_000 });
  const a = await calm.evaluate(() => window.__samplePlane('aaa002'));
  await calm.waitForTimeout(3000);
  const b = await calm.evaluate(() => window.__samplePlane('aaa002'));
  must(Math.abs(a.x - b.x) < 0.5 && Math.abs(a.y - b.y) < 0.5, `aircraft moved ${a.x - b.x},${a.y - b.y} under reduced motion`);
  await calm.close();
  const moving = await open(`/?api=${encodeURIComponent(OLD_API)}#11.00/41.3000/2.0800`);
  await moving.waitForFunction(() => window.__skytrace.count >= 9, null, { timeout: 15_000 });
  const c = await moving.evaluate(() => window.__samplePlane('aaa002'));
  await moving.waitForTimeout(3000);
  const d = await moving.evaluate(() => window.__samplePlane('aaa002'));
  must(Math.hypot(d.x - c.x, d.y - c.y) > 3, 'aircraft did not move between polls');
  await moving.close();
  ok('aircraft glide between polls, and hold still under prefers-reduced-motion', `${Math.hypot(d.x - c.x, d.y - c.y).toFixed(1)} px in 3 s`);

  // --- 15. Speed with 10,000 simulated aircraft
  const perf = await open('/?synthetic=10000#1.80/24.0000/12.0000');
  await perf.waitForFunction(() => window.__skytrace.fps > 0, null, { timeout: 15_000 });
  const measured = await perf.evaluate(() => new Promise((resolve) => {
    const start = performance.now();
    let frames = 0;
    function loop(now) {
      frames += 1;
      if (now - start < 5000) requestAnimationFrame(loop);
      else resolve({ fps: frames / ((now - start) / 1000), load: window.__skytrace.firstMapLoadMs, count: window.__skytrace.count });
    }
    requestAnimationFrame(loop);
  }));
  must(measured.count > 3000, `only ${measured.count} simulated aircraft drawn`);
  await shot(perf, 'world');
  await perf.close();
  console.log(`first-load ms: ${Math.round(measured.load)}`);
  console.log(`fps over 5s with ${measured.count} aircraft: ${measured.fps.toFixed(1)} (software GL)`);

  must(!outside.length, `requests left this machine: ${[...new Set(outside)].slice(0, 5)}`);
  must(!errors.length, `page errors:\n${errors.join('\n')}`);
  console.log(`\n${steps.length} checks passed. Screenshots are in ${shots}`);
  await browser.close();
  finish(0);
} catch (error) {
  console.error(error);
  finish(1);
}

function iconAt(png, x, y) {
  const img = decodePng(png);
  const cx = Math.round(x);
  const cy = Math.round(y);
  let peak = 0;
  for (let dy = -8; dy <= 8; dy++) {
    for (let dx = -8; dx <= 8; dx++) {
      if (dx * dx + dy * dy > 64) continue;
      peak = Math.max(peak, lum(img, cx + dx, cy + dy));
    }
  }
  const ring = [];
  for (let i = 0; i < 12; i++) {
    const angle = (i / 12) * Math.PI * 2;
    ring.push(lum(img, Math.round(cx + Math.cos(angle) * 36), Math.round(cy + Math.sin(angle) * 36)));
  }
  ring.sort((p, q) => p - q);
  const bg = ring[Math.floor(ring.length / 2)];
  return { ok: peak > 140 && peak > bg + 40, peak: Math.round(peak), bg: Math.round(bg) };
}

function lum(img, x, y) {
  if (x < 0 || y < 0 || x >= img.width || y >= img.height) return 0;
  const i = (y * img.width + x) * 4;
  return img.rgba[i] * 0.2126 + img.rgba[i + 1] * 0.7152 + img.rgba[i + 2] * 0.0722;
}

function decodePng(buf) {
  let p = 8;
  let width = 0;
  let height = 0;
  let colorType = 0;
  const idat = [];
  while (p + 8 <= buf.length) {
    const len = buf.readUInt32BE(p);
    const type = buf.toString('ascii', p + 4, p + 8);
    const data = buf.subarray(p + 8, p + 8 + len);
    if (type === 'IHDR') {
      width = data.readUInt32BE(0);
      height = data.readUInt32BE(4);
      colorType = data[9];
    } else if (type === 'IDAT') idat.push(data);
    else if (type === 'IEND') break;
    p += 12 + len;
  }
  const bpp = colorType === 6 ? 4 : colorType === 2 ? 3 : 0;
  if (!bpp) throw new Error(`unsupported png color type ${colorType}`);
  const raw = inflateSync(Buffer.concat(idat));
  const stride = width * bpp;
  const rgba = Buffer.alloc(width * height * 4);
  let s = 0;
  let prev = Buffer.alloc(stride);
  for (let y = 0; y < height; y++) {
    const filter = raw[s++];
    const row = Buffer.from(raw.subarray(s, s + stride));
    s += stride;
    for (let i = 0; i < stride; i++) {
      const left = i >= bpp ? row[i - bpp] : 0;
      const up = prev[i];
      const ul = i >= bpp ? prev[i - bpp] : 0;
      if (filter === 1) row[i] = (row[i] + left) & 255;
      else if (filter === 2) row[i] = (row[i] + up) & 255;
      else if (filter === 3) row[i] = (row[i] + ((left + up) >> 1)) & 255;
      else if (filter === 4) {
        const pa = Math.abs(up - ul);
        const pb = Math.abs(left - ul);
        const pc = Math.abs(left + up - 2 * ul);
        const pr = pa <= pb && pa <= pc ? left : pb <= pc ? up : ul;
        row[i] = (row[i] + pr) & 255;
      }
    }
    prev = row;
    for (let x = 0; x < width; x++) {
      const di = (y * width + x) * 4;
      const si = x * bpp;
      rgba[di] = row[si];
      rgba[di + 1] = row[si + 1];
      rgba[di + 2] = row[si + 2];
      rgba[di + 3] = bpp === 4 ? row[si + 3] : 255;
    }
  }
  return { width, height, rgba };
}

async function waitForServer(url) {
  for (let i = 0; i < 80; i++) {
    try {
      const res = await fetch(url);
      if (res.ok) return;
    } catch {
      // preview is still booting
    }
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
  throw new Error('preview server did not start');
}
