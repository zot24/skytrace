import { ApiError, getJson } from './api.ts';
import { $, h } from './dom.ts';
import { ageText, altText, title } from './format.ts';
import { fallbackPaths, flightNumberLike, hitsFromLookups, hitsFromSearch, searchable, searchAirports, searchKey, searchPath, type AircraftHit, type Airport } from './search.ts';
import type { Craft } from './traffic.ts';

type Option = { kind: 'aircraft'; hit: AircraftHit } | { kind: 'airport'; airport: Airport } | { kind: 'callsign'; callsign: string };
type Handlers = { aircraft: (craft: Craft) => void; airport: (airport: Airport) => void; callsign: (callsign: string) => void };

/** The search field: a combobox over aircraft the backend holds and the airports bundled with the app. */
export class SearchBox {
  private input = $<HTMLInputElement>('#q');
  private list = $<HTMLUListElement>('#hits');
  private status = $('#search-status');
  private options: Option[] = [];
  private active = -1;
  private hits: AircraftHit[] = [];
  private seq = 0;
  private timer = 0;
  private pending = false;
  /** Set once the backend answers 404 for `/v1/search`: it is older, and only exact lookups work. */
  private exactOnly = false;

  private api: string;
  private airports: () => Airport[];
  private on: Handlers;
  /** True when the backend keeps the flights flown under a callsign, so a flight number can be offered. */
  private history: () => boolean;

  constructor(api: string, airports: () => Airport[], on: Handlers, history: () => boolean) {
    this.api = api;
    this.airports = airports;
    this.on = on;
    this.history = history;
    const form = $<HTMLFormElement>('#search');
    form.addEventListener('submit', (event) => {
      event.preventDefault();
      this.choose(this.options[this.active >= 0 ? this.active : 0]);
    });
    this.input.addEventListener('input', () => this.changed());
    this.input.addEventListener('focus', () => this.input.value.trim().length >= 2 && this.render());
    this.input.addEventListener('keydown', (event) => this.key(event));
    document.addEventListener('pointerdown', (event) => {
      if (!form.contains(event.target as Node)) this.close();
    });
    form.addEventListener('focusout', (event) => {
      if (!form.contains(event.relatedTarget as Node | null)) window.setTimeout(() => !form.contains(document.activeElement) && this.close(), 0);
    });
  }

  /** Aircraft matching `text`, from `/v1/search` or, on a backend without it, exact lookups. */
  async remote(text: string): Promise<AircraftHit[]> {
    if (!searchable(text)) return [];
    if (!this.exactOnly) {
      try {
        return hitsFromSearch(await getJson(this.api, searchPath(text)), Date.now());
      } catch (error) {
        if (!(error instanceof ApiError) || error.status !== 404) throw error;
        this.exactOnly = true;
      }
    }
    const bodies = await Promise.all(fallbackPaths(text).map((path) => getJson(this.api, path).catch(() => null)));
    return hitsFromLookups(bodies, Date.now());
  }

  private changed() {
    const text = this.input.value;
    const mine = ++this.seq;
    window.clearTimeout(this.timer);
    this.hits = [];
    this.active = -1;
    this.pending = searchable(text) && (!this.exactOnly || fallbackPaths(text).length > 0);
    this.render();
    if (!this.pending) return;
    // Exact lookups cost up to three requests a query, so they wait for a longer pause in typing.
    this.timer = window.setTimeout(async () => {
      let hits: AircraftHit[] = [];
      try {
        hits = await this.remote(text);
      } catch {
        hits = [];
      }
      if (mine !== this.seq) return;
      this.hits = hits;
      this.pending = false;
      this.render();
    }, this.exactOnly ? 650 : 280);
  }

  private render() {
    const text = this.input.value.trim();
    if (text.length < 2) return this.close();
    const airports = searchAirports(this.airports(), text, 5);
    const flightNumber = this.history() && flightNumberLike(text) ? searchKey(text) : '';
    this.options = [
      ...this.hits.map((hit): Option => ({ kind: 'aircraft', hit })),
      ...(flightNumber ? [{ kind: 'callsign', callsign: flightNumber } satisfies Option] : []),
      ...airports.map((airport): Option => ({ kind: 'airport', airport })),
    ];
    if (this.active >= this.options.length) this.active = -1;
    const rows: HTMLElement[] = [];
    let i = 0;
    const option = (label: string, detail: string, tag: string) => {
      const id = `hit-${i}`;
      const index = i++;
      const li = h('li', { id, role: 'option', 'aria-selected': String(index === this.active) }, h('b', { text: label }), h('span', { text: detail }), h('i', { text: tag }));
      li.addEventListener('pointerdown', (event) => event.preventDefault());
      li.addEventListener('click', () => this.choose(this.options[index]));
      rows.push(li);
    };
    if (this.hits.length || this.pending) rows.push(h('li', { role: 'presentation', class: 'group', text: 'Aircraft' }));
    for (const { craft, state, ageS, via } of this.hits) {
      const where = state === 'parked' ? 'parked' : state === 'estimated' ? `estimated position · last heard ${ageText(ageS * 1000)}` : state === 'quiet' ? `last heard ${ageText(ageS * 1000)}` : altText(craft);
      option(title(craft), [craft.reg !== title(craft) ? craft.reg : '', craft.type, where, via ? `flight ${via}` : ''].filter(Boolean).join(' · '), state);
    }
    if (this.pending) rows.push(h('li', { role: 'presentation', class: 'hint', text: 'Searching…' }));
    if (flightNumber) {
      rows.push(h('li', { role: 'presentation', class: 'group', text: 'Flight number' }));
      option(flightNumber, 'Its flights over the last 30 days', 'history');
    }
    if (airports.length) rows.push(h('li', { role: 'presentation', class: 'group', text: 'Airports' }));
    for (const a of airports) option(a.iata || a.icao, [a.name, a.city].filter(Boolean).join(' · '), a.iata ? a.icao : '');
    if (!this.options.length && !this.pending) rows.push(h('li', { role: 'presentation', class: 'hint', text: `Nothing found for “${text}”.` }));
    if (this.exactOnly && !this.pending) {
      rows.push(h('li', { role: 'presentation', class: 'hint', text: 'This server finds aircraft by whole callsign, registration or hex code, and only while they are flying.' }));
    }
    this.list.replaceChildren(...rows);
    this.list.hidden = false;
    this.input.setAttribute('aria-expanded', 'true');
    this.mark();
    if (!this.pending) this.status.textContent = this.options.length ? `${this.options.length} results. Use the arrow keys to choose.` : 'No results.';
  }

  private mark() {
    const id = this.active >= 0 ? `hit-${this.active}` : '';
    for (const li of this.list.querySelectorAll('[role="option"]')) li.setAttribute('aria-selected', String(li.id === id));
    if (id) {
      this.input.setAttribute('aria-activedescendant', id);
      document.getElementById(id)?.scrollIntoView({ block: 'nearest' });
    } else this.input.removeAttribute('aria-activedescendant');
  }

  private key(event: KeyboardEvent) {
    if (event.key === 'Escape') {
      if (!this.list.hidden) {
        event.stopPropagation();
        this.close();
      } else if (this.input.value) {
        this.input.value = '';
      } else this.input.blur();
      return;
    }
    if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
    event.preventDefault();
    if (this.list.hidden) this.render();
    const n = this.options.length;
    if (!n) return;
    if (this.active < 0) this.active = event.key === 'ArrowDown' ? 0 : n - 1;
    else this.active = (this.active + (event.key === 'ArrowDown' ? 1 : n - 1)) % n;
    this.mark();
  }

  private choose(option: Option | undefined) {
    if (!option) return;
    // Drop any reply still on its way, or it would open the list again.
    this.seq++;
    window.clearTimeout(this.timer);
    this.pending = false;
    this.close();
    this.input.blur();
    if (option.kind === 'aircraft') {
      this.input.value = title(option.hit.craft);
      this.on.aircraft(option.hit.craft);
    } else if (option.kind === 'callsign') {
      this.input.value = option.callsign;
      this.on.callsign(option.callsign);
    } else {
      this.input.value = option.airport.iata || option.airport.icao;
      this.on.airport(option.airport);
    }
  }

  private close() {
    this.list.hidden = true;
    this.input.setAttribute('aria-expanded', 'false');
    this.input.removeAttribute('aria-activedescendant');
  }
}
