/**
 * Playback: the map at a past moment, played on, stopped, scrubbed and left again. The rules are in
 * `playback.ts`; this holds the clock, the tracks around it and the bar that drives them. While it is
 * on, the map draws `store` in place of the live traffic, and `main.ts` asks for nothing live.
 */
import './past.css';
import type { Map as MlMap } from 'maplibre-gl';
import { altitudeCss } from './altitude.ts';
import { ApiError, getJson } from './api.ts';
import { $, h } from './dom.ts';
import { localClock, localDay } from './flight.ts';
import { altText, headingText, speedText, title } from './format.ts';
import { KIND_LABEL } from './kinds.ts';
import { legFacts, legPath, parseLegTrack, type ArchiveNotice, type LegTrack, type Place } from './legs.ts';
import {
  boxFor, dayOf, DEFAULT_PAST_SPEED, fieldsOf, holeAt, momentOf, nearest, parsePeriod, parseStep, PAST_SPEEDS, pastCrafts, PERIOD_PATH, periodText,
  playbackPath, playOn, sampleText, staleBox, stepAt, type Box, type PastCraft, type Period, type Step,
} from './playback.ts';
import { heldUntil } from './poll.ts';
import { MAX_FRAME_MS } from './replay.ts';
import { Traffic } from './traffic.ts';
import type { TimedPoint } from './flight.ts';

/** What the rest of the page does for playback. */
export type PastHooks = {
  api: string;
  map: () => MlMap | undefined;
  reduced: MediaQueryList;
  /** Playback begins: stop asking for live positions and take what is live off the map. */
  entered: () => void;
  left: () => void;
  /** Another moment, or other tracks, are on the map. */
  drew: () => void;
  /** The moment settled: the address can name it. */
  settled: () => void;
  /** Opens or closes the panel of an aircraft of the past. */
  open: (hex: string | null) => void;
  trail: (points: TimedPoint[]) => void;
  placeName: (place: Place) => string;
  archiveNote: (host: HTMLElement, notice: ArchiveNotice | null, shown: boolean) => void;
  toast: (text: string) => void;
  announce: (text: string) => void;
};

const HOUR_MS = 3_600_000;
/** The period is read again this often while playing: its end moves on. */
const PERIOD_EVERY_MS = 5 * 60_000;
/** Steps kept around the clock. The browser's own cache holds the others. */
const STEPS_KEPT = 8;
/** Moving aircraft are drawn this often at most. */
const DRAW_EVERY_MS = 33;
/** With reduced motion the map moves on once a second, not in every frame. */
const CALM_EVERY_MS = 1000;
/** A scrubber on the move asks for tracks once it rests this long. */
const REST_MS = 180;

const clockWithSeconds = (t: number) => new Intl.DateTimeFormat(undefined, { hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false }).format(t);
const zoneName = (t: number) => new Intl.DateTimeFormat(undefined, { timeZoneName: 'short' }).formatToParts(t).find((p) => p.type === 'timeZoneName')?.value ?? '';

export class Past {
  readonly store = new Traffic();
  active = false;
  /** The moment on the map. */
  t = 0;
  playing = false;

  private hooks: PastHooks;
  private period: Period | null = null;
  private periodAt = 0;
  private speed: number = DEFAULT_PAST_SPEED;
  private box: Box | null = null;
  private oneIn = 1;
  private steps = new Map<number, Step>();
  /** What the map draws: the step of the moment, or the last one there was until it comes. */
  private shown: Step | null = null;
  private loading: AbortController | null = null;
  private failures = 0;
  private holdUntil = 0;
  private retry = 0;
  private rest = 0;
  private frame = 0;
  private lastFrame = 0;
  private lastDraw = 0;
  private hex: string | null = null;
  private leg: { id: string; track: LegTrack | null } | null = null;

  constructor(hooks: PastHooks) {
    this.hooks = hooks;
    this.store.wide = true;
    this.controls();
  }

  /** Shows the way in once the backend says there is something to play. One from before the route never does. */
  async offer(): Promise<Period | null> {
    if (this.period && Date.now() - this.periodAt < PERIOD_EVERY_MS) return this.period;
    this.asking ??= this.askPeriod();
    return this.asking;
  }
  private asking: Promise<Period | null> | null = null;

  private async askPeriod(): Promise<Period | null> {
    this.periodAt = Date.now();
    try {
      this.period = parsePeriod(await getJson(this.hooks.api, PERIOD_PATH)) ?? this.period;
    } catch {
      // Asked again the next time it is needed.
      this.periodAt = 0;
    }
    this.asking = null;
    $('#b-past').hidden = !this.period;
    this.paintRange();
    return this.period;
  }

  async enter(at: number, play: boolean, hex: string | null = null): Promise<boolean> {
    // At once, so that nothing live is asked for or shown while the period is on its way.
    if (!this.active) {
      this.active = true;
      this.t = at;
      document.body.classList.add('past');
      $('#past-bar').hidden = false;
      this.hooks.entered();
    }
    const period = await this.offer();
    if (!this.active) return false;
    if (!period) {
      this.leave();
      this.hooks.toast('This server has no recorded traffic to play back.');
      return false;
    }
    const t = nearest(period, at);
    if (Math.abs(t - at) > 60_000) this.hooks.toast(`Nothing is recorded for that moment. This is the nearest: ${localDay(t)}, ${localClock(t)}.`);
    if (!play && this.playing) this.stop();
    this.hex = null;
    if (hex) this.pick(hex);
    this.seek(t);
    if (play && !this.playing) this.toggle();
    this.hooks.announce(`Playback. The map shows ${localDay(t)}, ${localClock(t)}.`);
    return true;
  }

  leave() {
    if (!this.active) return;
    this.stop();
    this.active = false;
    this.loading?.abort();
    this.loading = null;
    window.clearTimeout(this.retry);
    window.clearTimeout(this.rest);
    this.steps.clear();
    this.shown = this.box = this.hex = this.leg = null;
    this.store.show([]);
    document.body.classList.remove('past');
    $('#past-bar').hidden = true;
    document.title = LIVE_TITLE;
    this.hooks.left();
    this.hooks.announce('Back to live.');
  }

  /** The map moved: ask again when the tracks held no longer serve what it shows. */
  viewMoved() {
    if (this.active) void this.load();
  }

  craft(hex: string): PastCraft | undefined {
    return this.store.get(hex) as PastCraft | undefined;
  }

  /** "1,204 aircraft at 14:05": the status line. */
  statusText(shown: number): string {
    const when = localClock(this.t);
    if (!this.shown) return this.failures ? 'The server is not answering. Trying again' : `Loading ${when}`;
    const n = `${shown.toLocaleString('en-US')} aircraft at ${when}, ${localDay(this.t)}`;
    return this.shown.oneIn > 1 ? `${n} · 1 in ${this.shown.oneIn} shown` : n;
  }

  // ---------- the clock

  private seek(t: number) {
    this.t = t;
    this.draw();
    window.clearTimeout(this.rest);
    this.rest = window.setTimeout(() => {
      void this.load();
      this.hooks.settled();
    }, this.shown ? REST_MS : 0);
  }

  private toggle() {
    if (this.playing) {
      this.stop();
      this.hooks.settled();
      return;
    }
    if (!this.period) return;
    // Play from the end starts the last quarter of an hour over.
    if (this.t >= this.period.to - 1000) this.seek(nearest(this.period, this.period.to - this.period.stepMs));
    this.playing = true;
    this.lastFrame = performance.now();
    this.paintPlay();
    const turn = (now: number) => {
      if (!this.playing || !this.period) return;
      this.frame = requestAnimationFrame(turn);
      const calm = this.hooks.reduced.matches;
      const since = now - this.lastFrame;
      if (since < (calm ? CALM_EVERY_MS : DRAW_EVERY_MS)) return;
      this.lastFrame = now;
      // A calm second is as long as four of the longest frames: a hidden tab is still not played through.
      for (let left = Math.min(since, calm ? CALM_EVERY_MS : MAX_FRAME_MS); left > 0; left -= MAX_FRAME_MS) {
        const next = playOn(this.period, this.t, left, this.speed, (from) => this.steps.has(from));
        this.t = next.t;
        if (next.state === 'jumped') this.hooks.toast(`Nothing was recorded for a while. On to ${localDay(next.t)}, ${localClock(next.t)}.`);
        if (next.state === 'ended') {
          this.stop();
          this.hooks.toast('This is the newest moment recorded.');
          this.hooks.settled();
          break;
        }
        if (next.state !== 'playing') break;
      }
      this.draw();
      void this.load();
    };
    this.frame = requestAnimationFrame(turn);
  }

  private stop() {
    const played = this.playing;
    this.playing = false;
    cancelAnimationFrame(this.frame);
    this.paintPlay();
    // The clock shows its seconds again.
    if (played) this.draw();
  }

  // ---------- the tracks

  private wanted(): number[] {
    const p = this.period!;
    const now = stepAt(p, this.t);
    if (!this.playing) return [now];
    // The next steps on the way, over a hole when there is one. Faster play looks further ahead.
    const out = [now];
    for (let next = now + p.stepMs; out.length <= (this.speed >= 240 ? 3 : 1) && next < p.to; next += p.stepMs) {
      const hole = holeAt(p, next);
      if (hole) next = stepAt(p, hole.to);
      if (next < p.to) out.push(next);
    }
    return out;
  }

  private view(): Box | null {
    const b = this.hooks.map()?.getBounds();
    return b ? { west: b.getWest(), south: b.getSouth(), east: b.getEast(), north: b.getNorth() } : null;
  }

  /** Asks for the first step that is wanted and not here, one request at a time. */
  private async load() {
    const view = this.view();
    if (!this.active || !this.period || !view || document.hidden) return;
    if (!this.box || staleBox(this.box, this.oneIn, view)) {
      this.box = boxFor(view);
      this.oneIn = 1;
      this.steps.clear();
      this.loading?.abort();
      this.loading = null;
    }
    const wanted = this.wanted();
    if (this.playing && Date.now() - this.periodAt > PERIOD_EVERY_MS) void this.offer();
    const from = wanted.find((s) => !this.steps.has(s));
    if (from === undefined || Date.now() < this.holdUntil) return;
    if (this.loading) {
      // A step nobody waits for any longer makes way for the one of the moment.
      if (this.loadingStep === from || this.steps.has(wanted[0]!)) return;
      this.loading.abort();
    }
    const control = new AbortController();
    this.loading = control;
    this.loadingStep = from;
    try {
      const step = parseStep(await getJson(this.hooks.api, playbackPath(from, this.box, this.oneIn), control.signal, true));
      if (control.signal.aborted) return;
      this.took(from, step);
    } catch (error) {
      if (control.signal.aborted) return;
      const status = error instanceof ApiError ? error.status : 0;
      // Nothing is held of that quarter of an hour: an empty map is the answer.
      if (status === 404) this.took(from, null);
      else {
        this.failures++;
        const after = error instanceof ApiError ? error.retryAfterS : null;
        this.holdUntil = Math.max(heldUntil(Date.now(), after), Date.now() + Math.min(30_000, 500 * 2 ** this.failures));
        window.clearTimeout(this.retry);
        this.retry = window.setTimeout(() => void this.load(), this.holdUntil - Date.now() + 20);
      }
    }
    if (this.loading === control) this.loading = null;
    this.paintNote();
    if (Date.now() >= this.holdUntil) void this.load();
  }
  private loadingStep = 0;

  private took(from: number, step: Step | null) {
    this.failures = 0;
    this.steps.set(from, step ?? { from, to: from + this.period!.stepMs, oneIn: 1, tracks: [], archive: null });
    this.oneIn = Math.max(this.oneIn, step?.oneIn ?? 1);
    if (this.steps.size > STEPS_KEPT) {
      const far = Array.from(this.steps.keys()).sort((a, b) => Math.abs(b - this.t) - Math.abs(a - this.t))[0]!;
      this.steps.delete(far);
    }
    this.draw();
  }

  /** Puts the moment on the map and in the bar. */
  private draw() {
    if (!this.period) return;
    const held = this.steps.get(stepAt(this.period, this.t));
    // The tracks of the last box stay on the map until those of the new one are here.
    this.shown = held ?? (this.shown && this.t >= this.shown.from && this.t <= this.shown.to ? this.shown : null);
    this.store.show(this.shown ? pastCrafts(this.shown, this.t) : []);
    this.hooks.map()?.triggerRepaint();
    const now = performance.now();
    // The words change a few times a second at most: more cannot be read.
    if (this.playing && now - this.lastDraw < 200) return;
    this.lastDraw = now;
    this.paintBar();
    this.paintPanel();
    this.hooks.drew();
  }

  // ---------- one aircraft

  pick(hex: string | null) {
    this.hex = hex;
    this.leg = null;
    this.hooks.open(hex);
    if (!hex) return;
    const craft = this.craft(hex);
    if (craft) this.hooks.announce(`${title(craft)} selected. ${altText(craft)}, ${speedText(craft)} at ${localClock(this.t)}.`);
    $('#pp-title').textContent = hex.toUpperCase();
    this.paintPanel();
  }

  /** The panel was closed or shows something else. */
  dropped() {
    this.hex = null;
    this.leg = null;
  }

  private async loadLeg(id: string) {
    this.leg = { id, track: null };
    this.hooks.trail([]);
    let track: LegTrack | null = null;
    try {
      track = parseLegTrack(await getJson(this.hooks.api, legPath(id)));
    } catch {
      // The panel shows what the moment says, without the flight around it.
    }
    if (!this.hex || this.leg?.id !== id) return;
    this.leg.track = track;
    this.hooks.trail(track?.points ?? []);
    this.paintPanel();
  }

  private paintPanel() {
    if (!this.hex) return;
    const craft = this.craft(this.hex);
    if (craft && craft.legId && this.leg?.id !== craft.legId) void this.loadLeg(craft.legId);
    const leg = this.leg?.track?.leg ?? null;
    const badge = $('#pp-badge');
    badge.textContent = craft ? 'Playback' : 'Not heard';
    $('#pp-when').textContent = craft ? `at ${localClock(this.t)}, ${localDay(this.t)}` : this.shown ? `at ${localClock(this.t)}, ${localDay(this.t)}: no receiver heard it then` : 'loading';
    if (craft) {
      $('#pp-title').textContent = title(craft);
      $('#pp-sub').textContent = [craft.type, KIND_LABEL[craft.kind], craft.source !== 'skytrace' && craft.source].filter(Boolean).join(' · ');
      $('#pp-strip').style.setProperty('--edge', altitudeCss(craft.alt));
    }
    const cell = (id: string, text: string) => ($(id).textContent = text);
    cell('#pp-alt', craft ? altText(craft) : '—');
    cell('#pp-gs', craft ? speedText(craft) : '—');
    cell('#pp-hdg', craft ? headingText(craft) : '—');
    cell('#pp-pos', craft ? `${craft.lat.toFixed(3)}, ${craft.lon.toFixed(3)}` : '—');
    cell('#pp-reg', craft?.reg || leg?.reg || '—');
    cell('#pp-hex', this.hex.toUpperCase());
    const facts = leg ? legFacts(leg, Date.now(), this.hooks.placeName) : [];
    const host = $('#pp-facts');
    const text = facts.map((f) => f.label + f.value).join('|');
    if (host.dataset.text !== text) {
      host.dataset.text = text;
      host.replaceChildren(...facts.map((f) => h('div', null, h('dt', { text: f.label }), h('dd', { text: f.value }))));
    }
    const flight = $<HTMLButtonElement>('#pp-flight');
    flight.disabled = !this.leg;
    flight.dataset.leg = this.leg?.id ?? '';
    this.hooks.archiveNote($('#pp-archive'), this.shown?.archive ?? null, !!craft && craft.source !== 'skytrace');
  }

  // ---------- the bar

  private paintBar() {
    // At a minute a second the seconds are a blur.
    const text = this.playing && this.speed >= 60 ? localClock(this.t) : clockWithSeconds(this.t);
    $('#past-clock').textContent = text;
    $('#past-day').textContent = `${localDay(this.t)} · ${zoneName(this.t)}`;
    document.title = `${localClock(this.t)}, ${localDay(this.t)} · Skytrace playback`;
    const day = dayOf(this.t);
    const scrub = $<HTMLInputElement>('#past-scrub');
    const minutes = Math.round((day.to - day.from) / 60_000);
    if (scrub.max !== String(minutes - 1)) scrub.max = String(minutes - 1);
    const at = String(Math.floor((this.t - day.from) / 60_000));
    if (scrub.value !== at) scrub.value = at;
    scrub.setAttribute('aria-valuetext', `${localClock(this.t)}, ${localDay(this.t)}`);
    if (scrub.dataset.day !== String(day.from)) {
      scrub.dataset.day = String(day.from);
      this.paintDay();
    }
    this.paintNote();
  }

  /** The scrubber's track: the part of the day that is recorded is lit. */
  private paintDay() {
    const p = this.period;
    if (!p) return;
    const day = dayOf(this.t);
    const pct = (t: number) => `${(((Math.max(day.from, Math.min(day.to, t)) - day.from) / (day.to - day.from)) * 100).toFixed(2)}%`;
    const dark = [{ from: day.from, to: p.from }, ...p.holes, { from: p.to, to: day.to }].filter((s) => s.to > day.from && s.from < day.to && s.to > s.from);
    let stops = 'var(--lit) 0%';
    for (const s of dark) stops += `, var(--lit) ${pct(s.from)}, var(--dark) ${pct(s.from)}, var(--dark) ${pct(s.to)}, var(--lit) ${pct(s.to)}`;
    $('#past-scrub').style.setProperty('--day', `linear-gradient(90deg, ${stops}, var(--lit) 100%)`);
    $<HTMLButtonElement>('#past-prev').disabled = day.from <= p.from;
    $<HTMLButtonElement>('#past-next').disabled = day.to >= p.to;
  }

  private paintNote() {
    const waiting = !!this.period && !this.steps.has(stepAt(this.period, this.t));
    $('#past-bar').dataset.waiting = String(waiting);
    const text = this.failures ? 'The server is not answering. Trying again.' : waiting ? 'Loading the tracks…' : sampleText(this.shown?.oneIn ?? 1);
    if ($('#past-note').textContent !== text) $('#past-note').textContent = text;
  }

  private paintPlay() {
    const button = $('#past-play');
    // The label says what the button does next, as the replay's does.
    button.textContent = this.playing ? 'Pause' : 'Play';
    button.dataset.playing = String(this.playing);
  }

  private paintRange() {
    const p = this.period;
    if (!p) return;
    $('#past-range').textContent = periodText(p);
    const date = $<HTMLInputElement>('#past-date');
    date.min = fieldsOf(p.from).date;
    date.max = fieldsOf(p.to - 1).date;
    if (this.active) this.paintDay();
  }

  /** Fills the fields of the popover when it opens: with the moment on the map, or an hour ago. */
  opening() {
    void this.offer().then((p) => {
      const at = this.active ? this.t : p ? nearest(p, Date.now() - HOUR_MS) : Date.now() - HOUR_MS;
      const f = fieldsOf(at);
      $<HTMLInputElement>('#past-date').value = f.date;
      $<HTMLInputElement>('#past-time').value = f.time;
    });
  }

  private controls() {
    const go = (at: number) => {
      $('#pop-past').hidden = true;
      $('#b-past').setAttribute('aria-expanded', 'false');
      void this.enter(at, true).then((ok) => ok && $('#past-play').focus({ preventScroll: true }));
    };
    $('#past-form').addEventListener('submit', (event) => {
      event.preventDefault();
      const at = momentOf($<HTMLInputElement>('#past-date').value, $<HTMLInputElement>('#past-time').value);
      if (at === null) this.hooks.toast('Choose a date and a time first.');
      else go(at);
    });
    for (const button of document.querySelectorAll<HTMLButtonElement>('#past-quick button')) button.addEventListener('click', () => go(Date.now() - Number(button.dataset.hours) * HOUR_MS));
    $('#past-play').addEventListener('click', () => this.toggle());
    $('#past-live').addEventListener('click', () => {
      this.leave();
      $('#b-past').focus({ preventScroll: true });
    });
    const scrub = $<HTMLInputElement>('#past-scrub');
    scrub.addEventListener('input', () => {
      if (!this.period) return;
      // Taking the scrubber takes the clock over.
      if (this.playing) this.stop();
      this.seek(nearest(this.period, dayOf(this.t).from + Number(scrub.value) * 60_000));
    });
    const day = (by: number) => {
      if (!this.period) return;
      const d = new Date(this.t);
      this.seek(nearest(this.period, new Date(d.getFullYear(), d.getMonth(), d.getDate() + by, d.getHours(), d.getMinutes(), d.getSeconds()).getTime()));
    };
    $('#past-prev').addEventListener('click', () => day(-1));
    $('#past-next').addEventListener('click', () => day(1));
    $('#past-speeds').append(...PAST_SPEEDS.map((speed) => {
      const input = h('input', { type: 'radio', name: 'past-speed', value: speed, checked: speed === this.speed });
      input.addEventListener('change', () => {
        if (input.checked) this.speed = speed;
      });
      return h('label', { title: speed === 1 ? 'As fast as it was' : speed < 60 ? `One second shows ${speed} seconds` : `One second shows ${speed / 60} ${speed === 60 ? 'minute' : 'minutes'}` }, input, h('span', { text: `${speed}×` }));
    }));
    // The space bar plays and stops, unless something that answers to it has the focus.
    window.addEventListener('keydown', (event) => {
      const at = event.target as HTMLElement;
      if (event.key !== ' ' || !this.active || !(at === document.body || at.tagName === 'CANVAS')) return;
      event.preventDefault();
      this.toggle();
    });
    document.addEventListener('visibilitychange', () => {
      if (this.active && !document.hidden) void this.load();
    });
    const root = document.documentElement.style;
    for (const [id, name] of [['#past-bar', '--past'], ['#panel', '--sheet']] as const) {
      const box = $(id);
      new ResizeObserver(() => root.setProperty(name, `${box.offsetHeight}px`)).observe(box);
    }
  }
}

const LIVE_TITLE = document.title;
