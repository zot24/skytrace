// The favourites on the page: the star on a panel, the list, the one request that asks about all starred
// aircraft, and the alerts. What is stored, what a row says and what is news are decided in stars.ts,
// starstate.ts and staralerts.ts. main.ts gives this the parts of the app it needs as a `Host`.

import './favourites.css';
import { $, h, s } from './dom.ts';
import { localClock } from './flight.ts';
import { ageText } from './format.ts';
import { lookupPath } from './geo.ts';
import { boardPath, newestFlightPath, newestLegsPath, parseBoard, parseCallsignLegs, parseLegs, type AirportBoard, type Leg, type Place } from './legs.ts';
import { nextDelay, waitBefore } from './poll.ts';
import type { Airport } from './search.ts';
import { alertText, BOOK_KEY, checkAircraft, formatBook, NO_BOOK, parseBook, sightOf, type Book, type Memory, type StarEvent } from './staralerts.ts';
import { STAR_LIMIT, starId, Stars, type Star, type StarKind } from './stars.ts';
import { aircraftNow, airportNow, flightNow, wantsLeg, type Say, type StarState } from './starstate.ts';
import { parseLookup, type Craft } from './traffic.ts';

/** What the open panel is about, when it can be starred. */
export type Subject = { kind: StarKind; id: string; name: () => string };

export type Host = {
  /** Simulated traffic: the backend is asked nothing. */
  idle: boolean;
  /** One GET. Null for a route this backend does not have; throws when it did not answer. */
  ask: <T>(path: string, parse: (body: unknown) => T | null) => Promise<T | null>;
  /** Until when the backend asked for no requests. */
  held: () => number;
  /** "BCN · Barcelona". */
  place: (p: Place) => string;
  airport: (icao: string) => Airport | undefined;
  toast: (text: string) => void;
  announce: (text: string) => void;
  /** Opens or closes the list. */
  toggle: () => void;
  openAircraft: (hex: string) => void;
  openLeg: (id: string) => void;
  openFlight: (callsign: string) => void;
  openAirport: (icao: string) => void;
  /** The starred aircraft, for the map. */
  starred: (hexes: ReadonlySet<string>) => void;
};

const EVERY_MS = 60_000;
/** In a background tab, and only with alerts on. */
const HIDDEN_EVERY_MS = 3 * 60_000;
const FRESH_MS = 15_000;
/** What one request cannot answer for all is read per favourite, while the list is open. */
const DETAIL_EVERY_MS = 5 * 60_000;
const DETAIL_GAP_MS = 250;
/** With no tab checking for this long the page was closed, and what happened meanwhile is not told. */
const CLOSED_MS = 10 * 60_000;
const LOCK = 'skytrace.favourites';
const KINDS: [StarKind, string][] = [['aircraft', 'Aircraft'], ['flight', 'Flight numbers'], ['airport', 'Airports']];

type Permission = 'granted' | 'default' | 'denied' | 'insecure' | 'none';
const WHY: Record<Exclude<Permission, 'granted'>, string> = {
  default: 'notifications were not allowed',
  denied: 'notifications are blocked for this site in the browser',
  insecure: 'browsers allow notifications only on a page opened over https',
  none: 'this browser has no notifications for web pages',
};

type Row = { item: HTMLLIElement; open: HTMLButtonElement; drop: HTMLButtonElement; name: HTMLElement; type: HTMLElement; now: HTMLElement };
type Reading = { at: number; fails: number; phase: string };

const keyOf = (star: Pick<Star, 'kind' | 'id'>) => `${star.kind}/${star.id}`;
const setText = (node: HTMLElement, text: string) => {
  if (node.textContent !== text) node.textContent = text;
};

export class Favourites {
  private host: Host;
  private stars = new Stars(() => localStorage);
  private subject: Subject | null = null;
  private listOpen = false;

  private crafts = new Map<string, Craft | null>();
  private legs = new Map<string, Leg | null>();
  private boards = new Map<string, AirportBoard | null>();
  private readings = new Map<string, Reading>();
  private reading = false;
  private detailFailures = 0;
  private detailsFrom = 0;

  private timer = 0;
  private asking = false;
  private askAgain = false;
  private failures = 0;
  private requestAt = 0;
  private lastOk = 0;

  private book: Book = NO_BOOK;
  /** An aircraft whose flights did not bear out what its row shows is asked about again, a minute later each time up to five. */
  private doubts = new Map<string, { tries: number; at: number }>();
  private cards = new Map<string, HTMLElement>();

  private rows = new Map<string, Row>();
  private gone = new Map<string, { star: Star; item: HTMLLIElement }>();
  private sections = new Map<StarKind, { box: HTMLElement; count: HTMLElement; list: HTMLUListElement }>();

  constructor(host: Host) {
    this.host = host;
    this.book = this.readBook();
    if (Date.now() - this.book.checkedAt > CLOSED_MS) this.writeBook(NO_BOOK);
    this.stars.onChange(() => this.changed());
    $('#star').addEventListener('click', () => this.press());
    $('#b-favs').addEventListener('click', () => this.host.toggle());
    $('#fv-switch').addEventListener('click', () => this.switchAlerts());
    window.addEventListener('storage', (event) => event.storageArea === storageOrNull() && this.stars.stored(event.key));
    document.addEventListener('visibilitychange', () => (document.hidden ? this.schedule(HIDDEN_EVERY_MS) : this.refresh()));
    window.addEventListener('online', () => {
      this.failures = 0;
      this.schedule(0);
    });
    navigator.serviceWorker?.addEventListener('message', (event) => {
      const data = event.data as { type?: unknown; hex?: unknown } | null;
      if (data?.type === 'open-aircraft' && typeof data.hex === 'string' && starId('aircraft', data.hex)) this.host.openAircraft(data.hex);
    });
    window.setInterval(() => {
      if (!this.listOpen || document.hidden) return;
      this.paint();
      void this.readDetails();
    }, 5_000);
    this.changed();
  }

  /** The panel shows something else: whether that is the list, and what its star is about. */
  shown(list: boolean, subject: Subject | null) {
    this.subject = !this.host.idle && subject && starId(subject.kind, subject.id) ? subject : null;
    this.paintStar();
    // The panel's views share one scrolled box. What a row far down the list opens starts at its top.
    $('#panel-body').scrollTop = 0;
    if (list === this.listOpen) return;
    this.listOpen = list;
    this.gone.clear();
    if (!list) return;
    this.paint();
    this.refresh();
    void this.readDetails();
  }

  // ---------- the star on a panel

  private press() {
    const subject = this.subject;
    if (!subject) return;
    if (this.stars.has(subject.kind, subject.id)) {
      const star = this.stars.remove(subject.kind, subject.id);
      this.host.toast(`${star?.name ?? subject.id} removed from favourites.`);
      return;
    }
    const added = this.stars.add(subject.kind, subject.id, subject.name());
    const name = this.stars.list(subject.kind).find((star) => star.id === starId(subject.kind, subject.id))?.name ?? subject.id;
    if (added === 'full') this.host.toast(`The list is full: it holds ${STAR_LIMIT} favourites. Remove one to add another.`);
    else if (added === 'added') this.host.toast(this.stars.kept ? `${name} added to favourites.` : `${name} added to favourites until this page is closed: the browser lets it store nothing.`);
  }

  private paintStar() {
    const button = $<HTMLButtonElement>('#star');
    const subject = this.subject;
    button.hidden = !subject;
    $('#panel').classList.toggle('can-star', !!subject);
    if (!subject) return;
    const on = this.stars.has(subject.kind, subject.id);
    const name = subject.name() || subject.id.toUpperCase();
    button.setAttribute('aria-pressed', String(on));
    button.setAttribute('aria-label', `Favourite: ${name}`);
    button.title = on ? `Remove ${name} from favourites` : `Add ${name} to favourites`;
  }

  /** This tab or another one changed the favourites. */
  private changed() {
    const aircraft = this.stars.list('aircraft').map((star) => star.id);
    this.host.starred(new Set(aircraft));
    this.paintStar();
    this.paint();
    // Ask now about one that was just starred, or when nothing was asked before. Otherwise the minute goes on.
    if (!this.wanted() || (!this.timer && !this.asking) || aircraft.some((hex) => !this.crafts.has(hex))) this.schedule(0);
    void this.readDetails();
  }

  // ---------- one request for all

  private addresses(): string[] {
    const out = new Set(this.stars.list('aircraft').map((star) => star.id));
    // The aircraft on a starred flight number now, for its height and speed.
    if (this.listOpen) {
      for (const star of this.stars.list('flight')) {
        const leg = this.legs.get(keyOf(star));
        if (leg?.status === 'airborne' && starId('aircraft', leg.hex)) out.add(leg.hex);
      }
    }
    return [...out];
  }

  /** Only the list and the alerts use the answer. In a background tab only an alert that can be seen there does. */
  private wanted(): boolean {
    if (this.host.idle || !this.addresses().length) return false;
    if (document.hidden) return this.stars.alerts && permission() === 'granted';
    return this.stars.alerts || this.listOpen;
  }

  private schedule(ms: number) {
    window.clearTimeout(this.timer);
    this.timer = 0;
    if (!this.wanted()) return;
    // The answer on its way sets the next one, which is at once when this asks for that.
    if (this.asking) {
      this.askAgain ||= ms === 0;
      return;
    }
    this.timer = window.setTimeout(() => void this.poll(), waitBefore(ms, Date.now(), this.requestAt, this.failures, this.host.held()));
  }

  /** Someone looks at it again: ask now, unless the answer is a few seconds old. */
  private refresh() {
    if (!this.asking) this.schedule(Math.max(0, this.lastOk + FRESH_MS - Date.now()));
  }

  private async poll() {
    this.timer = 0;
    if (!this.wanted()) return;
    if (!document.hidden) return this.askAll();
    // Several tabs in the background: one of them asking is enough for the alerts. Browsers wake them in the same
    // moment, so the one that gets the lock asks and the others wait for their next turn.
    const turn = async (mine: boolean) => {
      if (mine && Date.now() - this.readBook().checkedAt > HIDDEN_EVERY_MS - FRESH_MS) await this.askAll();
      else this.schedule(HIDDEN_EVERY_MS);
    };
    if (navigator.locks) await navigator.locks.request(`${LOCK}.ask`, { ifAvailable: true }, (lock) => turn(lock !== null));
    else await turn(true);
  }

  private async askAll() {
    if (this.asking) return;
    const hexes = this.addresses();
    this.asking = true;
    this.requestAt = Date.now();
    try {
      const got = await this.host.ask(lookupPath(hexes), (body) => {
        const now = Date.now();
        const server = (body as { now?: unknown } | null)?.now;
        return typeof server === 'number' ? { crafts: parseLookup(body, now), offset: server - now } : null;
      });
      if (!got) throw new Error('not a reply');
      const seen = new Map<string, Craft | null>(hexes.map((hex) => [hex, null]));
      for (const craft of got.crafts) if (seen.has(craft.hex)) seen.set(craft.hex, craft);
      this.crafts = seen;
      this.failures = 0;
      this.lastOk = Date.now();
      await this.check(seen, got.offset).catch(() => undefined);
    } catch {
      this.failures++;
    }
    this.asking = false;
    this.paint();
    void this.readDetails();
    const every = document.hidden ? HIDDEN_EVERY_MS : EVERY_MS;
    const again = this.askAgain;
    this.askAgain = false;
    this.schedule(again ? 0 : this.failures && !document.hidden ? nextDelay(this.failures, every) : every);
  }

  // ---------- what that request cannot answer

  /**
   * Where a flying aircraft is going, when a silent one was last heard, a flight number's newest flight and an
   * airport's counts each have a route of their own and none answers for several. They are read one after
   * the other while the list is open, each at most every five minutes unless the aircraft took off or landed.
   */
  private async readDetails() {
    if (this.reading) return;
    this.reading = true;
    while (this.listOpen && !document.hidden && !this.host.idle && Date.now() >= Math.max(this.host.held(), this.detailsFrom)) {
      const star = this.stars.list().find((one) => this.due(one));
      if (!star) break;
      const key = keyOf(star);
      const reading: Reading = { at: Date.now(), fails: 0, phase: this.phase(star) };
      try {
        if (star.kind === 'aircraft') await this.newest(star.id);
        else if (star.kind === 'flight') {
          const found = await this.host.ask(newestFlightPath(star.id), parseCallsignLegs);
          if (found) this.legs.set(key, found.legs[0] ?? null);
        }
        else this.boards.set(key, await this.host.ask(boardPath(star.id, 1), parseBoard));
        this.detailFailures = 0;
      } catch {
        reading.fails = (this.readings.get(key)?.fails ?? 0) + 1;
        // A server in trouble is not asked about the next one at once.
        this.detailFailures++;
        this.detailsFrom = Date.now() + nextDelay(this.detailFailures, 0);
      }
      this.readings.set(key, reading);
      this.paint();
      // A flight number's aircraft is known now: its height is in the request for all.
      if (star.kind === 'flight' && this.addresses().some((hex) => !this.crafts.has(hex))) this.schedule(0);
      await new Promise((done) => window.setTimeout(done, DETAIL_GAP_MS));
    }
    this.reading = false;
  }

  private phase(star: Star): string {
    const leg = this.legs.get(keyOf(star));
    const craft = this.crafts.get(star.kind === 'flight' && leg?.status === 'airborne' ? leg.hex : star.id);
    return craft ? (craft.ground ? 'ground' : 'air') : 'quiet';
  }

  private due(star: Star): boolean {
    if (star.kind === 'aircraft' && !wantsLeg(this.crafts.get(star.id))) return false;
    const last = this.readings.get(keyOf(star));
    if (!last) return true;
    const age = Date.now() - last.at;
    if (last.fails) return age > Math.min(DETAIL_EVERY_MS, 30_000 * 2 ** (last.fails - 1));
    const phase = this.phase(star);
    // It took off or landed since. A flight number's aircraft is only known by the reading itself, so there only a landing is.
    const changed = last.phase !== phase && (star.kind === 'aircraft' || phase === 'ground');
    return age > DETAIL_EVERY_MS || (changed && age > 30_000);
  }

  /** The newest flights of an aircraft. Null when this backend keeps none. */
  private async newest(hex: string): Promise<Leg[] | null> {
    const legs = await this.host.ask(newestLegsPath(hex), parseLegs);
    if (legs) this.legs.set(`aircraft/${hex}`, legs.find((leg) => !leg.source) ?? null);
    return legs;
  }

  // ---------- alerts

  private switchAlerts() {
    const on = !this.stars.alerts;
    // What was known before the switch would make news of what happened before it.
    this.writeBook(NO_BOOK);
    this.doubts.clear();
    this.stars.setAlerts(on);
    // The one place that asks for the permission: a click on the switch.
    if (on && permission() === 'default') {
      // An older Safari gives no promise.
      void Promise.resolve(Notification.requestPermission()).catch(() => undefined).then(() => this.paint());
    }
    this.schedule(0);
  }

  /** Compares the reply with the last one, and tells what the flights say happened in between. */
  private async check(crafts: Map<string, Craft | null>, offset: number) {
    if (!this.stars.alerts) return;
    const run = async () => {
      const before = this.readBook();
      const aircraft: Record<string, Memory> = {};
      const events: StarEvent[] = [];
      for (const { id: hex } of this.stars.list('aircraft')) {
        const known = before.aircraft[hex];
        const craft = crafts.get(hex);
        if (craft === undefined) {
          if (known) aircraft[hex] = known;
          continue;
        }
        const sight = craft && sightOf(craft, offset);
        const now = Date.now() + offset;
        let step = checkAircraft(known, sight, undefined, now);
        const doubt = this.doubts.get(hex);
        if (step.ask && Date.now() >= (doubt?.at ?? 0)) {
          const legs = await this.newest(hex).catch(() => null);
          step = checkAircraft(known, sight, legs, now);
          const tries = (doubt?.tries ?? 0) + 1;
          if (legs && step.memory === known) this.doubts.set(hex, { tries, at: Date.now() + Math.min(5, tries) * 60_000 - 5_000 });
          else this.doubts.delete(hex);
        } else if (!step.ask) this.doubts.delete(hex);
        aircraft[hex] = step.memory;
        if (step.event) events.push(step.event);
      }
      // Switched off while the flights were read.
      if (!this.stars.alerts) return;
      this.writeBook({ checkedAt: Date.now(), aircraft });
      for (const event of events) this.tell(event);
    };
    // One tab at a time, each reading what the one before it wrote: an event is told once.
    if (navigator.locks) await navigator.locks.request(LOCK, run);
    else await run();
  }

  private readBook(): Book {
    const storage = this.stars.kept ? storageOrNull() : null;
    try {
      return storage ? parseBook(storage.getItem(BOOK_KEY)) : this.book;
    } catch {
      return this.book;
    }
  }

  private writeBook(book: Book) {
    this.book = book;
    try {
      storageOrNull()?.setItem(BOOK_KEY, formatBook(book));
    } catch {
      // It is kept in memory: this tab still tells an event once.
    }
  }

  private tell(event: StarEvent) {
    const text = alertText(event, (p) => this.city(p), (ms) => localClock(ms));
    const { hex } = event.leg;
    const may = permission();
    if (may !== 'granted') return this.card(hex, text, `Shown here because ${WHY[may]}.`);
    void this.notify(hex, text).then((shown) => shown || this.card(hex, text, 'Shown here because the browser did not take the notification.'));
  }

  /** "Barcelona (BCN)", as the Android app names a place in an alert. */
  private city(p: Place): string {
    const airport = this.host.airport(p.icao);
    if (!airport) return p.name || p.iata || p.icao;
    return `${airport.city || airport.name} (${p.iata || p.icao})`;
  }

  private async notify(hex: string, { title, body }: { title: string; body: string }): Promise<boolean> {
    // One per aircraft: its landing takes the place of its take-off.
    const options = { body, tag: `skytrace-${hex}`, renotify: true, icon: `${import.meta.env.BASE_URL}icon-192.png`, data: { hex } };
    try {
      const shown = new Notification(title, options);
      shown.onclick = () => {
        window.focus();
        shown.close();
        this.host.openAircraft(hex);
      };
      return true;
    } catch {
      // Chrome on Android shows one only through the service worker.
    }
    try {
      const worker = await navigator.serviceWorker?.getRegistration();
      if (!worker) return false;
      await worker.showNotification(title, options);
      return true;
    } catch {
      return false;
    }
  }

  private card(hex: string, { title, body }: { title: string; body: string }, why: string) {
    this.cards.get(hex)?.remove();
    const close = () => {
      card.remove();
      this.cards.delete(hex);
      const next = [...this.cards.values()].at(-1)?.querySelector<HTMLElement>('.dismiss') ?? $('#b-favs');
      next.focus({ preventScroll: true });
    };
    const card = h(
      'div',
      { class: 'star-card', 'data-hex': hex },
      h('h2', null, starIcon(), h('span', { text: title })),
      h('p', { text: body }),
      h('p', { class: 'why', text: why }),
      h(
        'div',
        { class: 'star-card-actions' },
        h('button', { type: 'button', text: 'Open', 'aria-label': `Open: ${title}`, onclick: () => (close(), this.host.openAircraft(hex)) }),
        h('button', { type: 'button', class: 'dismiss', text: 'Dismiss', 'aria-label': `Dismiss: ${title}`, onclick: close }),
      ),
    );
    this.cards.set(hex, card);
    $('#star-cards').prepend(card);
    this.host.announce(`${title}. ${body}`);
  }

  // ---------- the list

  private paint() {
    if (!this.listOpen) return;
    for (const [key, { star }] of this.gone) if (this.stars.has(star.kind, star.id)) this.gone.delete(key);
    const stars = this.stars.list();
    const all = [...stars, ...[...this.gone.values()].map((g) => g.star)].sort((a, b) => a.at - b.at);
    const say: Say = { now: Date.now(), clock: localClock, place: this.host.place };

    const boxes: HTMLElement[] = [];
    for (const [kind, heading] of KINDS) {
      const mine = all.filter((star) => star.kind === kind);
      if (!mine.length) continue;
      let section = this.sections.get(kind);
      if (!section) {
        const count = h('span', { class: 'count' });
        const list = h('ul', { class: 'favs', 'aria-label': heading });
        section = { box: h('div', null, h('h3', null, heading, count), list), count, list };
        this.sections.set(kind, section);
      }
      setText(section.count, String(mine.filter((star) => !this.gone.has(keyOf(star))).length));
      place(section.list, mine.map((star) => this.gone.get(keyOf(star))?.item ?? this.row(star, say)));
      boxes.push(section.box);
    }
    for (const key of this.rows.keys()) if (!stars.some((star) => keyOf(star) === key)) this.rows.delete(key);
    if (!boxes.length) boxes.push(this.empty());
    place($('#fv-rows'), boxes);

    const asked = stars.some((star) => star.kind === 'aircraft');
    const age = this.lastOk ? ageText(Date.now() - this.lastOk) : '';
    setText($('#fv-age'), !asked || this.host.idle ? '' : this.failures ? (age ? `could not be updated · read ${age}` : 'could not be read') : age && `read ${age}`);
    setText($('#fv-note'), this.stars.kept
      ? `Kept in this browser only, up to ${STAR_LIMIT}: there are no accounts, and clearing this site's data clears the list. To say what each is doing, the page asks the Skytrace server about its address, flight number or airport code, and sends nothing else.`
      : 'This browser lets the page store nothing, as in some private windows or when its storage is full. These favourites last until this page is closed.');
    this.paintSwitch(stars);
  }

  private emptyBox: HTMLElement | null = null;
  private empty(): HTMLElement {
    this.emptyBox ??= h(
      'div',
      { class: 'fv-empty' },
      starIcon(),
      h('p', null, h('b', { text: 'No favourites yet' })),
      h('p', { text: 'Open an aircraft, a flight number or an airport, and press the star at the top right of its panel. It is then listed here with what it is doing now, and a starred aircraft carries a star on the map.' }),
    );
    return this.emptyBox;
  }

  private row(star: Star, say: Say): HTMLLIElement {
    const key = keyOf(star);
    let row = this.rows.get(key);
    if (!row) {
      const name = h('b');
      const type = h('span', { class: 'fav-type' });
      const now = h('span', { class: 'fav-now' });
      const open = h('button', { type: 'button', class: 'fav-open', onclick: () => this.open(star) }, h('i', { class: 'fav-mark', 'aria-hidden': 'true' }), h('span', { class: 'fav-name' }, name, type), now);
      const drop = h('button', { type: 'button', class: 'fav-drop', onclick: () => this.drop(star) }, s('svg', { viewBox: '0 0 24 24', 'aria-hidden': 'true' }, s('path', { d: 'm7 7 10 10M17 7 7 17' })));
      row = { item: h('li', { 'data-key': key }, open, drop), open, drop, name, type, now };
      this.rows.set(key, row);
    }
    const craft = this.crafts.get(star.id);
    const name = (star.kind === 'aircraft' && craft?.reg) || star.name;
    const state = this.state(star, say);
    setText(row.name, name);
    setText(row.type, star.kind === 'aircraft' ? craft?.type || '' : star.kind === 'airport' && !star.name.includes(star.id) ? star.id : '');
    setText(row.now, state.text);
    row.item.dataset.state = state.state;
    row.drop.setAttribute('aria-label', `Remove ${name} from favourites`);
    row.drop.title = `Remove ${name}`;
    return row.item;
  }

  private state(star: Star, say: Say): StarState {
    const key = keyOf(star);
    const failed: StarState = { state: 'wait', text: 'The server did not answer. It is asked again shortly.' };
    if (star.kind === 'aircraft') {
      const craft = this.crafts.get(star.id);
      return craft === undefined && this.failures ? failed : aircraftNow(craft, this.legs.get(key), say);
    }
    const reading = this.readings.get(key);
    const fails = reading?.fails ?? 0;
    if (star.kind === 'airport') return this.boards.has(key) || !fails ? airportNow(this.boards.get(key)) : failed;
    const leg = this.legs.get(key);
    if (leg === undefined && reading) return fails ? failed : { state: 'quiet', text: 'This server keeps no flight history' };
    return flightNow(leg, leg ? this.crafts.get(leg.hex) : undefined, say);
  }

  private open(star: Star) {
    if (star.kind === 'flight') return this.host.openFlight(star.id);
    if (star.kind === 'airport') return this.host.openAirport(star.id);
    // Nobody hears it: its last flight is what there is to see.
    const leg = this.legs.get(keyOf(star));
    if (this.crafts.get(star.id) === null && leg) this.host.openLeg(leg.id);
    else this.host.openAircraft(star.id);
  }

  private drop(star: Star) {
    const key = keyOf(star);
    const name = this.rows.get(key)?.name.textContent || star.name;
    const undo = h('button', { type: 'button', class: 'fav-undo', text: 'Undo', 'aria-label': `Undo: keep ${name}`, onclick: () => this.undo(star) });
    this.gone.set(key, { star, item: h('li', { class: 'gone', 'data-key': key }, h('span', { text: `${name} removed.` }), undo) });
    this.stars.remove(star.kind, star.id);
    this.host.announce(`${name} removed from favourites. Undo is available.`);
    undo.focus({ preventScroll: true });
  }

  private undo(star: Star) {
    if (this.stars.restore(star) === 'full') return this.host.toast(`The list is full: it holds ${STAR_LIMIT} favourites.`);
    this.host.announce(`${star.name} is a favourite again.`);
    this.rows.get(keyOf(star))?.open.focus({ preventScroll: true });
  }

  private paintSwitch(stars: Star[]) {
    const on = this.stars.alerts;
    const may = permission();
    $('#fv-alerts').hidden = !on && !stars.length;
    $('#fv-switch').setAttribute('aria-checked', String(on));
    let text: string;
    if (!on) text = 'Off. Switch on to be told when a starred aircraft takes off or lands, while Skytrace is open in a tab.';
    else if (!stars.some((star) => star.kind === 'aircraft')) text = 'On. Star an aircraft to get alerts for it. Flight numbers and airports have none.';
    else if (may === 'granted') text = 'On, as notifications of this browser, while Skytrace is open in a tab. Not when it is closed.';
    else text = `On, but shown only inside this page: ${WHY[may]}.${may === 'default' ? ' Switch off and on to be asked again.' : ''}`;
    setText($('#fv-alerts-note'), text);
    $('#fv-pace').hidden = !on && !stars.length;
    setText($('#fv-pace'), `Alerts come from this page, not from a server: it checks once a minute while you look at it, ${on && may !== 'granted' ? 'not in a background tab' : 'every 3 minutes in a background tab'}, and never when it is closed or the device sleeps.`);
  }
}

function permission(): Permission {
  if (!('Notification' in window)) return 'none';
  if (Notification.permission !== 'granted' && !window.isSecureContext) return 'insecure';
  return Notification.permission;
}

/** Reading `localStorage` throws where the browser blocks it. */
function storageOrNull(): Storage | null {
  try {
    return localStorage;
  } catch {
    return null;
  }
}

function starIcon(): SVGElement {
  return s('svg', { class: 'star-icon', viewBox: '0 0 24 24', 'aria-hidden': 'true' }, s('path', { d: 'm12 3.2 2.7 5.6 6.1.8-4.5 4.3 1.1 6.1-5.4-3-5.4 3 1.1-6.1-4.5-4.3 6.1-.8z' }));
}

/** Puts `nodes` in `host` when they are not there already, and keeps the focus where it was. */
function place(host: HTMLElement, nodes: HTMLElement[]) {
  if (host.children.length === nodes.length && nodes.every((node, i) => host.children[i] === node)) return;
  const focused = document.activeElement;
  host.replaceChildren(...nodes);
  if (focused instanceof HTMLElement && focused !== document.activeElement && host.contains(focused)) focused.focus({ preventScroll: true });
}
