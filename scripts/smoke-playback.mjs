// The playback part of the browser test: what the pretend backend answers, and what is checked.
// Nothing here waits a fixed time: every wait is for the page to say something.
const MIN = 60_000;
const STEP = 15 * MIN;
const DAY = 24 * 60 * MIN;

/**
 * A pretend `/v1/playback` for a test that began at `start`. Two aircraft are in every step: `own`, a flight
 * the backend heard, flying all of it, and one of the archive that nobody heard from 01:40 to 13:20 of it.
 */
export function playbackBackend(start, own, archive) {
  const to = Math.floor(start / STEP) * STEP;
  const from = to - 10 * DAY;
  const hole = { from_ms: to - 5 * DAY, to_ms: to - 5 * DAY + 2 * STEP };
  // The first request for this step is told to come back in a second.
  const busy = to - DAY + STEP;
  let refused = 0;
  return {
    at: to - DAY,
    hole,
    busy,
    refused: () => refused,
    answer(url) {
      if (url.pathname === '/v1/playback') {
        return { now_ms: Date.now(), step_ms: STEP, from_ms: from, to_ms: to, holes: [hole], complete: false, sources: [{ source: archive.source, from_ms: from, to_ms: hole.from_ms }, { source: 'skytrace', from_ms: hole.to_ms, to_ms: to }], archive };
      }
      const step = Number(/^\/v1\/playback\/(\d+)$/.exec(url.pathname)?.[1] ?? NaN);
      if (Number.isNaN(step)) return null;
      if (step % STEP || step < from || step >= to || (step >= hole.from_ms && step < hole.to_ms)) return null;
      if (step === busy && !refused++) return { status: 429 };
      const [west, , east] = url.searchParams.get('bbox').split(',').map(Number);
      const oneIn = east - west > 90 ? 4 : 1;
      const tracks = [
        { icao: own.icao, flight: own.id, callsign: own.callsign, type: own.type, source: 'skytrace', points: [[0, 41.2, 1.9, 6000, 240, 40], [450, 41.3, 2.05, 9000, 270, 40], [900, 41.4, 2.2, 12_000, 300, 40]] },
        { icao: '4d20f6', flight: '4d20f6-1', callsign: 'VJT861', type: 'GLEX', source: archive.source, points: [[0, 41.36, 1.95, 30_000, 440, 90], [100, 41.36, 1.96, 30_000, 440, 90], [800, 41.36, 2.1, 30_000, 440, 90], [900, 41.36, 2.11, 30_000, 440, 90]] },
      ];
      return { from_ms: step, to_ms: step + STEP, bbox: [west, 0, east, 0], one_in: oneIn, count: tracks.length, tracks, archive };
    },
  };
}

export async function checkPlayback({ open, shot, must, ok, calls, clickPlane, backend, old, api }) {
  const NEW = `/?api=${encodeURIComponent(api)}`;
  const since = (n, re) => calls.slice(n).filter((c) => c.origin === api && re.test(c.path)).map((c) => c.path);
  const LIVE = /^\/(v2\/|v1\/(aircraft|emergencies|stats|airports|search))/;
  const text = (page, id) => page.evaluate((s) => document.querySelector(s)?.textContent ?? '', id);
  const says = (page, id, re) => page.waitForFunction(([s, source]) => new RegExp(source).test(document.querySelector(s)?.textContent || ''), [id, re.source], { timeout: 15_000 });
  const count = (page, n) => page.waitForFunction((want) => window.__skytrace.count === want, n, { timeout: 15_000 });
  /** Resolves once the pretend backend `origin` has been asked for a path like `re`. */
  const asked = async (origin, re) => {
    const until = Date.now() + 15_000;
    while (!calls.some((c) => c.origin === origin && re.test(c.path))) {
      must(Date.now() < until, `${origin} was never asked for ${re}`);
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
  };
  // What the clock on the bar shows, as minutes of the day.
  const minutes = (page) => page.evaluate(() => {
    const [h, m] = document.querySelector('#past-clock').textContent.split(':').map(Number);
    return h * 60 + m;
  });
  const local = (page, t) => page.evaluate((ms) => {
    const d = new Date(ms);
    const two = (n) => String(n).padStart(2, '0');
    return { date: `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}`, time: `${two(d.getHours())}:${two(d.getMinutes())}` };
  }, t);

  // Follows a link to the moment `t`, which opens at `opens`. The page may write its own address over a new one
  // in the instant before it reads it: then the link is followed again.
  const jump = async (t, opens = t) => {
    const hash = `#11.00/41.3000/2.0800/at/${new Date(t).toISOString().slice(0, 16)}Z`;
    await page.waitForFunction(([to, ms]) => {
      const d = new Date(ms);
      const [h, m] = document.querySelector('#past-clock').textContent.split(':').map(Number);
      if (h === d.getHours() && m === d.getMinutes()) return true;
      if (location.hash !== to) location.hash = to;
      return false;
    }, [hash, opens], { timeout: 15_000, polling: 200 });
  };

  // An older backend has no such route, and the page then has no such button.
  const before = await open(`/?api=${encodeURIComponent(old)}#11.00/41.3000/2.0800`);
  await before.waitForFunction(() => window.__skytrace.count >= 9, null, { timeout: 15_000 });
  await asked(old, /^\/v1\/playback$/);
  // One more turn of the page, so that the reply is dealt with.
  await before.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
  must(!(await before.isVisible('#b-past')), 'a backend without playback has a button for it');
  await before.close();

  const page = await open(`${NEW}#11.00/41.3000/2.0800`);
  await page.waitForFunction(() => window.__skytrace.count >= 9 && !document.querySelector('#alert').hidden, null, { timeout: 15_000 });
  await page.click('#b-past');
  await says(page, '#past-range', /Recorded from .* Nothing was recorded from .* still being prepared/);
  const start = backend.at + 5 * MIN;
  const f = await local(page, start);
  await page.fill('#past-date', f.date);
  await page.fill('#past-time', f.time);
  let n = calls.length;
  await page.press('#past-time', 'Enter');
  // Five minutes in, one of the two is in its silence: it is neither drawn nor counted.
  await count(page, 1);
  await says(page, '#stat', /^1 aircraft at /);
  const live = await page.evaluate(() => ['#alert', '#b-stats', '#b-favs'].filter((id) => document.querySelector(id).getClientRects().length));
  must(!live.length, `what is only true now is shown in a playback: ${live}`);
  must(await page.evaluate(() => document.activeElement?.id === 'past-play'), 'the focus is not on the bar once it opens');
  must(/playback/i.test(await page.title()), 'the title does not say it is a playback');
  // It plays, the second step is refused once and asked again, and it goes on into the third.
  await page.check('#past-speeds input[value="240"]', { force: true });
  const from = await minutes(page);
  await page.waitForFunction((was) => {
    const [h, m] = document.querySelector('#past-clock').textContent.split(':').map(Number);
    return (h * 60 + m - was + 1440) % 1440 >= 26;
  }, from, { timeout: 40_000 });
  must(backend.refused() === 1 || backend.refused() === 2, `the refused step was asked for ${backend.refused()} times`);
  must(!since(n, LIVE).length, `a playback asked for what is live: ${since(n, LIVE)}`);
  await page.focus('#past-play');
  await page.keyboard.press('Space');
  await says(page, '#past-play', /^Play$/);
  const steps = since(n, /^\/v1\/playback\/\d/);
  must(steps.length - new Set(steps).size <= 1, `a step was asked for twice: ${steps}`);
  must(steps.every((p) => /bbox=0,40,5,45$|bbox=0,40,4,42$|bbox=-?\d+,\d+,-?\d+,\d+$/.test(p)), `boxes are not of whole degrees: ${steps}`);
  await page.waitForFunction(() => /\/at\/\d{4}-\d\d-\d\dT\d\d:\d\d(:\d\d)?Z$/.test(location.hash), null, { timeout: 10_000 });
  // By the keyboard: a minute on, an hour of the day by its number of minutes, the day before.
  const stopped = await minutes(page);
  await page.focus('#past-scrub');
  await page.keyboard.press('ArrowRight');
  must((await minutes(page)) === (stopped + 1) % 1440, 'the arrow key does not move the clock by a minute');
  const day = await text(page, '#past-day');
  await page.click('#past-prev');
  must((await text(page, '#past-day')) !== day && (await minutes(page)) === (stopped + 1) % 1440, 'the day before is not the same time on another day');
  await page.click('#past-next');
  must((await text(page, '#past-day')) === day, 'the day after does not lead back');
  ok('a past moment is chosen, plays on over a step that was refused at first, and asks for nothing live');

  // --- one aircraft at that moment, and its flight
  await jump(start);
  await count(page, 1);
  await page.waitForFunction(() => !!window.__samplePlane('344099') && !window.__map.isMoving(), null, { timeout: 10_000 });
  await shot(page, 'playback');
  n = calls.length;
  await clickPlane(page, '344099');
  await page.waitForSelector('#v-past:not([hidden])', { timeout: 10_000 });
  await says(page, '#pp-facts', /MAD/);
  // A third of the way from 6,000 to 12,000 ft and from 240 to 300 kt.
  must((await text(page, '#pp-alt')) === '8,000 ft' && (await text(page, '#pp-gs')) === '260 kt', `at that moment it was at ${await text(page, '#pp-alt')}, ${await text(page, '#pp-gs')}`);
  must(/^at \d\d:\d\d/.test(await text(page, '#pp-when')), 'the panel does not say which moment it is of');
  must(await page.evaluate(() => /\/at\/[^/]+\/ac\/344099$/.test(location.hash)), 'the link does not name the aircraft at its moment');
  await shot(page, 'playback-aircraft');
  await page.click('#pp-flight');
  await page.waitForSelector('#g-route:not([hidden])', { timeout: 10_000 });
  must(!(await page.isVisible('.ghost')) && !(await page.isVisible('#r-play')), 'a flight opened in a playback brings a second clock');
  must(!since(n, LIVE).length, `an aircraft of the past asked for what is live: ${since(n, LIVE)}`);
  await page.click('#close');

  // --- the hole, and the end of what there is
  await jump(backend.hole.from_ms + 2 * MIN, backend.hole.from_ms - MIN);
  await says(page, '#toast', /Nothing is recorded for that moment/);
  must((await minutes(page)) === (await page.evaluate((t) => new Date(t).getHours() * 60 + new Date(t).getMinutes(), backend.hole.from_ms - MIN)), 'a moment in a hole does not open at the nearest one');

  // --- a wide view is a sample and says so
  await page.evaluate(() => window.__map.jumpTo({ center: [10, 30], zoom: 1.6 }));
  await says(page, '#past-note', /^1 in 4 aircraft shown\. Zoom in to see them all\.$/);
  await says(page, '#stat', /1 in 4 shown/);
  await page.evaluate(() => window.__map.jumpTo({ center: [2.08, 41.3], zoom: 11 }));
  await page.waitForFunction(() => document.querySelector('#past-note').textContent === '', null, { timeout: 15_000 });

  // --- back to live
  n = calls.length;
  await page.click('#past-live');
  await page.waitForFunction(() => window.__skytrace.count >= 9 && !document.querySelector('#past-bar').getClientRects().length, null, { timeout: 15_000 });
  must(since(n, /^\/v2\/point\//).length >= 1, 'back in the present nothing live was asked for');
  must(!(await page.evaluate(() => location.hash)).includes('/at/') && !/playback/i.test(await page.title()), 'the address or the title still names the past');
  // An alert of a favourite is about now: opened in a playback, it leads back to live and not to that aircraft then.
  await jump(start);
  await page.waitForFunction(() => document.body.classList.contains('past'), null, { timeout: 15_000 });
  await page.evaluate(() => navigator.serviceWorker.dispatchEvent(new MessageEvent('message', { data: { type: 'open-aircraft', hex: '344099' } })));
  await page.waitForFunction(() => !document.body.classList.contains('past') && !document.querySelector('#v-aircraft').hidden && /\/ac\/344099$/.test(location.hash) && !location.hash.includes('/at/'), null, { timeout: 15_000 });
  await page.close();
  ok('an aircraft is shown as it was, a hole and a sample are said to be what they are, and live comes back');

  // --- a link opened cold on a phone, with less motion
  n = calls.length;
  const phone = await open(`${NEW}#9.00/41.3000/2.0800/at/${new Date(backend.at).toISOString().slice(0, 16)}Z/ac/344099`, { width: 390, height: 844 });
  await phone.emulateMedia({ reducedMotion: 'reduce' });
  await count(phone, 2);
  await phone.waitForSelector('#v-past:not([hidden])', { timeout: 15_000 });
  must(!since(n, LIVE).length, `a link to a past moment asked for what is live: ${since(n, LIVE)}`);
  await shot(phone, 'phone-playback-aircraft');
  await phone.click('#close');
  const fits = await phone.evaluate(() => {
    const boxes = ['#past-play', '#past-prev', '#past-scrub', '#past-next', '#past-speeds', '#past-share', '#past-live', '#past-clock', '#past-day'].map((id) => [id, document.querySelector(id).getBoundingClientRect()]);
    const rows = new Set(['#past-play', '#past-prev', '#past-next'].map((id) => document.querySelector(id).getBoundingClientRect()).map((r) => Math.round((r.top + r.bottom) / 2)));
    return { out: boxes.filter(([, r]) => r.width < 1 || r.left < 0 || r.right > innerWidth || r.bottom > innerHeight).map(([id]) => id), rows: rows.size, sideways: document.documentElement.scrollWidth - innerWidth };
  });
  must(!fits.out.length && fits.rows === 1 && fits.sideways <= 0, `the bar does not fit a phone: ${JSON.stringify(fits)}`);
  const was = await text(phone, '#past-clock');
  await phone.click('#past-play');
  await phone.waitForFunction((t) => document.querySelector('#past-clock').textContent !== t && document.querySelector('#past-play').textContent === 'Pause', was, { timeout: 15_000 });
  await shot(phone, 'phone-playback');
  await phone.close();
  ok('a link to a past moment opens on a phone with nothing live, fits, and plays with less motion');
}
