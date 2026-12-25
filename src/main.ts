import './style.css';
import type { Map as MlMap, MapMouseEvent } from 'maplibre-gl';
import { altitudeCss, BANDS } from './altitude.ts';
import { ApiError, getJson } from './api.ts';
import { airportBoard, ARRIVE_NM, type BoardRow } from './board.ts';
import { renderProfile } from './chart.ts';
import { apiBase } from './config.ts';
import { $, h, s } from './dom.ts';
import { climbRate, flightFacts, latestFlight, parkedFact, parseHistory, type Flight, type TimedPoint } from './flight.ts';
import { ageText, altText, headingText, rateText, speedText, title } from './format.ts';
import { distanceNm, MAX_POINT_NM, queryPath, sameQuery, viewQuery, type ViewQuery } from './geo.ts';
import { GROUPS, KIND_LABEL } from './kinds.ts';
import { formatLink, parseLink } from './link.ts';
import { AIRPORT_LAYERS, airportPoints, emptySources, installLayers, mapCredit, setData, STYLE_IDS, styleFor, type StyleId } from './mapview.ts';
import { PlaneLayer } from './plane-layer.ts';
import { heldUntil, nextDelay, POINT_EVERY_MS, WIDE_EVERY_MS, waitBefore } from './poll.ts';
import { airportsFromRows, type Airport, type AirportRow } from './search.ts';
import { SearchBox } from './searchbox.ts';
import { shapePath } from './shapes.ts';
import { filtersActive, noFilters, parseTraffic, positionAt, synthetic, Traffic, type Craft } from './traffic.ts';
import { NO_LINES, trailLines } from './trail.ts';

declare global {
  interface Window {
    __skytrace: { ready: boolean; firstMapLoadMs: number; fps: number; count: number; polls: number; api: string };
    __map: MlMap;
    __samplePlane: (hex?: string) => { x: number; y: number; hex: string } | null;
  }
}

type Open = { kind: 'aircraft'; hex: string } | { kind: 'airport'; airport: Airport } | { kind: 'list' } | null;

const started = performance.now();
const api = apiBase(location.search, import.meta.env.VITE_SKYTRACE_API as string | undefined, import.meta.env.DEV);
const params = new URLSearchParams(location.search);
const syntheticCount = Math.max(0, Math.min(50_000, Math.floor(Number(params.get('synthetic')) || 0)));
const reduced = matchMedia('(prefers-reduced-motion: reduce)');
const phone = matchMedia('(max-width: 720px)');
const START = { center: [8, 47] as [number, number], zoom: 4.2 };
const HISTORY_EVERY_MS = 60_000;
const LOOKUP_EVERY_MS = 15_000;

window.__skytrace = { ready: false, firstMapLoadMs: 0, fps: 0, count: 0, polls: 0, api };

const store = new Traffic();
const layer = new PlaneLayer(store);
const filters = noFilters();
const sources = emptySources();
layer.filters = filters;
layer.animate = !reduced.matches;

let map: MlMap | undefined;
let styleId: StyleId = readStyle();
let airports: Airport[] = [];
let open: Open = null;
let follow = false;
let flight: Flight | null = null;
let historyFor = '';
let historyAt = 0;
let crumbs: TimedPoint[] = [];
let lookupAt = 0;

let query: ViewQuery | null = null;
let failures = 0;
let timer = 0;
let inflight: AbortController | null = null;
let requestAt = 0;
/** The backend asked for no requests until then, with `Retry-After`. */
let holdUntil = 0;
let lastOk = 0;
let lastError = '';
let moveTimer = 0;
const frames: number[] = [];

const el = {
  panel: $('#panel'),
  stat: $('#stat'),
  status: $('#status'),
  tip: $('#tip'),
  toast: $('#toast'),
  announce: $('#announce'),
  views: { aircraft: $('#v-aircraft'), airport: $('#v-airport'), list: $('#v-list') },
};

// ---------- boot

setupControls();
const search = new SearchBox(api, () => airports, {
  aircraft: (craft) => {
    const merged = store.upsert(craft, Date.now(), layer.animate);
    selectAircraft(merged.hex, true);
  },
  airport: (airport) => selectAirport(airport, true),
});
void loadAirports();
void boot();
if (import.meta.env.PROD && 'serviceWorker' in navigator && !syntheticCount) void registerWorker();

async function boot() {
  const [ml, workerMod] = await Promise.all([
    import('maplibre-gl'),
    import('maplibre-gl/dist/maplibre-gl-worker.mjs?url'),
    import('maplibre-gl/dist/maplibre-gl.css'),
  ]);
  ml.setWorkerUrl(workerMod.default);
  const link = parseLink(location.hash);
  const m = new ml.Map({
    container: 'map',
    style: styleFor(styleId),
    center: link.lon !== undefined ? [link.lon, link.lat!] : START.center,
    zoom: link.zoom ?? START.zoom,
    attributionControl: false,
    dragRotate: false,
    pitchWithRotate: false,
    canvasContextAttributes: { antialias: true },
  });
  m.touchZoomRotate.disableRotation();
  m.keyboard.disableRotation();
  map = m;
  window.__map = m;
  window.__samplePlane = samplePlane;
  layer.onFrame = () => {
    const now = performance.now();
    frames.push(now);
    while (frames.length && now - frames[0]! > 1000) frames.shift();
    window.__skytrace.fps = frames.length;
  };

  m.on('style.load', () => {
    layer.shade = styleId === 'light' ? 0.62 : 1;
    installLayers(m, layer, styleId, sources);
    if (!window.__skytrace.ready) {
      window.__skytrace.firstMapLoadMs = Math.round(performance.now() - started);
      window.__skytrace.ready = true;
      begin(link.aircraft, link.airport);
    }
  });
  m.on('click', onMapClick);
  m.on('mousemove', onMapHover);
  m.on('mouseout', () => (el.tip.hidden = true));
  m.on('dragstart', () => setFollow(false));
  m.on('moveend', () => {
    window.clearTimeout(moveTimer);
    moveTimer = window.setTimeout(onSettled, 350);
  });
}

function begin(aircraft: string | undefined, airport: string | undefined) {
  if (syntheticCount) {
    store.replace(synthetic(syntheticCount, Date.now()), Date.now(), true);
    window.setInterval(() => {
      const now = Date.now();
      for (const c of store.list) {
        const p = positionAt(c, now);
        c.lat = p.lat;
        c.lon = p.lon;
        c.fixAt = now;
      }
    }, 30_000);
  } else {
    void poll();
    // Again now that the map's own files have loaded.
    if (import.meta.env.PROD && 'serviceWorker' in navigator) void handShell().catch(() => undefined);
  }
  if (aircraft) void openLinkedAircraft(aircraft);
  else if (airport) {
    pendingAirport = airport;
    openPendingAirport();
  }
  window.setInterval(tick, 1000);
  window.setInterval(() => {
    if (document.hidden || !layer.animate) return;
    paintLabels();
    paintTail();
  }, 250);
  tick();
}

let pendingAirport = '';
function openPendingAirport() {
  if (!pendingAirport || !airports.length) return;
  const found = airports.find((a) => a.icao === pendingAirport || a.iata === pendingAirport);
  pendingAirport = '';
  if (found) selectAirport(found, parseLink(location.hash).zoom === undefined);
}

async function loadAirports() {
  try {
    const res = await fetch(`${import.meta.env.BASE_URL}airports.json`);
    if (!res.ok) throw new Error(String(res.status));
    airports = airportsFromRows((await res.json()) as AirportRow[]);
    // Before the style loads this only fills `sources`, which installLayers reads when it runs.
    setData(map, sources, 'airports', airportPoints(airports));
    openPendingAirport();
  } catch {
    toast('The airport list did not load. Aircraft search still works.');
  }
}

async function registerWorker() {
  try {
    // The build's id is in the URL, so each build gets a new worker with its own cache.
    await navigator.serviceWorker.register(`${import.meta.env.BASE_URL}sw.js?v=${__BUILD_ID__}`);
    await handShell();
  } catch {
    // Without a worker the app is the same, only not installable offline.
  }
}

/** The first visit to a build loaded its files before the worker could see them: hand it the list. */
async function handShell() {
  const reg = await navigator.serviceWorker.ready;
  const shell = performance
    .getEntriesByType('resource')
    .map((entry) => entry.name)
    .filter((url) => url.startsWith(location.origin) && /\/assets\//.test(url));
  reg.active?.postMessage({ type: 'shell', urls: shell });
}

// ---------- polling

function currentQuery(): ViewQuery | null {
  if (!map) return null;
  const b = map.getBounds();
  const q = viewQuery({ west: b.getWest(), south: b.getSouth(), east: b.getEast(), north: b.getNorth() });
  // An open airport needs the traffic around it, not only what the view shows: widen the same request.
  if (open?.kind === 'airport' && q.kind === 'point') {
    const need = Math.ceil((distanceNm(q.lat, q.lon, open.airport.lat, open.airport.lon) + ARRIVE_NM) / 5) * 5;
    if (need <= MAX_POINT_NM) q.radiusNm = Math.max(q.radiusNm, need);
  }
  return q;
}

function onSettled() {
  writeLink();
  if (syntheticCount) return;
  if (!sameQuery(currentQuery(), query)) schedule(0);
  if (open?.kind === 'airport') paintAirport();
  if (open?.kind === 'list') paintList();
}

/** Asks again in `ms`, never sooner than a second after the last request, and never ahead of a backoff or a `Retry-After`. */
function schedule(ms: number) {
  window.clearTimeout(timer);
  if (document.hidden) return;
  timer = window.setTimeout(() => void poll(), waitBefore(ms, Date.now(), requestAt, failures, holdUntil));
}

async function poll() {
  const q = currentQuery();
  if (!q || document.hidden) return;
  inflight?.abort();
  const control = new AbortController();
  inflight = control;
  requestAt = Date.now();
  query = q;
  const every = q.kind === 'point' ? POINT_EVERY_MS : WIDE_EVERY_MS;
  let retryAfter: number | null = null;
  try {
    const body = await getJson(api, queryPath(q), control.signal);
    const now = Date.now();
    store.replace(parseTraffic(body, now), now, q.kind === 'bbox', layer.animate);
    failures = 0;
    holdUntil = 0;
    lastOk = now;
    lastError = '';
    window.__skytrace.polls++;
    onTraffic();
  } catch (error) {
    if (control.signal.aborted) return;
    failures++;
    retryAfter = error instanceof ApiError ? error.retryAfterS : null;
    holdUntil = heldUntil(Date.now(), retryAfter);
    lastError = error instanceof ApiError && error.status ? `Server answered ${error.status}` : navigator.onLine === false ? 'You are offline' : 'No answer from the server';
  }
  if (inflight === control) inflight = null;
  paintStatus();
  window.clearTimeout(timer);
  if (!document.hidden) timer = window.setTimeout(() => void poll(), nextDelay(failures, every, retryAfter));
}

document.addEventListener('visibilitychange', () => {
  if (syntheticCount) return;
  if (document.hidden) {
    window.clearTimeout(timer);
    inflight?.abort();
    inflight = null;
  } else {
    schedule(0);
    if (open?.kind === 'aircraft') void loadHistory(open.hex, true);
  }
});
window.addEventListener('online', () => {
  failures = 0;
  schedule(0);
});

function onTraffic() {
  map?.triggerRepaint();
  const craft = selectedCraft();
  if (craft && !craft.parked) {
    const last = crumbs[crumbs.length - 1];
    if (!last || craft.fixAt > last.t + 2000) crumbs.push({ t: craft.fixAt, lat: craft.lat, lon: craft.lon, alt: craft.alt, gs: craft.gs });
    if (crumbs.length > 600) crumbs.shift();
    setData(map, sources, 'trail', trailLines(trackPoints()));
    // The view moved off the selected aircraft: look it up on its own so its panel stays current.
    if (Date.now() - (craft.heardAt ?? 0) > LOOKUP_EVERY_MS && Date.now() - lookupAt > LOOKUP_EVERY_MS) void lookup(craft.hex);
  }
  if (open?.kind === 'airport') paintAirport();
  if (open?.kind === 'list') paintList();
  tick();
}

async function lookup(hex: string): Promise<Craft | null> {
  if (!/^[0-9a-f]{6}$/.test(hex) || Date.now() < holdUntil) return null;
  lookupAt = Date.now();
  try {
    const body = await getJson(api, `/v2/hex/${hex}`);
    const [craft] = parseTraffic(body, Date.now());
    return craft ? store.upsert(craft, Date.now(), layer.animate) : null;
  } catch {
    return null;
  }
}

// ---------- selection

function selectedCraft(): Craft | undefined {
  return open?.kind === 'aircraft' ? store.get(open.hex) : undefined;
}

function show(next: Open) {
  open = next;
  const kind = next?.kind ?? null;
  for (const [name, view] of Object.entries(el.views)) view.hidden = name !== kind;
  el.panel.hidden = !next;
  document.body.classList.toggle('panel-open', !!next);
  if (!next) el.panel.classList.remove('tall');
  const hex = next?.kind === 'aircraft' ? next.hex : null;
  layer.selected = hex;
  store.pin(hex);
  if (!hex) {
    flight = null;
    historyFor = '';
    crumbs = [];
    setFollow(false);
    setData(map, sources, 'trail', NO_LINES);
    setData(map, sources, 'tail', NO_LINES);
    setData(map, sources, 'probe', { type: 'FeatureCollection', features: [] });
  }
  map?.triggerRepaint();
  writeLink();
}

function selectAircraft(hex: string, fly: boolean) {
  const craft = store.get(hex);
  if (!craft) return;
  const changed = !(open?.kind === 'aircraft' && open.hex === hex);
  if (changed) {
    show(null);
    show({ kind: 'aircraft', hex });
    $('#p-profile').replaceChildren(h('p', { class: 'empty', text: 'Loading the track…' }));
    $('#p-facts').replaceChildren();
    void loadHistory(hex, false);
    announce(`${title(craft)} selected. ${craft.parked ? 'Parked.' : altText(craft) + ', ' + speedText(craft) + '.'}`);
  }
  paintAircraft();
  if (fly) flyTo(craft.lat, craft.lon, Math.max(map?.getZoom() ?? 0, craft.parked || craft.ground ? 12.5 : 8));
  if (changed) $('#p-title').focus({ preventScroll: true });
}

async function openLinkedAircraft(hex: string) {
  const hadView = parseLink(location.hash).zoom !== undefined;
  const craft = store.get(hex) ?? (await lookup(hex)) ?? (await lookupParked(hex));
  if (!craft) {
    toast(failures > 0 ? `Aircraft ${hex.toUpperCase()} could not be looked up: the server is not answering.` : `No aircraft ${hex.toUpperCase()} is being heard right now.`);
    return;
  }
  selectAircraft(craft.hex, !hadView);
}

/** A parked aircraft is not in `/v2/hex`. A newer backend's search finds it by its address. */
async function lookupParked(hex: string): Promise<Craft | null> {
  if (Date.now() < holdUntil) return null;
  try {
    const hit = (await search.remote(hex)).find((x) => x.craft.hex === hex);
    return hit ? store.upsert(hit.craft, Date.now(), layer.animate) : null;
  } catch {
    // The backend did not answer: the caller says the aircraft was not found.
    return null;
  }
}

function selectAirport(airport: Airport, fly: boolean) {
  show(null);
  show({ kind: 'airport', airport });
  if (fly) flyTo(airport.lat, airport.lon, Math.max(map?.getZoom() ?? 0, 10));
  else if (!syntheticCount) schedule(0);
  paintAirport();
  announce(`${airport.name} selected.`);
  $('#ap-title').focus({ preventScroll: true });
}

/** Where the target should land on screen, from the map's middle: clear of the open panel. */
function offset(): [number, number] {
  if (!open) return [0, 0];
  return phone.matches ? [0, -Math.round(innerHeight * 0.16)] : [-206, 0];
}

function flyTo(lat: number, lon: number, zoom: number) {
  if (!map) return;
  const to = { center: [lon, lat] as [number, number], zoom, offset: offset() };
  if (reduced.matches) map.easeTo({ ...to, duration: 0 });
  else map.flyTo({ ...to, duration: 1400, essential: false });
}

function setFollow(on: boolean) {
  follow = on && open?.kind === 'aircraft';
  $('#a-follow').setAttribute('aria-pressed', String(follow));
}

async function loadHistory(hex: string, quiet: boolean) {
  if (syntheticCount || !/^[0-9a-f]{6}$/.test(hex)) {
    if (!quiet) $('#p-profile').replaceChildren(h('p', { class: 'empty', text: 'No recorded track for this aircraft.' }));
    return;
  }
  historyFor = hex;
  historyAt = Date.now();
  try {
    const history = parseHistory(await getJson(api, `/v1/aircraft/${hex}/history`));
    if (historyFor !== hex || open?.kind !== 'aircraft' || open.hex !== hex) return;
    flight = history ? latestFlight(history) : null;
    paintFlight();
  } catch (error) {
    if (historyFor !== hex || quiet) return;
    flight = null;
    const missing = error instanceof ApiError && error.status === 404;
    $('#p-profile').replaceChildren(h('p', { class: 'empty', text: missing ? 'This aircraft has no recorded track yet.' : 'The track did not load. It will be tried again in a minute.' }));
  }
}

/** The track to draw: the recorded flight, then the fixes seen here since its last point. */
function trackPoints(): TimedPoint[] {
  const base = flight?.points ?? [];
  if (flight?.times.ended) return base;
  const from = base.length ? base[base.length - 1]!.t : 0;
  return base.concat(crumbs.filter((p) => p.t > from + 1000));
}

function paintFlight() {
  const points = trackPoints();
  setData(map, sources, 'trail', trailLines(points));
  const host = $('#p-profile');
  const craft = selectedCraft();
  $('#p-profile-h').textContent = craft?.parked || flight?.times.ended ? 'Last flight' : 'Flight profile';
  renderProfile(host, points, (p) =>
    setData(map, sources, 'probe', { type: 'FeatureCollection', features: p ? [{ type: 'Feature', properties: {}, geometry: { type: 'Point', coordinates: [p.lon, p.lat] } }] : [] }),
  );
  paintAircraft();
}

function paintAircraft() {
  const craft = selectedCraft();
  if (!craft) return;
  const now = Date.now();
  const age = now - craft.fixAt;
  const state = craft.parked ? 'parked' : age > 60_000 ? 'quiet' : age > 12_000 ? 'estimated' : 'live';
  const badge = $('#p-badge');
  badge.textContent = state === 'estimated' ? 'Estimated' : state[0]!.toUpperCase() + state.slice(1);
  badge.dataset.state = state;
  $('#p-seen').textContent = craft.parked ? `last heard ${ageText(age)}` : `position from ${ageText(age)}`;
  $('#p-title').textContent = title(craft);
  $('#p-sub').textContent = [craft.reg && craft.reg !== title(craft) ? craft.reg : '', craft.type, KIND_LABEL[craft.kind]].filter(Boolean).join(' · ');
  $('#p-strip').style.setProperty('--edge', craft.parked ? '#93a0b2' : altitudeCss(craft.alt));
  $('#p-alt').textContent = altText(craft);
  $('#p-gs').textContent = speedText(craft);
  $('#p-hdg').textContent = headingText(craft);
  const derived = craft.vrate === null && !craft.parked && !craft.ground ? climbRate(trackPoints(), now) : null;
  const rate = craft.vrate ?? derived;
  $('#p-rate-cell').hidden = rate === null;
  if (rate !== null) {
    $('#p-rate').textContent = rateText(rate);
    $('#p-rate-l').textContent = craft.vrate === null ? 'Vertical rate (est.)' : 'Vertical rate';
    $('#p-rate').title = craft.vrate === null ? 'Worked out from the last two points of the recorded track' : '';
  }
  $('.cells').classList.toggle('odd', rate === null);
  $('#p-reg').textContent = craft.reg || '—';
  $('#p-type').textContent = craft.type || '—';
  $('#p-hex').textContent = craft.hex.toUpperCase();
  const p = positionAt(craft, now, layer.animate);
  $('#p-pos').textContent = `${p.lat.toFixed(3)}, ${p.lon.toFixed(3)}`;

  const facts: { label: string; value: string }[] = [];
  if (craft.parked && craft.parkedSince !== null) facts.push({ label: 'Parked since', value: parkedFact(craft.parkedSince, now) });
  if (flight) facts.push(...flightFacts(flight.times, now));
  const host = $('#p-facts');
  const text = facts.map((f) => f.label + f.value).join('|');
  if (host.dataset.text !== text) {
    host.dataset.text = text;
    host.replaceChildren(...facts.map((f) => h('div', null, h('dt', { text: f.label }), h('dd', { text: f.value }))));
  }
}

function paintTail() {
  const craft = selectedCraft();
  const points = trackPoints();
  const last = points[points.length - 1];
  if (!craft || craft.parked || !last || flight?.times.ended) {
    if (sources.tail.features.length) setData(map, sources, 'tail', NO_LINES);
    return;
  }
  const now = Date.now();
  const p = positionAt(craft, now, layer.animate);
  setData(map, sources, 'tail', trailLines([last, { t: last.t + 1, lat: p.lat, lon: p.lon, alt: craft.alt, gs: craft.gs }]));
}

// ---------- airport and list panels

function rowFor(row: BoardRow, detail: string): HTMLElement {
  const c = row.craft;
  return h('li', null,
    h('button', { type: 'button', 'data-hex': c.hex, onclick: () => selectAircraft(c.hex, false) },
      h('i', { class: 'swatch', style: `background:${c.parked ? '#93a0b2' : altitudeCss(c.alt)}` }),
      h('b', { text: title(c) }),
      h('span', { text: [c.type, detail].filter(Boolean).join(' · ') }),
    ),
  );
}

function fillRows(host: HTMLElement, sections: { heading: string; rows: HTMLElement[]; empty: string; more?: number }[]) {
  const focused = (document.activeElement as HTMLElement | null)?.dataset?.hex;
  const hadFocus = !!focused && host.contains(document.activeElement);
  host.replaceChildren(...sections.flatMap((sec) => [
    sec.heading ? h('h3', null, sec.heading, h('span', { class: 'count', text: String(sec.rows.length + (sec.more ?? 0)) })) : null,
    sec.rows.length ? h('ul', { class: 'rows' }, ...sec.rows) : h('p', { class: 'empty', text: sec.empty }),
    sec.more ? h('p', { class: 'note', text: `and ${sec.more} more` }) : null,
  ]).filter((node) => node !== null));
  if (hadFocus) host.querySelector<HTMLElement>(`[data-hex="${focused}"]`)?.focus({ preventScroll: true });
}

function paintAirport() {
  if (open?.kind !== 'airport') return;
  const a = open.airport;
  $('#ap-title').textContent = a.name;
  $('#ap-codes').textContent = [a.iata, a.icao].filter(Boolean).join(' / ');
  $('#ap-sub').textContent = [a.city, a.kind === 'L' ? 'Large airport' : 'Medium airport'].filter(Boolean).join(' · ');
  const metar = $<HTMLAnchorElement>('#ap-metar');
  metar.hidden = !/^[A-Z]{4}$/.test(a.icao);
  metar.href = `https://aviationweather.gov/data/metar/?ids=${encodeURIComponent(a.icao)}&decoded=1`;
  const covered = !!query && query.kind === 'point' && distanceNm(a.lat, a.lon, query.lat, query.lon) + ARRIVE_NM <= query.radiusNm + 1;
  const wide = query?.kind === 'bbox';
  $('#ap-note').textContent = covered
    ? 'Arriving and departing are read from position, height and heading, not from a schedule.'
    : wide
      ? 'Zoom in on the airport to list parked aircraft too. Arriving and departing are read from position, height and heading.'
      : 'The map has moved away. Centre on the airport to refresh this list.';
  const now = Date.now();
  const live = store.list.filter((c) => c.parked || now - c.fixAt < (store.wide ? 180_000 : 75_000));
  const board = airportBoard(a.lat, a.lon, live);
  const cap = <T,>(rows: T[]) => rows.slice(0, 40);
  fillRows($('#ap-board'), [
    { heading: 'Likely arriving', rows: board.arriving.slice(0, 40).map((r) => rowFor(r, `${Math.round(r.distNm)} nm out · about ${r.etaMin} min`)), empty: 'Nothing on approach.' },
    { heading: 'Likely departing', rows: cap(board.departing).map((r) => rowFor(r, `${Math.round(r.distNm)} nm away · ${altText(r.craft)}`)), empty: 'Nothing climbing away.' },
    {
      heading: 'On the ground',
      rows: cap(board.ground).map((r) => rowFor(r, r.craft.parked ? (r.craft.parkedSince ? `parked ${ageText(now - r.craft.parkedSince).replace(' ago', '')}` : 'parked') : r.craft.gs > 3 ? 'taxiing' : 'standing')),
      more: Math.max(0, board.ground.length - 40),
      empty: wide ? 'Zoom in to list aircraft on the ground.' : 'No aircraft heard on the ground.',
    },
  ]);
}

function paintList() {
  if (open?.kind !== 'list') return;
  const rows = layer.drawn.filter((d) => !d.craft.parked).map((d) => d.craft);
  rows.sort((a, b) => title(a).localeCompare(title(b)));
  const parked = layer.drawn.length - rows.length;
  $('#l-count').textContent = `${rows.length.toLocaleString('en-US')} flying or taxiing${parked ? `, ${parked.toLocaleString('en-US')} parked` : ''}`;
  fillRows($('#l-rows'), [{
    heading: '',
    rows: rows.slice(0, 150).map((c) => rowFor({ craft: c, distNm: 0, etaMin: null }, `${altText(c)} · ${speedText(c)}`)),
    more: Math.max(0, rows.length - 150),
    empty: 'No aircraft in this view. Move the map or clear the filters.',
  }]);
}

// ---------- once a second

function tick() {
  const now = Date.now();
  const craft = selectedCraft();
  if (open?.kind === 'aircraft') {
    if (!craft) show(null);
    else {
      paintAircraft();
      paintTail();
      if (!document.hidden && now - historyAt > HISTORY_EVERY_MS && now >= holdUntil) void loadHistory(craft.hex, true);
      if (follow && map && !map.isMoving()) {
        const p = positionAt(craft, now, layer.animate);
        map.easeTo({ center: [p.lon, p.lat], duration: reduced.matches ? 0 : 900, easing: (t) => t, offset: offset() });
      }
    }
  }
  paintLabels();
  paintStatus();
  if (!layer.animate) map?.triggerRepaint();
}

function paintLabels() {
  if (!map) return;
  const zoom = map.getZoom();
  const features = zoom < 7.5 ? [] : layer.drawn
    .filter((d) => d.icon && !d.craft.parked && (d.craft.callsign || d.craft.reg))
    .slice(0, 160)
    .map((d) => ({ type: 'Feature', properties: { n: d.craft.callsign || d.craft.reg }, geometry: { type: 'Point', coordinates: [d.lon, d.lat] } }));
  if (!features.length && !sources.labels.features.length) return;
  setData(map, sources, 'labels', { type: 'FeatureCollection', features });
}

function paintStatus() {
  const shown = layer.drawn.length;
  window.__skytrace.count = shown;
  let text: string;
  let state = 'ok';
  if (syntheticCount) text = `${shown.toLocaleString('en-US')} simulated aircraft · ${window.__skytrace.fps} fps`;
  else if (failures > 0) {
    state = failures > 2 ? 'down' : 'late';
    text = `${lastError}. Trying again${lastOk ? ` · last update ${ageText(Date.now() - lastOk)}` : ''}`;
  } else if (!lastOk) text = 'Listening for aircraft';
  else {
    const hidden = store.list.length - shown;
    text = `${shown.toLocaleString('en-US')} aircraft in view`;
    if (filtersActive(filters) && hidden > 0) text += ' · filtered';
    if (store.wide) text += ' · zoom in for parked aircraft';
  }
  if (el.stat.textContent !== text) el.stat.textContent = text;
  el.status.dataset.state = state;
}

// ---------- pointer

function pick(x: number, y: number, reach: number): Craft | null {
  if (!map) return null;
  let best: Craft | null = null;
  let bestD = reach * reach;
  for (const d of layer.drawn) {
    const p = map.project([d.lon, d.lat]);
    let dist = (p.x - x) ** 2 + (p.y - y) ** 2;
    if (d.craft.parked || !d.icon) dist *= 1.6;
    if (dist < bestD) {
      bestD = dist;
      best = d.craft;
    }
  }
  return best;
}

function airportAt(event: MapMouseEvent): Airport | null {
  if (!map) return null;
  const { x, y } = event.point;
  const hits = map.queryRenderedFeatures([[x - 7, y - 7], [x + 7, y + 7]], { layers: AIRPORT_LAYERS.filter((id) => map!.getLayer(id)) });
  const icao = hits[0]?.properties?.icao as string | undefined;
  return icao ? (airports.find((a) => a.icao === icao) ?? null) : null;
}

function onMapClick(event: MapMouseEvent) {
  const touch = (event.originalEvent as PointerEvent | undefined)?.pointerType === 'touch' || matchMedia('(pointer: coarse)').matches;
  const craft = pick(event.point.x, event.point.y, touch ? 28 : 18);
  if (craft) return selectAircraft(craft.hex, false);
  const airport = airportAt(event);
  if (airport) return selectAirport(airport, false);
  closePops();
  if (open && open.kind !== 'list') show(null);
}

let hoverFrame = 0;
function onMapHover(event: MapMouseEvent) {
  if (hoverFrame) return;
  hoverFrame = requestAnimationFrame(() => {
    hoverFrame = 0;
    if (!map) return;
    const craft = pick(event.point.x, event.point.y, 16);
    const airport = craft ? null : airportAt(event);
    map.getCanvas().style.cursor = craft || airport ? 'pointer' : '';
    const text = craft ? [title(craft), craft.type, craft.parked ? 'parked' : altText(craft)].filter(Boolean).join(' · ') : airport ? `${airport.iata || airport.icao} · ${airport.name}` : '';
    el.tip.hidden = !text;
    if (text) {
      el.tip.textContent = text;
      el.tip.style.transform = `translate(${Math.round(event.point.x + 14)}px, ${Math.round(event.point.y + 14)}px)`;
    }
  });
}

function samplePlane(hex?: string): { x: number; y: number; hex: string } | null {
  if (!map) return null;
  const canvas = map.getCanvas();
  const w = canvas.clientWidth;
  const hgt = canvas.clientHeight;
  for (const d of layer.drawn) {
    if (hex ? d.craft.hex !== hex : !d.icon || d.craft.parked) continue;
    const p = map.project([d.lon, d.lat]);
    if (p.x > 60 && p.x < w - 460 && p.y > 110 && p.y < hgt - 80) return { x: p.x, y: p.y, hex: d.craft.hex };
  }
  return null;
}

// ---------- controls, link, messages

function readStyle(): StyleId {
  let saved: string | null = null;
  try {
    saved = localStorage.getItem('skytrace.style');
  } catch {
    // Storage can be blocked; the default style is fine.
  }
  return STYLE_IDS.includes(saved as StyleId) ? (saved as StyleId) : 'dark';
}

function setStyle(id: StyleId) {
  if (id === styleId) return;
  styleId = id;
  try {
    localStorage.setItem('skytrace.style', id);
  } catch {
    // Not remembered, still applied.
  }
  document.documentElement.dataset.map = id;
  $('#map-credit').replaceChildren(...mapCredit(id));
  // A full reload, so `style.load` fires and installLayers puts Skytrace's layers back.
  map?.setStyle(styleFor(id), { diff: false });
}

function closePops(except?: string) {
  for (const [button, pop] of [['#b-map', '#pop-map'], ['#b-filter', '#pop-filter']] as const) {
    if (pop === except) continue;
    $(pop).hidden = true;
    $(button).setAttribute('aria-expanded', 'false');
  }
}

function setupControls() {
  document.documentElement.dataset.map = styleId;
  $('#map-credit').replaceChildren(...mapCredit(styleId));
  $('#cr-api').textContent = `Aircraft data is read from ${api}.`;

  for (const [button, pop] of [['#b-map', '#pop-map'], ['#b-filter', '#pop-filter']] as const) {
    $(button).addEventListener('click', () => {
      const opening = $(pop).hidden;
      closePops();
      $(pop).hidden = !opening;
      $(button).setAttribute('aria-expanded', String(opening));
      if (opening) $(pop).querySelector<HTMLElement>('input, button')?.focus();
    });
  }
  for (const input of document.querySelectorAll<HTMLInputElement>('input[name="style"]')) {
    input.checked = input.value === styleId;
    input.addEventListener('change', () => input.checked && setStyle(input.value as StyleId));
  }

  const chip = (host: HTMLElement, label: string, hint: string, set: Set<string>, id: string) => {
    const input = h('input', { type: 'checkbox', value: id });
    input.addEventListener('change', () => {
      if (input.checked) set.add(id);
      else set.delete(id);
      onFilters();
    });
    host.append(h('label', { title: hint || null }, input, h('span', { text: label })));
  };
  for (const g of GROUPS) chip($('#f-groups'), g.label, g.hint, filters.groups as Set<string>, g.id);
  for (const b of BANDS) chip($('#f-bands'), b.label, '', filters.bands as Set<string>, b.id);
  const parked = $<HTMLInputElement>('#f-parked');
  parked.addEventListener('change', () => {
    filters.parked = parked.checked;
    onFilters();
  });
  $('#f-reset').addEventListener('click', () => {
    filters.groups.clear();
    filters.bands.clear();
    filters.parked = true;
    for (const input of document.querySelectorAll<HTMLInputElement>('#pop-filter input')) input.checked = input.id === 'f-parked';
    onFilters();
  });

  const legend = $('#legend');
  const glyph = (shape: Parameters<typeof shapePath>[0], fill: string, opacity = 1) =>
    s('svg', { viewBox: '-14 -14 28 28', width: 22, height: 22, 'aria-hidden': 'true' }, s('path', { d: shapePath(shape), fill, opacity, stroke: 'var(--glyph-edge)', 'stroke-width': 1.4, 'paint-order': 'stroke' }));
  const entries: [SVGElement, string][] = [
    [glyph('wide', altitudeCss(36_000)), 'Wide-body jet'],
    [glyph('narrow', altitudeCss(30_000)), 'Narrow-body jet'],
    [glyph('regional', altitudeCss(22_000)), 'Regional jet'],
    [glyph('bizjet', altitudeCss(40_000)), 'Business jet'],
    [glyph('turboprop', altitudeCss(14_000)), 'Turboprop'],
    [glyph('light', altitudeCss(3_000)), 'Light aircraft'],
    [glyph('heli', altitudeCss(1_000)), 'Helicopter'],
    [glyph('glider', altitudeCss(5_000)), 'Glider'],
    [glyph('balloon', altitudeCss(2_000)), 'Balloon'],
    [glyph('unknown', altitudeCss(18_000)), 'Type not known'],
    [glyph('narrow', '#93a0b2', 0.8), 'Parked, transponder off'],
    [glyph('narrow', altitudeCss(30_000), 0.35), 'Position over 30 s old'],
    [glyph('narrow', '#ffb020'), 'Selected'],
    [glyph('dot', altitudeCss(30_000)), 'Zoomed out: on the ground, or one of a crowd'],
  ];
  legend.append(...entries.map(([icon, label]) => h('li', null, icon, h('span', { text: label }))));
  $('.ramp').style.background = `linear-gradient(90deg, ${[0, 10_000, 25_000, 40_000].map((a) => `${altitudeCss(a)} ${(a / 40_000) * 100}%`).join(', ')})`;

  $('#b-list').addEventListener('click', () => {
    if (open?.kind === 'list') return show(null);
    closePops();
    show(null);
    show({ kind: 'list' });
    paintList();
    $('#l-title').focus({ preventScroll: true });
  });
  $('#b-locate').addEventListener('click', locate);
  $('#b-in').addEventListener('click', () => map?.zoomIn({ animate: !reduced.matches }));
  $('#b-out').addEventListener('click', () => map?.zoomOut({ animate: !reduced.matches }));
  $('#close').addEventListener('click', () => show(null));
  $('#grip').addEventListener('click', () => {
    const tall = el.panel.classList.toggle('tall');
    $('#grip').setAttribute('aria-expanded', String(tall));
  });
  $('#a-follow').addEventListener('click', () => {
    setFollow(!follow);
    const craft = selectedCraft();
    if (follow && craft) flyTo(craft.lat, craft.lon, Math.max(map?.getZoom() ?? 0, 7));
  });
  $('#a-centre').addEventListener('click', () => {
    const craft = selectedCraft();
    if (craft) flyTo(craft.lat, craft.lon, Math.max(map?.getZoom() ?? 0, craft.parked ? 12.5 : 8));
  });
  $('#ap-centre').addEventListener('click', () => {
    if (open?.kind === 'airport') flyTo(open.airport.lat, open.airport.lon, Math.max(map?.getZoom() ?? 0, 10));
  });
  $('#a-share').addEventListener('click', share);
  $('#ap-share').addEventListener('click', share);
  const dialog = $<HTMLDialogElement>('#credits-dialog');
  $('#b-credits').addEventListener('click', () => dialog.showModal());
  dialog.addEventListener('click', (event) => {
    if (event.target === dialog) dialog.close();
  });

  window.addEventListener('keydown', (event) => {
    const typing = /^(INPUT|TEXTAREA|SELECT)$/.test((event.target as HTMLElement).tagName);
    if (event.key === '/' && !typing && !event.ctrlKey && !event.metaKey) {
      event.preventDefault();
      $<HTMLInputElement>('#q').focus();
    } else if (event.key === 'Escape' && !dialog.open) {
      if (!$('#pop-map').hidden || !$('#pop-filter').hidden) closePops();
      else if (!typing && open) show(null);
    }
  });
  reduced.addEventListener('change', () => {
    layer.animate = !reduced.matches;
    map?.triggerRepaint();
  });
  window.addEventListener('hashchange', () => {
    const link = parseLink(location.hash);
    if (link.zoom !== undefined) map?.jumpTo({ center: [link.lon!, link.lat!], zoom: link.zoom });
    if (link.aircraft && !(open?.kind === 'aircraft' && open.hex === link.aircraft)) void openLinkedAircraft(link.aircraft);
    else if (link.airport) {
      pendingAirport = link.airport;
      openPendingAirport();
    }
  });
  const foot = $('#credits');
  new ResizeObserver(() => document.documentElement.style.setProperty('--foot', `${foot.offsetHeight}px`)).observe(foot);
}

function onFilters() {
  $('#filter-dot').hidden = !filtersActive(filters);
  map?.triggerRepaint();
  window.setTimeout(() => {
    paintStatus();
    paintList();
  }, 60);
}

function locate() {
  if (!navigator.geolocation) return toast('This browser cannot share a location.');
  toast('Finding your location…');
  navigator.geolocation.getCurrentPosition(
    (pos) => {
      el.toast.hidden = true;
      flyTo(pos.coords.latitude, pos.coords.longitude, Math.max(map?.getZoom() ?? 0, 9));
    },
    (error) => toast(error.code === error.PERMISSION_DENIED ? 'Location is blocked for this site. Allow it in the browser to use this button.' : 'Your location could not be found.'),
    { enableHighAccuracy: false, timeout: 10_000, maximumAge: 60_000 },
  );
}

function writeLink() {
  if (!map || !window.__skytrace.ready) return;
  const c = map.getCenter();
  const hash = formatLink({
    zoom: map.getZoom(),
    lat: c.lat,
    lon: c.lng,
    aircraft: open?.kind === 'aircraft' ? open.hex : undefined,
    airport: open?.kind === 'airport' ? open.airport.icao : undefined,
  });
  if (hash !== location.hash) history.replaceState(null, '', location.pathname + location.search + hash);
}

async function share() {
  writeLink();
  try {
    await navigator.clipboard.writeText(location.href);
    toast('Link copied.');
  } catch {
    toast('Copy the address from the address bar to share this view.');
  }
}

let toastTimer = 0;
function toast(text: string) {
  el.toast.textContent = text;
  el.toast.hidden = false;
  window.clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => (el.toast.hidden = true), 5000);
}

function announce(text: string) {
  el.announce.textContent = text;
}
