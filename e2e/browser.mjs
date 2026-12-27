#!/usr/bin/env node
// The web app and the backend together, with nothing pretended between them: the Worker with
// the `replay` feature serves the built site and the API from one origin in a local workerd,
// a scripted hour is replayed into it, and headless Chromium uses the page.
//
//   node e2e/browser.mjs              build the bundle, replay, drive the browser
//   node e2e/browser.mjs --no-build   use the bundle already in e2e/.out/replay-web
//   node e2e/browser.mjs --tiles      let the map load its real basemap (it is blank otherwise)
//   node e2e/browser.mjs --serve      replay, then keep serving until Ctrl-C, for a look by hand
//
// Screenshots go to SKYTRACE_E2E_SHOTS, or a folder under the system's temporary folder.
// No feed is polled: see README.md here.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { AIRPORTS, MIN, aircraft, flight, park, replies, taxi } from './lib/feed.mjs';
import { Backend } from './lib/workerd.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const args = process.argv.slice(2);
const shots = process.env.SKYTRACE_E2E_SHOTS || path.join(tmpdir(), 'skytrace-e2e-shots');
const { EGLL, EGKK, EGBB, EGSS } = AIRPORTS;

// ---------- the bundle: the replay Worker, this time with the site embedded

if (!args.includes('--no-build')) {
  const out = path.join(here, '.out', 'replay-web');
  rmSync(out, { recursive: true, force: true });
  const done = spawnSync(path.join(here, 'node_modules', '.bin', 'wrangler'), ['deploy', '--dry-run', '--outdir', out, '--config', 'wrangler.replay.toml'], {
    cwd: here,
    stdio: 'inherit',
    env: { ...process.env, WRANGLER_SEND_METRICS: 'false', SKYTRACE_WEB: '1' },
  });
  if (done.status !== 0) process.exit(done.status ?? 1);
}

// ---------- the scripted traffic
//
// The last scripted minute is the present, so the page's clock and the backend's agree, and the
// browser is driven while ticks go on every few seconds.
//
//   4ca6fb RYR922   Heathrow to Birmingham, parks, then flies back as RYR923 and is in the air
//   400a01 BAW12    leaves Heathrow for the North Sea, in the air
//   3c6444 DLH4TA   inbound to Gatwick, squawks 7700, in the air
//   406b2c EZY81RP  Gatwick to Stansted, parks there and switches off
//   39856a AFR1680  inbound to Heathrow from the south, descending
//   4d2228 parked at Heathrow all along
//   400773 BAW117   on its way to Kennedy, last heard at minute 40, 438 km west of Kerry: estimated

const RYR = '4ca6fb';
const BAW = '400a01';
const DLH = '3c6444';
const EZY = '406b2c';
const AFR = '39856a';
const PARKED = '4d2228';
const OCEAN = '400773';
const KJFK = [40.6394, -73.7793];
const END = 70;
const STAND = [51.472, -0.45];

const fleet = [
  aircraft({ hex: RYR, callsign: 'RYR922', reg: 'EI-DYX', type: 'B738', phases: [[0, 3, taxi(EGLL, 0)], [4, 24, flight(EGLL, EGBB, 4, 24, 14000)], [25, 27, taxi(EGBB, 24)], [28, 45, park([EGBB[0], EGBB[1] + 0.0198])]] }),
  aircraft({ hex: RYR, callsign: 'RYR923', reg: 'EI-DYX', type: 'B738', phases: [[46, 48, taxi([EGBB[0], EGBB[1] + 0.0198], 46)], [49, 200, flight(EGBB, EGLL, 49, 84, 16000)]] }),
  aircraft({ hex: BAW, callsign: 'BAW12', reg: 'G-OLDB', type: 'A320', phases: [[1, 4, park(STAND)], [5, 7, taxi(STAND, 4)], [8, 200, flight(EGLL, [54.2, 4.0], 8, 110, 30000)]] }),
  aircraft({ hex: DLH, callsign: 'DLH4TA', reg: 'D-AIZC', type: 'A320', phases: [[30, 200, flight([50.6, 3.9], EGKK, 20, 86, 12000)]], squawks: [[55, 200, '7700']] }),
  aircraft({ hex: EZY, callsign: 'EZY81RP', reg: 'G-EZTD', type: 'A319', phases: [[6, 8, taxi(EGKK, 6)], [9, 30, flight(EGKK, EGSS, 9, 30, 9000)], [31, 33, taxi(EGSS, 30)], [34, 42, park([EGSS[0], EGSS[1] + 0.0198])]] }),
  aircraft({ hex: AFR, callsign: 'AFR1680', reg: 'F-GKXS', type: 'A320', phases: [[40, 200, flight([49.6, 1.6], EGLL, 30, 80, 11000)]] }),
  aircraft({ hex: OCEAN, callsign: 'BAW117', reg: 'G-VIIV', type: 'B772', category: 'A5', phases: [[0, 40, flight(EGLL, KJFK, -37, 383, 38000)]] }),
  aircraft({ hex: PARKED, callsign: 'EIN158', reg: 'EI-DVM', type: 'A320', phases: [[0, 200, park([51.4705, -0.4835])]] }),
];

/** The fleet at minute `m`, which need not be whole: the phase is that of the minute begun. */
const statesAt = (m) => fleet.map((a) => (a.at(Math.floor(m)) ? { ...a.at(Math.floor(m)), ...phaseValue(a, m) } : null)).filter(Boolean);
function phaseValue(a, m) {
  const whole = a.at(Math.floor(m));
  const next = a.at(Math.floor(m) + 1);
  if (!next || m === Math.floor(m)) return {};
  const f = m - Math.floor(m);
  return { pos: [whole.pos[0] + (next.pos[0] - whole.pos[0]) * f, whole.pos[1] + (next.pos[1] - whole.pos[1]) * f] };
}

const dir = mkdtempSync(path.join(tmpdir(), 'skytrace-e2e-web-'));
const T0 = Math.floor(Date.now() / MIN) * MIN - END * MIN;
const backend = new Backend({ bundle: 'replay-web', dir, vars: { SKYTRACE_REPLAY: '1', SKYTRACE_REPLAY_START_MS: String(T0 - 5000), PERMITTED_FEEDS: 'adsb.fi,opensky' } });

let ticker = null;
let tickError = null;
async function stop(code) {
  clearInterval(ticker);
  await backend.stop();
  rmSync(dir, { recursive: true, force: true });
  process.exit(code);
}

await backend.start();
for (let m = 0; m <= END; m++) {
  const nowMs = T0 + m * MIN + 1000;
  await backend.tick(nowMs, replies(statesAt(m), nowMs));
}
// From here the traffic moves in real time: one tick every five seconds at the present.
let ticking = false;
const tickNow = async () => {
  if (ticking) return;
  ticking = true;
  try {
    const nowMs = Math.max(Date.now(), T0 + END * MIN + 2000);
    await backend.tick(nowMs, replies(statesAt((nowMs - T0) / MIN), nowMs));
  } catch (error) {
    tickError = error;
  } finally {
    ticking = false;
  }
};
await tickNow();
ticker = setInterval(tickNow, 5000);
console.log(`replayed ${END + 1} minutes into ${backend.base}`);

if (args.includes('--serve')) {
  console.log(`serving ${backend.base}/#9.00/51.5000/-0.6000  (Ctrl-C stops it)`);
  process.on('SIGINT', () => void stop(0));
  await new Promise(() => {});
}

// ---------- the browser

const { launch } = await import('../scripts/chromium.mjs');
const blankStyle = (background) => JSON.stringify({ version: 8, glyphs: 'https://tiles.openfreemap.org/fonts/{fontstack}/{range}.pbf', sources: {}, layers: [{ id: 'bg', type: 'background', paint: { 'background-color': background } }] });
const realTiles = args.includes('--tiles');
const DESK = { width: 1440, height: 900 };
const PHONE = { width: 390, height: 844 };
const VIEW = '#9.00/51.5000/-0.6000';

const failures = [];
const calls = [];
const outside = [];
const pageErrors = [];
let passed = 0;
let lastPage = null;
let shot = async () => undefined;

async function step(name, body) {
  try {
    const detail = await body();
    passed += 1;
    console.log(`ok    ${name}${detail ? `  (${detail})` : ''}`);
  } catch (error) {
    failures.push(name);
    if (lastPage && !lastPage.isClosed()) await shot(lastPage, `failed-${failures.length}`).catch(() => undefined);
    console.log(`FAIL  ${name}\n      ${String(error.message || error).split('\n').join('\n      ')}`);
  }
}
// The page sets some labels in capitals with CSS, so text is compared without regard to case.
const has = (text, wants, where) => {
  for (const want of wants) assert.ok(text.toLowerCase().includes(want.toLowerCase()), `${where} lacks "${want}": ${text.replace(/\s+/g, ' ').slice(0, 900)}`);
};
const lacks = (text, bad, where) => {
  for (const b of bad) assert.ok(!text.includes(b), `${where} says "${b}": ${text.replace(/\s+/g, ' ').slice(0, 900)}`);
};

const browser = await launch();
try {
  const newContext = async (viewport, phone) => {
    const context = await browser.newContext({ viewport, deviceScaleFactor: phone ? 2 : 1, isMobile: phone, hasTouch: phone });
    await context.route('**/*', (route) => {
      const url = new URL(route.request().url());
      if (url.origin === backend.base) return route.continue();
      const tiles = url.hostname === 'tiles.openfreemap.org' || url.hostname === 'tiles.maps.eox.at';
      if (tiles && realTiles) return route.continue();
      if (url.href === 'https://tiles.openfreemap.org/styles/dark') return route.fulfill({ contentType: 'application/json', headers: { 'access-control-allow-origin': '*' }, body: blankStyle('#0b1016') });
      if (!tiles) outside.push(url.href);
      return route.abort();
    });
    context.on('response', (res) => {
      const url = new URL(res.url());
      if (url.origin === backend.base && /^\/(v1|v2|health)/.test(url.pathname)) calls.push({ path: url.pathname + url.search, status: res.status() });
    });
    return context;
  };
  const open = async (context, hash) => {
    const page = await context.newPage();
    lastPage = page;
    page.on('pageerror', (error) => pageErrors.push(`${hash}: ${error}`));
    page.on('console', (msg) => {
      if (msg.type() === 'error' && !/net::ERR_FAILED|Failed to load resource/.test(msg.text())) pageErrors.push(`${hash}: console: ${msg.text()}`);
    });
    await page.goto(`${backend.base}/${hash}`, { waitUntil: 'domcontentloaded', timeout: 60_000 });
    await page.waitForFunction(() => window.__skytrace && window.__skytrace.ready === true, null, { timeout: 45_000 });
    return page;
  };
  const panelText = async (page) => (await page.innerText('#panel')) || '';
  shot = async (page, name) => {
    mkdirSync(shots, { recursive: true });
    await page.waitForTimeout(900);
    writeFileSync(path.join(shots, `${name}.png`), await page.screenshot({ type: 'png' }));
  };
  const clickPlane = async (page, hex) => {
    await page.waitForFunction((h) => !!window.__samplePlane(h), hex, { timeout: 15_000 });
    const point = await page.evaluate((h) => window.__samplePlane(h), hex);
    await page.mouse.click(point.x, point.y);
  };
  /** The lines of the track on the map: how many, and how many of them are drawn as a silence. */
  const trail = (page) => page.evaluate(async () => {
    const lines = (await window.__map.getSource('trail').getData()).features;
    return { lines: lines.length, silences: lines.filter((l) => l.properties.gap).length };
  });
  const legsOf = async (hex) => (await backend.get(`/v1/aircraft/${hex}/flights`)).flights;

  for (const [kind, viewport] of [['desk', DESK], ['phone', PHONE]]) {
    const phone = kind === 'phone';
    const context = await newContext(viewport, phone);
    const expand = async (page) => {
      if (phone && (await page.getAttribute('#grip', 'aria-expanded')) !== 'true') await page.click('#grip');
    };
    const ryrLegs = await legsOf(RYR);
    const flown = ryrLegs.find((l) => l.status === 'landed');
    assert.ok(flown, 'the replay left no landed leg of RYR922');

    const page = await open(context, VIEW);
    await step(`${kind}: the page reads the origin that served it, and draws the replayed aircraft`, async () => {
      assert.equal(await page.evaluate(() => window.__skytrace.api), backend.base);
      await page.waitForFunction(() => window.__skytrace.count >= (innerWidth < 720 ? 1 : 4), null, { timeout: 20_000 });
      await shot(page, `${kind}-01-map`);
      return `${await page.evaluate(() => window.__skytrace.count)} aircraft`;
    });

    await step(`${kind}: the emergencies mark opens the list, and the list opens the aircraft`, async () => {
      await page.waitForSelector('#alert:not([hidden])', { timeout: 15_000 });
      assert.equal(await page.textContent('#alert'), '1 emergency');
      await page.click('#alert');
      await page.waitForFunction(() => document.querySelectorAll('#e-rows button').length === 1, null, { timeout: 8000 });
      await expand(page);
      has(await panelText(page), ['Emergencies', 'DLH4TA', 'General emergency', '7700', 'A320'], 'emergencies');
      assert.ok(page.url().endsWith('/alerts'), page.url());
      await shot(page, `${kind}-02-alerts`);
      await page.click(`#e-rows button[data-hex="${DLH}"]`);
      await page.waitForFunction(() => document.querySelector('#p-title')?.textContent === 'DLH4TA', null, { timeout: 8000 });
      await expand(page);
      const text = await panelText(page);
      has(text, ['General emergency · squawk 7700', 'Squawk', '7700', 'Vertical rate', 'D-AIZC', 'A320'], 'aircraft in an emergency');
      await shot(page, `${kind}-03-emergency-aircraft`);
    });

    await step(`${kind}: an aircraft in the air shows its flight and its recent flights`, async () => {
      await page.click('#close');
      await page.evaluate(() => window.__map.jumpTo({ center: [-0.9, 51.9], zoom: 8.5 }));
      if (phone) {
        // On a phone, by the search box: the callsign's flights, then the aircraft flying it.
        await page.fill('#q', 'RYR923');
        await page.waitForSelector('#hits li', { timeout: 8000 });
        await page.keyboard.press('Enter');
        await page.waitForSelector('#c-live:not([hidden])', { timeout: 8000 });
        await page.click('#c-live');
      } else await clickPlane(page, RYR);
      await page.waitForFunction(() => document.querySelector('#p-title')?.textContent === 'RYR923', null, { timeout: 10_000 });
      await page.waitForFunction(() => document.querySelectorAll('#p-legs button').length === 2, null, { timeout: 10_000 });
      await page.waitForSelector('#p-profile svg.plot', { timeout: 10_000 });
      await expand(page);
      const text = await panelText(page);
      has(text, ['RYR923', 'EI-DYX', 'B738', 'From', 'BHX · Birmingham', 'Took off', 'Recent flights', 'BHX → —', 'in the air', 'LHR → BHX', 'RYR922'], 'aircraft with recent flights');
      lacks(text, ['undefined', 'NaN', 'Invalid Date'], 'aircraft with recent flights');
      assert.ok(page.url().endsWith(`/ac/${RYR}`), page.url());
      await shot(page, `${kind}-04-aircraft`);
    });

    await step(`${kind}: a flown leg opens with its track and profile, and replays`, async () => {
      await page.click(`#p-legs button[data-leg="${flown.id}"]`);
      await page.waitForSelector('#g-body:not([hidden])', { timeout: 10_000 });
      await page.waitForSelector('.ghost', { timeout: 8000 });
      await expand(page);
      const text = await panelText(page);
      has(text, ['Landed', 'RYR922', 'EI-DYX', 'LHR', 'BHX', 'Birmingham', 'Took off', 'Replay', 'Flight profile'], 'leg');
      lacks(text, ['undefined', 'NaN', 'Invalid Date'], 'leg');
      assert.ok(page.url().endsWith(`/flight/${flown.id}`), page.url());
      const { lines, silences } = await trail(page);
      assert.ok(lines >= 3, `the leg's track has ${lines} lines`);
      assert.equal(silences, 0, 'the aircraft was heard all the way, and part of its track is drawn as a silence');
      assert.equal(await page.locator('#g-profile svg.plot').count(), 2, 'altitude and speed charts');
      const scrub = () => page.evaluate(() => Number(document.querySelector('#r-scrub').value));
      await page.click('#r-play');
      await page.waitForTimeout(2500);
      const moved = await scrub();
      assert.ok(moved > 20, `after 2.5 s of play the scrubber is at ${moved}`);
      await page.click('#r-play');
      const read = await page.textContent('#r-read');
      assert.ok(/ft/.test(read) && /kt|km\/h|mph/.test(read), `readout: ${read}`);
      await shot(page, `${kind}-05-leg-replay`);
      return `${lines} track lines, scrubber at ${moved}, "${read.replace(/\s+/g, ' ').trim()}"`;
    });

    await step(`${kind}: the flight number lists its flights`, async () => {
      await page.waitForSelector('#g-history:not([hidden])', { timeout: 5000 });
      await page.click('#g-history');
      await page.waitForFunction(() => document.querySelectorAll('#c-rows button').length >= 1, null, { timeout: 8000 });
      await expand(page);
      const text = await panelText(page);
      has(text, ['Flight number', 'RYR922', 'LHR', 'BHX'], 'flight number');
      lacks(text, ['undefined', 'NaN', 'Invalid Date'], 'flight number');
      assert.ok(page.url().endsWith('/cs/RYR922'), page.url());
      await shot(page, `${kind}-06-callsign`);
    });

    await step(`${kind}: statistics, and from them an airport`, async () => {
      await page.click('#b-stats');
      await page.waitForSelector('#s-body .cells', { timeout: 8000 });
      await expand(page);
      const text = await panelText(page);
      has(text, ['Statistics', 'In the air', 'Parked', 'Flights today', 'Emergencies now: 1', '2 of 2 working', 'adsb.fi', 'Busiest airports', 'BHX', 'Birmingham'], 'statistics');
      lacks(text, ['undefined', 'NaN', 'Invalid Date'], 'statistics');
      assert.ok(page.url().endsWith('/stats'), page.url());
      await shot(page, `${kind}-07-stats`);
    });

    await step(`${kind}: the airport board has arrivals, departures and the ground`, async () => {
      await page.click('#s-body button[data-key="EGBB"]');
      await page.waitForSelector('#ap-tabs:not([hidden])', { timeout: 10_000 });
      await expand(page);
      let text = await panelText(page);
      has(text, ['Birmingham', 'Arrivals 1', 'Departures 1', 'Ground 0', 'RYR922', 'from LHR · London'], 'arrivals');
      lacks(text, ['undefined', 'NaN', 'Invalid Date'], 'arrivals');
      await shot(page, `${kind}-08-board-arrivals`);
      await page.locator('#ap-tabs label', { hasText: 'Departures' }).click();
      await page.waitForFunction(() => (document.querySelector('#ap-board')?.textContent || '').includes('RYR923'), null, { timeout: 5000 });
      has(await panelText(page), ['RYR923', 'in the air'], 'departures');
      await shot(page, `${kind}-09-board-departures`);

      // Heathrow by the search box: two left, one is coming, one stands.
      await page.fill('#q', 'EGLL');
      await page.waitForSelector('#hits li', { timeout: 8000 });
      await page.keyboard.press('Enter');
      await page.waitForFunction(() => (document.querySelector('#panel')?.textContent || '').includes('Heathrow'), null, { timeout: 8000 });
      await page.waitForSelector('#ap-tabs:not([hidden])', { timeout: 10_000 });
      await expand(page);
      await page.locator('#ap-tabs label', { hasText: 'Arrivals' }).click();
      await page.waitForFunction(() => (document.querySelector('#ap-board')?.textContent || '').includes('AFR1680'), null, { timeout: 20_000 }).catch(() => undefined);
      text = await panelText(page);
      // The backend expects AFR1680 here from its published route, so it is listed once, as expected, and not again
      // under "Likely on approach", which the page reads from position alone.
      has(text, ['Heathrow', 'Arrivals 0', 'Departures 2', 'Ground 1', 'Expected', 'published route', 'AFR1680'], 'Heathrow arrivals');
      lacks(text, ['Likely on approach'], 'Heathrow arrivals');
      await shot(page, `${kind}-10-heathrow-approach`);
      await page.locator('#ap-tabs label', { hasText: 'Departures' }).click();
      await page.waitForFunction(() => (document.querySelector('#ap-board')?.textContent || '').includes('BAW12'), null, { timeout: 5000 });
      text = await panelText(page);
      has(text, ['BAW12', 'RYR922', 'to BHX · Birmingham', 'in the air'], 'Heathrow departures');
      lacks(text, ['undefined', 'NaN', 'Invalid Date'], 'Heathrow departures');
      await page.locator('#ap-tabs label', { hasText: 'Ground' }).click();
      await page.waitForFunction(() => (document.querySelector('#ap-board')?.textContent || '').includes('EIN158'), null, { timeout: 5000 });
      text = await panelText(page);
      has(text, ['EIN158', 'parked'], 'Heathrow ground');
      lacks(text, ['undefined', 'NaN', 'Invalid Date'], 'Heathrow ground');
      await shot(page, `${kind}-11-heathrow-ground`);
    });
    await page.close();

    // Each link opened cold, as someone who was sent it would.
    const links = [
      ['ac', `${VIEW}/ac/${RYR}`, ['RYR923', 'EI-DYX', 'Recent flights', 'LHR → BHX']],
      ['parked', `#9.00/51.8800/0.2400/ac/${EZY}`, ['EZY81RP', 'G-EZTD', 'Parked since', 'LGW', 'STN', 'Recent flights']],
      ['flight', `${VIEW}/flight/${flown.id}`, ['RYR922', 'Landed', 'Replay', 'Flight profile']],
      ['apt', `${VIEW}/apt/EGBB`, ['Birmingham', 'Arrivals 1', 'Departures 1', 'RYR922']],
      ['apt-iata', `${VIEW}/apt/LGW`, ['Gatwick', 'Arrivals 0', 'Departures 1'], '/apt/EGKK'],
      ['cs', `${VIEW}/cs/EZY81RP`, ['Flight number', 'EZY81RP', 'LGW', 'STN']],
      ['stats', `${VIEW}/stats`, ['Statistics', 'Flights today', 'Busiest airports']],
      ['alerts', `${VIEW}/alerts`, ['Emergencies', 'DLH4TA', '7700']],
    ];
    for (const [name, hash, wants, becomes] of links) {
      await step(`${kind}: link ${hash}`, async () => {
        const linked = await open(context, hash);
        try {
          await linked.waitForSelector('#panel:not([hidden])', { timeout: 10_000 });
          await expand(linked);
          await linked.waitForFunction((w) => w.every((x) => (document.querySelector('#panel')?.innerText || '').includes(x)), wants, { timeout: 12_000 }).catch(() => undefined);
          const text = await panelText(linked);
          has(text, wants, `link ${name}`);
          lacks(text, ['undefined', 'NaN', 'Invalid Date'], `link ${name}`);
          // Every scripted aircraft is heard once a minute while it flies: no part of a track is a silence.
          if (name === 'ac' || name === 'parked' || name === 'flight') {
            await linked.waitForFunction(async () => ((await window.__map.getSource('trail')?.getData())?.features.length ?? 0) > 0, null, { timeout: 10_000 });
            assert.equal((await trail(linked)).silences, 0, 'part of a track that was heard all along is drawn as a silence');
          }
          assert.ok(linked.url().endsWith(becomes ?? hash.replace(/^#[^/]+\/[^/]+\/[^/]+/, '')), `the link became ${linked.url()}`);
          await shot(linked, `${kind}-link-${name}`);
        } finally {
          await linked.close();
        }
      });
    }
    await step(`${kind}: an estimated aircraft is joined to where it was last heard by a dashed line, and is not counted as in view`, async () => {
      const [row] = (await backend.get(`/v2/hex/${OCEAN}`)).estimated;
      assert.ok(row, 'the backend does not estimate BAW117');
      // West of Ireland, with the last fix and the estimate both on the screen and nothing else.
      const sea = await open(context, `#6.00/${((row.lat + row.last.lat) / 2).toFixed(4)}/${((row.lon + row.last.lon) / 2).toFixed(4)}/ac/${OCEAN}`);
      try {
        await sea.waitForFunction(() => document.querySelector('#p-title')?.textContent === 'BAW117', null, { timeout: 12_000 });
        await expand(sea);
        has(await panelText(sea), ['BAW117', 'Estimated', 'G-VIIV'], 'estimated aircraft');
        // The line is in the `tail` source as a silence, and a layer of the map draws it.
        await sea.waitForFunction(async () => ((await window.__map.getSource('tail')?.getData())?.features ?? []).some((f) => f.properties.gap === 1), null, { timeout: 10_000 });
        const drawn = () => sea.evaluate(() => {
          const layers = window.__map.getStyle().layers.filter((l) => l.source === 'tail').map((l) => l.id);
          return { layers, dashed: window.__map.queryRenderedFeatures({ layers }).filter((f) => f.properties.gap === 1).map((f) => f.layer.id) };
        });
        await sea.waitForFunction(() => window.__map.getLayer('tail-gap') && window.__map.queryRenderedFeatures({ layers: ['tail-gap'] }).length > 0, null, { timeout: 10_000 }).catch(() => undefined);
        const { layers, dashed } = await drawn();
        assert.ok(dashed.length > 0, `no layer draws the line to the estimate: ${layers.join(', ')} drew nothing of it`);
        assert.deepEqual([...new Set(dashed)], ['tail-gap']);
        assert.deepEqual((await sea.evaluate(() => window.__map.getPaintProperty('tail-gap', 'line-dasharray'))), [1, 2.5]);
        // Nobody hears it: the status line does not count it among the aircraft in view.
        await sea.waitForFunction(() => /estimated/.test(document.querySelector('#stat')?.textContent ?? ''), null, { timeout: 10_000 }).catch(() => undefined);
        assert.match(await sea.textContent('#stat'), /^0 in view · 1 estimated( · |$)/);
        await shot(sea, `${kind}-12-estimated`);
        return `${dashed.length} dashed line drawn by ${dashed[0]}`;
      } finally {
        await sea.close();
      }
    });
    await context.close();
  }

  await step('every request the page made was answered, and none left the machine', () => {
    // A replay build asks no weather source, as it asks no feed, so the airport panel's weather is its 503.
    const unasked = (c) => c.status === 503 && /^\/v1\/airports\/[A-Z]{4}\/weather$/.test(c.path);
    const bad = calls.filter((c) => c.status !== 200 && c.status !== 304 && !unasked(c));
    assert.deepEqual([...new Set(bad.map((c) => `${c.status} ${c.path}`))], []);
    assert.deepEqual([...new Set(outside)], []);
    assert.deepEqual(pageErrors, []);
    assert.equal(tickError, null);
    return `${calls.length} API calls on ${new Set(calls.map((c) => c.path.replace(/[0-9a-f]{6}(-\d+)?/g, '{id}').replace(/\?.*/, '').replace(/[-\d.]+\/[-\d.]+\/\d+$/, '{lat}/{lon}/{nm}'))).size} routes`;
  });
} finally {
  await browser.close();
}

console.log(`\n${passed} passed, ${failures.length} failed. Screenshots are in ${shots}`);
await stop(failures.length ? 1 : 0);
