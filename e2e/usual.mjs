#!/usr/bin/env node
// What usually leaves and arrives, seen in the web app: the replay Worker serves the built site
// and the API, two weeks of flights are replayed into it, and headless Chromium looks at the
// airport panel at 1440x900 and 390x844.
//
//   node e2e/usual.mjs              build the bundle, replay, look
//   node e2e/usual.mjs --no-build   use the bundle already in e2e/.out/replay-web
//   node e2e/usual.mjs --serve      replay, then go on serving until interrupted
//
// Screenshots go to SKYTRACE_E2E_SHOTS, or a folder under the system's temporary folder.
//
// All leave Heathrow. The minutes are from 90 minutes ago, so 90 is now:
//
//   BAW283  at 40 on the last 5 days, not today: not heard leaving
//   BAW117  at 50 on the last 5 days, today at 62: about 12 minutes after its usual time
//   RYR922  at 110 on the last 7 days
//   SHT8KN  at 130 on 6 of the last 7 days
//   BAW31   at 150, each day to another airport
//   TOM9CB  at 170, a week ago and two weeks ago
//   and four more, so that the list is longer than what is shown at first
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
const shots = process.env.SKYTRACE_E2E_SHOTS || path.join(tmpdir(), 'skytrace-e2e-usual');
const { EGLL, EGBB, EGSS } = AIRPORTS;
const EGPH = [55.95, -3.3725];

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

const NOW = 90;
const DAY = 24 * 60;
const lastDays = (n) => Array.from({ length: n }, (_, i) => i - n);
const usual = [
  { callsign: 'BAW283', to: [EGBB], at: 40, days: lastDays(5) },
  { callsign: 'BAW117', to: [EGSS], at: 50, days: lastDays(5), today: 62 },
  { callsign: 'RYR922', to: [EGBB], at: 110, days: lastDays(7) },
  { callsign: 'SHT8KN', to: [EGPH], at: 130, days: [-7, -6, -4, -3, -2, -1] },
  { callsign: 'BAW31', to: [EGBB, EGSS, EGPH], at: 150, days: lastDays(6) },
  { callsign: 'TOM9CB', to: [EGBB], at: 170, days: [-14, -7] },
  { callsign: 'EZY60QN', to: [EGPH], at: 185, days: lastDays(7) },
  { callsign: 'BAW1462', to: [EGPH], at: 200, days: lastDays(7) },
  { callsign: 'EXS89KP', to: [EGBB], at: 215, days: lastDays(7) },
  { callsign: 'AUR4PD', to: [EGSS], at: 230, days: lastDays(6) },
];
const LONG = new Map([[EGBB, 25], [EGSS, 20], [EGPH, 60]]);
const fleet = usual.flatMap(({ callsign, to, at, days, today }, i) => {
  const trip = (off, dest) => {
    const on = off + LONG.get(dest);
    return [[off - 3, off - 1, taxi(EGLL, off - 3)], [off, on, flight(EGLL, dest, off, on, 14000)], [on + 1, on + 3, taxi(dest, on)]];
  };
  const phases = days.flatMap((d, n) => trip(d * DAY + at + (n % 3) * 2, to[n % to.length]));
  if (today) phases.push(...trip(today, to[0]));
  return [aircraft({ hex: `4006${(16 + i).toString(16)}`, callsign, reg: `G-EU${'ABCDEFGHIJ'[i]}K`, type: 'A320', phases })];
});
// Something to hear at Edinburgh, where nothing is learned to leave.
fleet.push(aircraft({ hex: '4d2228', callsign: 'EIN158', reg: 'EI-DVM', type: 'A320', phases: [[0, 999, park([EGPH[0], EGPH[1] + 0.0198])]] }));

const dir = mkdtempSync(path.join(tmpdir(), 'skytrace-e2e-usual-'));
const T0 = Math.floor(Date.now() / MIN) * MIN - NOW * MIN;
const backend = new Backend({ bundle: 'replay-web', dir, vars: { SKYTRACE_REPLAY: '1', SKYTRACE_REPLAY_START_MS: String(T0 - 14 * DAY * MIN - 5000), PERMITTED_FEEDS: 'adsb.fi,opensky' } });
const tick = async (m, nowMs = T0 + m * MIN + 1000) => {
  await backend.tick(nowMs, replies(fleet.map((a) => a.at(m)).filter(Boolean), nowMs));
};
let ticker = null;
async function stop(code) {
  clearInterval(ticker);
  await backend.stop();
  rmSync(dir, { recursive: true, force: true });
  process.exit(code);
}

await backend.start();
// To minute 330, so that whatever minute of the hour this starts at, a full hour comes 2 hours after
// the window of RYR922: only then does the backend count how a flight it listed turned out.
for (const d of [-14, ...lastDays(7)]) for (let m = 30; m <= 330; m++) await tick(d * DAY + m);
for (let m = 0; m <= NOW; m++) await tick(m);
ticker = setInterval(() => {
  const nowMs = Math.max(Date.now(), T0 + NOW * MIN + 2000);
  void tick(Math.floor((nowMs - T0) / MIN), nowMs).catch((error) => console.error(error));
}, 5000);
console.log(`replayed into ${backend.base}`);
if (args.includes('--serve')) {
  process.on('SIGINT', () => void stop(0));
  process.on('SIGTERM', () => void stop(0));
  await new Promise(() => {});
}

const { launch } = await import('../scripts/chromium.mjs');
const blankStyle = JSON.stringify({ version: 8, glyphs: 'https://tiles.openfreemap.org/fonts/{fontstack}/{range}.pbf', sources: {}, layers: [{ id: 'bg', type: 'background', paint: { 'background-color': '#0b1016' } }] });
const failures = [];
let passed = 0;
const has = (text, wants) => {
  for (const want of wants) assert.ok(text.toLowerCase().includes(want.toLowerCase()), `lacks "${want}": ${text.replace(/\s+/g, ' ').slice(0, 1500)}`);
};
const shot = async (page, name) => {
  mkdirSync(shots, { recursive: true });
  await page.waitForTimeout(700);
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
    /** The airport's panel with `tab` chosen, once it says `want`. */
    const airport = async (code, tab, want) => {
      const page = await context.newPage();
      await page.goto(`${backend.base}/#7.00/52.0000/-1.2000/apt/${code}`, { waitUntil: 'domcontentloaded', timeout: 60_000 });
      await page.waitForFunction(() => window.__skytrace?.ready === true, null, { timeout: 45_000 });
      await page.waitForSelector('#ap-tabs:not([hidden])', { timeout: 12_000 });
      if (phone && (await page.getAttribute('#grip', 'aria-expanded')) !== 'true') await page.click('#grip');
      await page.click(`#ap-tabs label:has([value="${tab}"])`);
      await page.waitForFunction((w) => document.querySelector('#ap-board').innerText.toLowerCase().includes(w), want.toLowerCase(), { timeout: 12_000 });
      return page;
    };
    /** The panel's text, once it is known to be whole and to promise nothing. */
    const whole = async (page) => {
      const cut = await page.evaluate(() => [...document.querySelectorAll('#panel *:not(.sr)')].filter((el) => el.clientWidth > 0 && el.scrollWidth > el.clientWidth + 1).map((el) => el.textContent.slice(0, 80)));
      assert.deepEqual(cut, [], 'text cut');
      const text = await page.innerText('#panel');
      assert.doesNotMatch(text, /delayed|cancell?ed|scheduled|undefined|NaN|Invalid Date/i);
      return text;
    };
    const step = async (name, body) => {
      let page = null;
      try {
        await body((p) => (page = p));
        passed += 1;
        console.log(`ok    ${kind}: ${name}`);
      } catch (error) {
        failures.push(`${kind}: ${name}`);
        if (page) await shot(page, `failed-${kind}-${failures.length}`).catch(() => undefined);
        console.log(`FAIL  ${kind}: ${name}\n      ${String(error.message || error).split('\n').join('\n      ')}`);
      } finally {
        if (page && !page.isClosed()) await page.close();
      }
    };

    await step('departures: what usually leaves, over what was heard leaving', async (keep) => {
      const page = keep(await airport('EGLL', 'departures', 'Usually leaves'));
      let text = await whole(page);
      has(text, ['Usually leaves', 'not a schedule', 'BAW283', 'not heard leaving', 'usually to BHX', 'RYR922', 'seen on 7 of the last 7 days', 'seen on 6 of the last 7 days', 'to more than one place', 'seen on the last 2', 'Show 3 more', 'Departed', 'BAW117']);
      // The usual time is rounded to 5 minutes of the clock, which these minutes do not start on.
      assert.match(text, /left ([7-9]|1[0-5]) min after its usual time/);
      // The time is the reader's own, as in the rest of the panel.
      const { usual: { departures } } = await backend.get('/v1/airports/LHR/board');
      const due = departures.find((r) => r.callsign === 'RYR922');
      const local = await page.evaluate((ms) => new Date(ms).toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit' }), due.usual_ms);
      has(text, [`about ${local}`]);
      assert.equal(await page.textContent('#ap-n-departures'), '1', 'the tab counts what was heard');
      await shot(page, `${kind}-departures`);
      await page.click('[data-key="usual-all"]');
      text = await whole(page);
      has(text, ['AUR4PD']);
      assert.ok(!text.includes('Show 3 more'));
      await page.evaluate(() => document.querySelector('[data-key^="usual-AUR4PD"]').scrollIntoView({ block: 'center' }));
      await shot(page, `${kind}-departures-all`);
      await page.click('[data-key^="usual-RYR922"]');
      await page.waitForFunction(() => document.querySelector('#c-title')?.textContent === 'RYR922', null, { timeout: 8000 });
    });

    await step('arrivals: what usually arrives and is not in the air as heard', async (keep) => {
      const page = keep(await airport('EGBB', 'arrivals', 'Usually arrives'));
      has(await whole(page), ['Expected', 'Usually arrives', 'BAW283', 'not heard leaving LHR', 'usually from LHR', 'RYR922', 'Landed']);
      await shot(page, `${kind}-arrivals`);
    });

    await step('an airport nothing is learned of says why its list is empty', async (keep) => {
      const page = keep(await airport('EGPH', 'departures', 'Usually leaves'));
      has(await whole(page), ['No flight number is known to leave here in the next 4 hours', 'two days or more']);
      await shot(page, `${kind}-empty`);
    });

    await step('the statistics say how often the habit held', async (keep) => {
      const page = keep(await airport('EGPH', 'departures', 'Usually leaves'));
      await page.click('#stat, #b-stats');
      await page.waitForFunction(() => /usual flights/i.test(document.querySelector('#s-body')?.innerText || ''), null, { timeout: 12_000 });
      if (phone && (await page.getAttribute('#grip', 'aria-expanded')) !== 'true') await page.click('#grip');
      has(await whole(page), ['listed as usually leaving in the last 7 days', 'habit, not a schedule']);
      await page.evaluate(() => document.querySelector('#s-body').lastElementChild.scrollIntoView({ block: 'end' }));
      await shot(page, `${kind}-statistics`);
    });
    await context.close();
  }
} finally {
  await browser.close();
}
console.log(`\n${passed} passed, ${failures.length} failed. Screenshots are in ${shots}`);
await stop(failures.length ? 1 : 0);
