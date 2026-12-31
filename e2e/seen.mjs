#!/usr/bin/env node
// What an on-screen check of the live site found wrong on 28 December 2026, seen right: the
// replay Worker serves the built site and the API, a scripted afternoon after two earlier
// days is replayed into it, and headless Chromium looks at each case at 1440x900 and 390x844.
//
//   node e2e/seen.mjs              build the bundle, replay, look
//   node e2e/seen.mjs --no-build   use the bundle already in e2e/.out/replay-web
//
// Screenshots go to SKYTRACE_E2E_SHOTS, or a folder under the system's temporary folder.
//
//   44cc41 BEL7PC   Gatwick to Birmingham, last heard at 3,000 ft on the approach: landing inferred
//   4070e6 EXS89KP  heard once in the air, then found on the ground at Edinburgh
//   4ca6fb RYR922   Heathrow to Birmingham, heard to land, parks
//   406b2c EZY81RP  Gatwick to Birmingham on the two days before, and in the air again now
//   400773 BAW117   on its way to Kennedy, last heard 50 minutes ago: estimated
//   40077x BAW1170 to BAW1177, in the air and heard
//   4d2228 EIN158   parked at Heathrow and switched off 50 minutes ago, with four more beside it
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
const shots = process.env.SKYTRACE_E2E_SHOTS || path.join(tmpdir(), 'skytrace-e2e-seen');
const { EGLL, EGKK, EGBB } = AIRPORTS;
const EGPH = [55.95, -3.3725];
const KJFK = [40.6394, -73.7793];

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

const INFERRED = '44cc41';
const FOUND = '4070e6';
const RYR = '4ca6fb';
const EZY = '406b2c';
const OCEAN = '400773';
const END = 90;
const DAY = 24 * 60;
const STAND = [51.4705, -0.4835];
const earlier = (d) => aircraft({
  hex: EZY, callsign: 'EZY81RP', reg: 'G-EZTD', type: 'A319',
  phases: [[d * DAY, d * DAY + 2, taxi(EGKK, d * DAY)], [d * DAY + 3, d * DAY + 23, flight(EGKK, EGBB, d * DAY + 3, d * DAY + 23, 12000)], [d * DAY + 24, d * DAY + 26, taxi(EGBB, d * DAY + 23)]],
});
const fleet = [
  earlier(-2),
  earlier(-1),
  aircraft({ hex: EZY, callsign: 'EZY81RP', reg: 'G-EZTD', type: 'A319', phases: [[70, 72, taxi(EGKK, 70)], [73, 300, flight(EGKK, EGBB, 73, 110, 12000)]] }),
  aircraft({ hex: INFERRED, callsign: 'BEL7PC', reg: 'OO-SBA', type: 'A320', phases: [[0, 2, taxi(EGKK, 0)], [3, 31, flight(EGKK, EGBB, 3, 33, 12000)]] }),
  aircraft({ hex: FOUND, callsign: 'EXS89KP', reg: 'G-JZHS', type: 'B738', phases: [[10, 10, flight(EGLL, EGPH, -20, 40, 36000)], [45, 47, taxi(EGPH, 45)], [48, 300, park([EGPH[0], EGPH[1] + 0.0198])]] }),
  aircraft({ hex: RYR, callsign: 'RYR922', reg: 'EI-DYX', type: 'B738', phases: [[0, 3, taxi(EGLL, 0)], [4, 24, flight(EGLL, EGBB, 4, 24, 14000)], [25, 27, taxi(EGBB, 24)], [28, 300, park([EGBB[0], EGBB[1] + 0.0198])]] }),
  aircraft({ hex: OCEAN, callsign: 'BAW117', reg: 'G-VIIV', type: 'B772', category: 'A5', phases: [[0, 40, flight(EGLL, KJFK, -37, 383, 38000)]] }),
  ...Array.from({ length: 8 }, (_, i) => aircraft({ hex: `40078${i}`, callsign: `BAW117${i}`, reg: `G-EUY${'ABCDEFGH'[i]}`, type: 'A320', phases: [[0, 300, flight([50 + i * 0.3, -3], [53 + i * 0.3, 6], -30, 330, 34000)]] })),
  ...['EIN158', 'EIN159', 'EIN15A', 'EIN15B', 'EIN15C'].map((callsign, i) => aircraft({ hex: `4d222${8 + i}`.slice(0, 5) + '89abc'[i], callsign, reg: `EI-DV${'MNOPQ'[i]}`, type: 'A320', phases: [[0, 40, park([STAND[0] + i * 0.0006, STAND[1]])]] })),
];
/** The fleet at minute `m`, which need not be whole: between two minutes an aircraft is on the line between them. */
const statesAt = (m) => fleet.map((a) => {
  const [whole, next, f] = [a.at(Math.floor(m)), a.at(Math.floor(m) + 1), m - Math.floor(m)];
  if (!whole || !next || !f) return whole;
  return { ...whole, pos: [whole.pos[0] + (next.pos[0] - whole.pos[0]) * f, whole.pos[1] + (next.pos[1] - whole.pos[1]) * f] };
}).filter(Boolean);

const dir = mkdtempSync(path.join(tmpdir(), 'skytrace-e2e-seen-'));
const T0 = Math.floor(Date.now() / MIN) * MIN - END * MIN;
const backend = new Backend({ bundle: 'replay-web', dir, vars: { SKYTRACE_REPLAY: '1', SKYTRACE_REPLAY_START_MS: String(T0 - 2 * DAY * MIN - 5000), PERMITTED_FEEDS: 'adsb.fi,opensky' } });
const tick = async (m) => {
  const nowMs = T0 + m * MIN + 1000;
  await backend.tick(nowMs, replies(statesAt(m), nowMs));
};
let ticker = null;
let paused = false;
let tickError = null;
async function stop(code) {
  clearInterval(ticker);
  await backend.stop();
  rmSync(dir, { recursive: true, force: true });
  process.exit(code);
}

await backend.start();
for (const d of [-2, -1]) for (let m = d * DAY; m <= d * DAY + 40; m++) await tick(m);
for (let m = 0; m <= END; m++) await tick(m);
let ticking = false;
const tickNow = async () => {
  if (ticking || paused) return;
  ticking = true;
  try {
    const nowMs = Math.max(Date.now(), T0 + END * MIN + 2000);
    await backend.tick(nowMs, replies(statesAt((nowMs - T0) / MIN), nowMs));
  } finally {
    ticking = false;
  }
};
await tickNow();
ticker = setInterval(() => void tickNow().catch((error) => (tickError = error)), 5000);
console.log(`replayed into ${backend.base}`);
if (args.includes('--serve')) {
  process.on('SIGINT', () => void stop(0));
  await new Promise(() => {});
}

const { launch } = await import('../scripts/chromium.mjs');
const blankStyle = JSON.stringify({ version: 8, glyphs: 'https://tiles.openfreemap.org/fonts/{fontstack}/{range}.pbf', sources: {}, layers: [{ id: 'bg', type: 'background', paint: { 'background-color': '#0b1016' } }] });
const failures = [];
let passed = 0;
const has = (text, wants, where) => {
  for (const want of wants) assert.ok(text.toLowerCase().includes(want.toLowerCase()), `${where} lacks "${want}": ${text.replace(/\s+/g, ' ').slice(0, 1200)}`);
};
const lacks = (text, bad, where) => {
  for (const b of bad) assert.ok(!text.toLowerCase().includes(b.toLowerCase()), `${where} says "${b}": ${text.replace(/\s+/g, ' ').slice(0, 1200)}`);
};
const shot = async (page, name) => {
  mkdirSync(shots, { recursive: true });
  await page.waitForTimeout(900);
  writeFileSync(path.join(shots, `${name}.png`), await page.screenshot({ type: 'png' }));
};

const browser = await launch();
try {
  for (const [kind, viewport] of [['desk', { width: 1440, height: 900 }], ['phone', { width: 390, height: 844 }]]) {
    const phone = kind === 'phone';
    const context = await browser.newContext({ viewport, deviceScaleFactor: phone ? 2 : 1, isMobile: phone, hasTouch: phone });
    await context.route('**/*', (route) => {
      const url = new URL(route.request().url());
      if (url.origin === backend.base) return route.continue();
      if (url.href === 'https://tiles.openfreemap.org/styles/dark') return route.fulfill({ contentType: 'application/json', headers: { 'access-control-allow-origin': '*' }, body: blankStyle });
      return route.abort();
    });
    const open = async (hash) => {
      const page = await context.newPage();
      await page.goto(`${backend.base}/${hash}`, { waitUntil: 'domcontentloaded', timeout: 60_000 });
      await page.waitForFunction(() => window.__skytrace && window.__skytrace.ready === true, null, { timeout: 45_000 });
      return page;
    };
    const expand = async (page) => {
      if (phone && (await page.getAttribute('#grip', 'aria-expanded')) !== 'true') await page.click('#grip');
    };
    const panel = async (page, wants) => {
      await page.waitForSelector('#panel:not([hidden])', { timeout: 12_000 });
      await expand(page);
      await page.waitForFunction((w) => w.every((x) => (document.querySelector('#panel')?.innerText || '').toLowerCase().includes(x.toLowerCase())), wants, { timeout: 12_000 }).catch(() => undefined);
      return (await page.innerText('#panel')) || '';
    };
    const step = async (name, body) => {
      let page = null;
      try {
        const detail = await body((p) => (page = p));
        passed += 1;
        console.log(`ok    ${kind}: ${name}${detail ? `  (${detail})` : ''}`);
      } catch (error) {
        failures.push(`${kind}: ${name}`);
        if (page) await shot(page, `failed-${kind}-${failures.length}`).catch(() => undefined);
        console.log(`FAIL  ${kind}: ${name}\n      ${String(error.message || error).split('\n').join('\n      ')}`);
      } finally {
        if (page && !page.isClosed()) await page.close();
      }
    };
    const VIEW = '#7.00/52.0000/-1.2000';

    await step('1. an airport counts the landings it did not hear as its rows word them', async (keep) => {
      const page = keep(await open(`${VIEW}/apt/EGBB`));
      let text = await panel(page, ['Birmingham', 'Arrivals 2', 'BEL7PC']);
      // RYR922 was heard to land. BEL7PC was never heard on the ground.
      has(text, ['Arrivals 2', 'BEL7PC', 'never heard on the ground', '1 of the 2 landings'], 'Birmingham');
      assert.equal((text.match(/never heard on the ground: inferred/gi) || []).length, 1, text);
      await shot(page, `${kind}-1-board-inferred`);
      await page.close();
      const other = keep(await open(`#7.00/55.9500/-3.3700/apt/EGPH`));
      text = await panel(other, ['Edinburgh', 'EXS89KP']);
      has(text, ['Arrivals 1', 'EXS89KP', 'touchdown not heard', 'found on the ground'], 'Edinburgh');
      lacks(text, ['never heard on the ground'], 'Edinburgh');
      await shot(other, `${kind}-1-board-found`);
      return text.split('\n').find((l) => /landing/i.test(l) && /\d/.test(l))?.trim();
    });

    await step('2. an aircraft landed by inference is found by a search and opened by its link', async (keep) => {
      const page = keep(await open(VIEW));
      await page.fill('#q', 'OO-SBA');
      await page.waitForFunction(() => [...document.querySelectorAll('#hits [role="option"]')].some((li) => li.textContent.includes('BEL7PC')), null, { timeout: 8000 });
      const row = await page.innerText('#hits [role="option"]');
      has(row, ['BEL7PC', 'OO-SBA', 'BHX', 'inferred'], 'the search row');
      await shot(page, `${kind}-2-search-inferred`);
      await page.keyboard.press('Enter');
      let text = await panel(page, ['BEL7PC', 'not heard on the ground', 'Recent flights', 'LGW']);
      has(text, ['BEL7PC', 'OO-SBA', 'Inferred', 'not heard on the ground', 'BHX', 'Recent flights', 'LGW'], 'the aircraft');
      lacks(text, ['undefined', 'NaN', 'Invalid Date'], 'the aircraft');
      assert.ok(page.url().endsWith(`/ac/${INFERRED}`), page.url());
      assert.equal(await page.evaluate((h) => window.__samplePlane(h), INFERRED), null, 'it is drawn on the map as if measured');
      await shot(page, `${kind}-2-aircraft-inferred`);
      await page.close();
      const linked = keep(await open(`${VIEW}/ac/${INFERRED}`));
      text = await panel(linked, ['BEL7PC', 'not heard on the ground']);
      has(text, ['BEL7PC', 'OO-SBA', 'not heard on the ground'], 'the link');
      assert.equal(await linked.isHidden('#toast'), true, `a toast: ${await linked.textContent('#toast')}`);
      await shot(linked, `${kind}-2-link-inferred`);
    });

    await step('3 and 4. the exact match is first, Enter opens it, and nothing covers a row\'s tag', async (keep) => {
      const page = keep(await open(VIEW));
      await page.fill('#q', 'BAW117');
      await page.waitForFunction(() => document.querySelectorAll('#hits [role="option"]').length >= 6 && document.querySelector('#hits [role="option"] b')?.textContent === 'BAW117', null, { timeout: 8000 }).catch(() => undefined);
      const rows = await page.evaluate(() => [...document.querySelectorAll('#hits [role="option"]')].map((li) => {
        const tag = li.querySelector('i');
        const box = tag.getBoundingClientRect();
        const top = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
        return { name: li.querySelector('b').textContent, tag: tag.textContent, shown: box.bottom <= innerHeight, covered: top !== tag && !li.contains(top) ? (top?.id || top?.className || top?.tagName) : null };
      }));
      assert.ok(rows.length >= 6, `${rows.length} rows`);
      assert.deepEqual([rows[0].name, rows[0].tag], ['BAW117', 'estimated'], JSON.stringify(rows.map((r) => r.name)));
      assert.deepEqual(rows.filter((r) => r.shown && r.covered).map((r) => `${r.name} under ${r.covered}`), []);
      await shot(page, `${kind}-3-search-ranking`);
      await page.keyboard.press('Enter');
      await page.waitForFunction(() => document.querySelector('#p-title')?.textContent === 'BAW117', null, { timeout: 10_000 });
      assert.ok(page.url().endsWith(`/ac/${OCEAN}`), page.url());
      await shot(page, `${kind}-4-enter-opens-exact`);
      return rows.map((r) => r.name).join(' ');
    });

    await step('5. a flight row is whole, and a leg heard once has no 0 minutes', async (keep) => {
      const page = keep(await open(`#7.00/55.9500/-3.3700/ac/${FOUND}`));
      let text = await panel(page, ['EXS89KP', 'Recent flights']);
      has(text, ['EXS89KP', 'G-JZHS', 'Recent flights', 'heard for under a minute'], 'the aircraft');
      assert.doesNotMatch(text, /(^|[^\d])0 min/, 'the aircraft');
      await shot(page, `${kind}-5-leg-heard-once`);
      await page.close();
      const number = keep(await open(`${VIEW}/cs/EZY81RP`));
      text = await panel(number, ['Flight number', 'G-EZTD']);
      has(text, ['Flight number', 'EZY81RP', 'G-EZTD', 'LGW', 'BHX'], 'the flight number');
      assert.doesNotMatch(text, /(^|[^\d])0 min|…/, 'the flight number');
      const cut = await number.evaluate(() => [...document.querySelectorAll('#panel button[data-leg] *')].filter((el) => el.scrollWidth > el.clientWidth + 1 && el.clientWidth > 0).map((el) => el.textContent));
      assert.deepEqual(cut, [], 'text cut in a row');
      await shot(number, `${kind}-5-flight-number-rows`);
    });

    await step('6. a prediction says how often the landing was heard, and an aircraft heard stays Live', async (keep) => {
      const page = keep(await open(`${VIEW}/ac/${EZY}`));
      let text = await panel(page, ['EZY81RP', 'heard landing']);
      has(text, ['EZY81RP', 'BHX', 'heard landing', '2 times'], 'the prediction');
      lacks(text, ['flown 2 times'], 'the prediction');
      await shot(page, `${kind}-6-heard-landing-times`);
      // No tick for 20 s: the newest fix is older than the 12 s after which the page used to say Estimated.
      paused = true;
      try {
        await page.waitForTimeout(20_000);
        assert.equal((await page.textContent('#p-badge')).trim().toLowerCase(), 'live', `${await page.textContent('#p-seen')}, tick error ${tickError}`);
        await shot(page, `${kind}-6-live-after-20s`);
      } finally {
        paused = false;
      }
      return (text.split('\n').find((l) => /heard landing/i.test(l)) || '').trim();
    });

    await step('7. the list shows the parked aircraft it counts', async (keep) => {
      const page = keep(await open(`#14.00/${STAND[0].toFixed(4)}/${STAND[1].toFixed(4)}`));
      await page.waitForFunction(() => window.__skytrace.polls >= 1, null, { timeout: 20_000 });
      await page.click('#b-list');
      const text = await panel(page, ['5 parked', 'EIN158']);
      has(text, ['5 parked', 'Parked', 'EIN158', 'EIN15C'], 'the list');
      lacks(text, ['No aircraft in this view'], 'the list');
      await shot(page, `${kind}-7-list-parked`);
      const count = (await page.textContent('#l-count')).trim();
      await page.close();
      // One of them by its link, far from where the map is: the lookup by address has it, parked.
      const looked = await backend.get('/v2/hex/4d2228');
      assert.deepEqual(looked.ac.map((r) => [r.hex, r.lat, typeof r.parked_since]), [['4d2228', undefined, 'number']]);
      const linked = keep(await open('#7.00/55.9500/-3.3700/ac/4d2228'));
      has(await panel(linked, ['EIN158', 'Parked']), ['EIN158', 'EI-DVM', 'Parked'], 'the parked aircraft');
      assert.equal(await linked.isHidden('#toast'), true, `a toast: ${await linked.textContent('#toast')}`);
      await shot(linked, `${kind}-7-link-parked`);
      return count;
    });
    await context.close();
  }
} finally {
  await browser.close();
}
console.log(`\n${passed} passed, ${failures.length} failed. Screenshots are in ${shots}`);
await stop(failures.length ? 1 : 0);
