import './style.css';
import type { Map as MlMap, MapMouseEvent, Marker } from 'maplibre-gl';
import { altitudeCss, BANDS } from './altitude.ts';
import { Past } from './past.ts';
import { ApiError, getJson } from './api.ts';
import { GRACE_MS, loadStyle, plainStyle, wait } from './basemap.ts';
import { airportBoard, ARRIVE_NM, type BoardRow } from './board.ts';
import { renderProfile } from './chart.ts';
import { apiBase } from './config.ts';
import { $, h, s } from './dom.ts';
import { emergencyLabel, isDistress } from './emergency.ts';
import { accuracyText, airportRouteMap, callsignRouteMap, distanceText, etaClock, expectFacts, expectShort, inboundBasis, kmBetween, NO_ROUTES, progress, publishedOnly, routeBounds, routeDetail, tallyText, type RouteMap } from './expect.ts';
import { Favourites, type Subject } from './favourites.ts';
import { climbRate, flightFacts, latestFlight, localClock, localDay, parkedFact, parseHistory, span, type Flight, type TimedPoint } from './flight.ts';
import { ageText, altText, headingText, rateText, silentFor, speedText, title } from './format.ts';
import {
  airportRoutesPath, boardPath, callsignPath, callsignRoutesPath, EMERGENCIES_PATH, flightsPath, groupByDay, historyPath, landingText, basisText, durationText, unheardNote, legFacts, legPath, legSpan, parseAirportRoutes, parseBoard,
  joinLegs, parseAircraftLegs, parseCallsignLegs, parseCallsignRoutes, parseEmergencies, parseLegTrack, parseStats, routeText, STATS_PATH, STATUS_LABEL,
  type AircraftLegs, type AirportBoard, type AirportRoutes, type ArchiveNotice, type CallsignLegs, type CallsignRoutes, type Fact, type GroundRow, type InferredRow, type Leg, type LegTrack, type Place, type Stats, type Usual,
} from './legs.ts';
import { habitTallyText, offText, usualDetail, usualEmpty, usualNote, usualTime, type Way } from './usual.ts';
import { dewpointText, parseWeather, pressureText, reportAge, weatherPath, windText, type Weather } from './weather.ts';
import { advance, DEFAULT_SPEED, fromStep, REPLAY_SPEEDS, replayAt, toStep } from './replay.ts';
import { distanceNm, lookupPath, MAX_POINT_NM, queryPath, sameQuery, viewQuery, type ViewQuery } from './geo.ts';
import { GROUPS, KIND_LABEL } from './kinds.ts';
import { formatLink, parseLink, type Link } from './link.ts';
import { kindFor } from './kinds.ts';
import { AIRPORT_LAYERS, airportPoints, emptySources, installLayers, mapCredit, setData, STYLE_IDS, type StyleId } from './mapview.ts';
import { PlaneLayer } from './plane-layer.ts';
import { heldUntil, nextDelay, POINT_EVERY_MS, WIDE_EVERY_MS, waitBefore } from './poll.ts';
import { groundPoints, inferredPoints, parseGround, parseInferredAirports, type GroundAirport, type InferredAirport } from './ground.ts';
import { airportsFromRows, type Airport, type AirportRow } from './search.ts';
import { SearchBox } from './searchbox.ts';
import { shapePath } from './shapes.ts';
import { countText, estimatedText, estimateFact, filtersActive, inferredText, lookupDue, lookupReplaces, noFilters, parseLookup, parseTraffic, positionAt, synthetic, Traffic, type Craft } from './traffic.ts';
import { estimateLine, NO_LINES, trailLines, unwrapLons } from './trail.ts';

declare global {
  interface Window {
    /** `ground` is how many airports show a count of the aircraft on their ground. */
    __skytrace: { ready: boolean; firstMapLoadMs: number; fps: number; count: number; polls: number; api: string; ground: number };
    __map: MlMap;
    __samplePlane: (hex?: string) => { x: number; y: number; hex: string } | null;
  }
}

type Open =
  | { kind: 'aircraft'; hex: string }
  /** An aircraft at the moment that is played back. */
  | { kind: 'past'; hex: string }
  | { kind: 'airport'; airport: Airport }
  | { kind: 'list' }
  | { kind: 'leg'; id: string }
  | { kind: 'callsign'; callsign: string }
  | { kind: 'stats' }
  | { kind: 'alerts' }
  | { kind: 'favourites' }
  | null;
type BoardTab = 'arrivals' | 'departures' | 'ground' | 'routes';

const started = performance.now();
const api = apiBase(location.search, import.meta.env.VITE_SKYTRACE_API as string | undefined, import.meta.env.DEV, location.origin);
const params = new URLSearchParams(location.search);
const syntheticCount = Math.max(0, Math.min(50_000, Math.floor(Number(params.get('synthetic')) || 0)));
const reduced = matchMedia('(prefers-reduced-motion: reduce)');
const phone = matchMedia('(max-width: 720px)');
const START = { center: [8, 47] as [number, number], zoom: 4.2 };
const HISTORY_EVERY_MS = 60_000;
const LOOKUP_EVERY_MS = 15_000;
/** How often the open board, the statistics, the emergencies and a leg still in the air are read again. */
const SLOW_EVERY_MS = 60_000;
const LEGS_EVERY_MS = 5 * 60_000;
const ROUTES_EVERY_MS = 10 * 60_000;
const SCRUB_STEPS = 1000;
const GREY = '#93a0b2';
const GREEN = '#7cf29a';
/** Each rail button that opens a popover, and the popover. */
const POPS = [['#b-map', '#pop-map'], ['#b-filter', '#pop-filter'], ['#b-past', '#pop-past']] as const;

window.__skytrace = { ready: false, firstMapLoadMs: 0, fps: 0, count: 0, polls: 0, api, ground: 0 };

const store = new Traffic();
const layer = new PlaneLayer(store);
const filters = noFilters();
const sources = emptySources();
layer.filters = filters;
layer.animate = !reduced.matches;

let map: MlMap | undefined;
/** The basemap someone chose, and the one the map is drawing. They differ while the chosen one loads. */
let styleId: StyleId = readStyle();
let shownStyle = styleId;
let styleTurn = 0;
/** The style of `styleId`, on its way. Asked for here, so it loads beside the map's own code. */
let comingStyle = askStyle(styleId);
let airports: Airport[] = [];
let open: Open = null;
let follow = false;
let flight: Flight | null = null;
let historyFor = '';
let historyAt = 0;
let crumbs: TimedPoint[] = [];
let lookupAt = 0;

/**
 * The flight routes are newer than the deployed backend may be. One that answers 404 is not asked
 * again, and what it would have filled is hidden. `routes` turns true once one of them answers, which
 * is when the buttons that lead to the others are shown.
 */
const gone = { flights: false, callsign: false, emergencies: false, stats: false, airportRoutes: false, callsignRoutes: false };
/** Airports the backend answered 404 for: it is older, or the airport is not in its table. */
const noBoard = new Set<string>();
let routes = false;
let airportByIcao = new Map<string, Airport>();
let mapLib: typeof import('maplibre-gl') | undefined;

let legs: Leg[] | null = null;
/** The notice for the archive legs among `legs`. Null when the backend sent none. */
let legsArchive: ArchiveNotice | null = null;
/** `before_ms` for the flights before the last of `legs`. Null when there are none, or the backend has no pages. */
let legsNext: number | null = null;
/** True once a page of earlier flights was added: asking for the first page again then keeps them. */
let legsEarlier = false;
let legsFor = '';
let legsAt = 0;
/** Each airport's weather as the backend last gave it, null when it had none, and when. Asked again after ten minutes. */
const weatherOf = new Map<string, { at: number; weather: Weather | null }>();
const WEATHER_EVERY_MS = 10 * 60_000;
let board: AirportBoard | null = null;
let boardAt = 0;
let boardTab: BoardTab = 'arrivals';
/** The whole list of what usually leaves or arrives is shown, not the first rows alone. */
let usualAll = false;
/** Where the open airport's departures were heard to land. Null until read, and on a backend without the route. */
let apRoutes: AirportRoutes | null = null;
let apRoutesAt = 0;
/** What the open flight number usually flew. Null until read, and on a backend without the route. */
let csRoutes: CallsignRoutes | null = null;
/** What the route lines on the map were made from, so they are made again only when it changes. */
let routeMapOf: object | null = null;
let alerts: Craft[] = [];
let alertsAt = 0;
let alertsOkAt = 0;
let stats: Stats | null = null;
/** When the statistics were last asked for, and when the ones shown were read. */
let statsAt = 0;
let statsOkAt = 0;
let statsFailed = false;
let callsignLegs: CallsignLegs | null = null;
let legTrack: LegTrack | null = null;
let legAt = 0;
const replay = { t: 0, playing: false, speed: DEFAULT_SPEED as number, frame: 0, last: 0 };
let ghost: { marker: Marker; icon: SVGElement; tag: HTMLElement } | null = null;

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
  views: { aircraft: $('#v-aircraft'), past: $('#v-past'), airport: $('#v-airport'), list: $('#v-list'), leg: $('#v-leg'), callsign: $('#v-callsign'), stats: $('#v-stats'), alerts: $('#v-alerts'), favourites: $('#v-favourites') },
};

/** The map at a past moment. While it is active nothing live is drawn, and only the alerts of favourites ask for it. */
const past = new Past({
  api,
  reduced,
  map: () => map,
  entered: () => {
    window.clearTimeout(timer);
    inflight?.abort();
    show(null);
    layer.traffic = past.store;
    layer.clock = () => past.t;
    layer.animate = false;
    paintGround(null, []);
  },
  left: () => {
    show(null);
    // What was live when the playback began is not any more.
    store.show([]);
    lastOk = 0;
    layer.traffic = store;
    layer.clock = Date.now;
    layer.animate = !reduced.matches;
    schedule(0);
    paintStatus();
  },
  drew: () => map?.once('render', () => {
    paintLabels();
    paintStatus();
    if (open?.kind === 'list') paintList();
  }),
  settled: () => writeLink(),
  open: (hex) => {
    show(hex ? { kind: 'past', hex } : null);
    if (hex) $('#pp-title').focus({ preventScroll: true });
  },
  trail: (points) => setData(map, sources, 'trail', trailLines(points)),
  placeName: (place) => placeName(place),
  archiveNote: (host, notice, shown) => paintArchiveNote(host, notice, shown),
  toast: (text) => toast(text),
  announce: (text) => announce(text),
});

// ---------- boot

setupControls();
const search = new SearchBox(api, () => airports, {
  aircraft: (craft) => {
    const merged = store.upsert(craft, Date.now(), layer.animate);
    selectAircraft(merged.hex, true);
  },
  airport: (airport) => selectAirport(airport, true),
  callsign: (callsign) => void openCallsign(callsign),
}, () => routes && !gone.callsign);
const favourites = new Favourites({
  idle: syntheticCount > 0,
  ask,
  held: () => holdUntil,
  place: placeName,
  airport: (icao) => airportByIcao.get(icao),
  toast,
  announce,
  toggle: () => {
    if (open?.kind === 'favourites') return show(null);
    closePops();
    show(null);
    show({ kind: 'favourites' });
    $('#fv-title').focus({ preventScroll: true });
  },
  openAircraft: openNow,
  openLeg: (id) => void openLeg(id, true),
  openFlight: (callsign) => void openCallsign(callsign),
  openAirport: (icao) => {
    const airport = airportByIcao.get(icao);
    if (airport) selectAirport(airport, true);
    else toast('The airport list has not loaded.');
  },
  starred: (hexes) => {
    layer.starred = hexes;
    map?.triggerRepaint();
  },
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
  mapLib = ml;
  const link = parseLink(location.hash);
  const style = await Promise.race([comingStyle, wait(GRACE_MS)]);
  nameBasemap(styleId);
  const m = new ml.Map({
    container: 'map',
    style: style ?? plainStyle(styleId),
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
    layer.shade = shownStyle === 'light' ? 0.62 : 1;
    installLayers(m, layer, shownStyle, sources);
    if (!window.__skytrace.ready) {
      window.__skytrace.firstMapLoadMs = Math.round(performance.now() - started);
      window.__skytrace.ready = true;
      begin(link);
    }
  });
  if (!style) showStyle(styleId, comingStyle);
  m.on('click', onMapClick);
  m.on('mousemove', onMapHover);
  m.on('mouseout', () => (el.tip.hidden = true));
  m.on('dragstart', () => setFollow(false));
  m.on('moveend', () => {
    window.clearTimeout(moveTimer);
    moveTimer = window.setTimeout(onSettled, 350);
  });
}

function begin(link: Link) {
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
    // A link to a past moment never shows the live map first.
    if (link.at === undefined) {
      void poll();
      void loadAlerts();
    }
    void past.offer();
    // Again now that the map's own files have loaded.
    if (import.meta.env.PROD && 'serviceWorker' in navigator) void handShell().catch(() => undefined);
  }
  openLink(link);
  window.setInterval(tick, 1000);
  window.setInterval(() => {
    if (document.hidden || !layer.animate) return;
    paintLabels();
    paintTail();
  }, 250);
  tick();
}

/** Opens what a link names. The map position, when the link has one, is already set. */
function openLink(link: Link) {
  const fit = link.zoom === undefined;
  if (link.at !== undefined && !syntheticCount) {
    void past.enter(link.at, false, link.aircraft ?? null).then((ok) => {
      if (ok && link.flight) void openLeg(link.flight, fit);
    });
    return;
  }
  past.leave();
  if (link.aircraft) {
    if (!(open?.kind === 'aircraft' && open.hex === link.aircraft)) void openLinkedAircraft(link.aircraft, fit);
  } else if (link.flight) {
    if (!(open?.kind === 'leg' && open.id === link.flight)) void openLeg(link.flight, fit);
  } else if (link.airport) {
    pendingAirport = link.airport;
    openPendingAirport();
  } else if (link.callsign) {
    if (!(open?.kind === 'callsign' && open.callsign === link.callsign)) void openCallsign(link.callsign);
  } else if (link.view === 'stats') {
    if (open?.kind !== 'stats') void openStats();
  } else if (link.view === 'alerts') {
    if (open?.kind !== 'alerts') void openAlerts();
  }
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
    airportByIcao = new Map(airports.map((a) => [a.icao, a]));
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
  if (open?.kind === 'list') paintList();
  if (past.active) return past.viewMoved();
  if (!sameQuery(currentQuery(), query)) schedule(0);
  if (open?.kind === 'airport') paintAirport();
}

/** Asks again in `ms`, never sooner than a second after the last request, and never ahead of a backoff or a `Retry-After`. */
function schedule(ms: number) {
  window.clearTimeout(timer);
  if (document.hidden || past.active) return;
  timer = window.setTimeout(() => void poll(), waitBefore(ms, Date.now(), requestAt, failures, holdUntil));
}

async function poll() {
  const q = currentQuery();
  if (!q || document.hidden || past.active) return;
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
    paintGround(parseGround(body), parseInferredAirports(body));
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
  } else if (!past.active) {
    schedule(0);
    if (open?.kind === 'aircraft') void loadHistory(open.hex, true);
    if (Date.now() - alertsAt > SLOW_EVERY_MS) void loadAlerts();
  }
});
window.addEventListener('online', () => {
  failures = 0;
  schedule(0);
});

function onTraffic() {
  map?.triggerRepaint();
  const craft = selectedCraft();
  // An estimated position is not a point of the track.
  if (craft && !craft.parked && !craft.estimated && !craft.inferred) {
    const last = crumbs[crumbs.length - 1];
    if (!last || craft.fixAt > last.t + 2000) crumbs.push({ t: craft.fixAt, lat: craft.lat, lon: craft.lon, alt: craft.alt, gs: craft.gs });
    if (crumbs.length > 600) crumbs.shift();
    setData(map, sources, 'trail', trailLines(trackPoints()));
  }
  // The replies stopped listing the selected aircraft: look it up on its own so its panel stays current.
  if (craft && lookupDue(craft, Date.now(), lookupAt, LOOKUP_EVERY_MS)) void lookup(craft.hex);
  if (open?.kind === 'airport') paintAirport();
  if (open?.kind === 'list') paintList();
  tick();
}

async function lookup(hex: string): Promise<Craft | null> {
  if (!/^[0-9a-f]{6}$/.test(hex) || Date.now() < holdUntil) return null;
  lookupAt = Date.now();
  try {
    const body = await getJson(api, lookupPath(hex));
    // An aircraft last seen landing somewhere and not heard on the ground is in the reply's `inferred`.
    const [craft] = parseLookup(body, Date.now());
    if (!craft) return null;
    const held = store.get(hex);
    return held && !lookupReplaces(held, craft, Date.now()) ? held : store.upsert(craft, Date.now(), layer.animate);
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
  // The panel is named by the heading of the view it shows.
  if (kind) el.panel.setAttribute('aria-labelledby', el.views[kind].querySelector('h2')!.id);
  el.panel.hidden = !next;
  document.body.classList.toggle('panel-open', !!next);
  if (!next) el.panel.classList.remove('tall');
  const hex = next?.kind === 'aircraft' ? next.hex : null;
  if (next?.kind !== 'past') past.dropped();
  // The aircraft of a flight opened from a playback stays marked on the map.
  layer.selected = next?.kind === 'past' ? next.hex : next?.kind === 'leg' && past.active ? next.id.split('-')[0]! : hex;
  $('#g-aircraft').title = `Open the aircraft as it ${past.active ? 'was at this moment' : 'is now'}`;
  store.pin(hex);
  if (next?.kind !== 'airport') {
    board = null;
    apRoutes = null;
    apRoutesAt = 0;
  }
  if (next?.kind !== 'callsign') {
    callsignLegs = null;
    csRoutes = null;
  }
  favourites.shown(kind === 'favourites', starSubject(next));
  paintRouteMap();
  if (next?.kind !== 'leg') {
    stopReplay();
    ghost?.marker.remove();
    ghost = null;
    legTrack = null;
  }
  if (!hex) {
    flight = null;
    historyFor = '';
    legs = null;
    legsArchive = null;
    legsNext = null;
    legsEarlier = false;
    legsFor = '';
    crumbs = [];
    setFollow(false);
    setData(map, sources, 'trail', NO_LINES);
    setData(map, sources, 'tail', NO_LINES);
    setData(map, sources, 'probe', { type: 'FeatureCollection', features: [] });
  }
  map?.triggerRepaint();
  writeLink();
}

/** What the star on the open panel is about. An aircraft goes by its registration: its callsign is the flight's. */
function starSubject(next: Open): Subject | null {
  if (next?.kind === 'aircraft') return { kind: 'aircraft', id: next.hex, name: () => store.get(next.hex)?.reg ?? '' };
  if (next?.kind === 'callsign') return { kind: 'flight', id: next.callsign, name: () => next.callsign };
  if (next?.kind !== 'airport') return null;
  const { icao, iata, lat, lon } = next.airport;
  return { kind: 'airport', id: icao, name: () => placeName({ icao, iata, lat, lon }) };
}

function selectAircraft(hex: string, fly: boolean) {
  if (past.active) return selectPast(hex, fly);
  const craft = store.get(hex);
  if (!craft) return;
  const changed = !(open?.kind === 'aircraft' && open.hex === hex);
  if (changed) {
    show(null);
    show({ kind: 'aircraft', hex });
    $('#p-profile').replaceChildren(h('p', { class: 'empty', text: 'Loading the track…' }));
    $('#p-facts').replaceChildren();
    paintLegs();
    void loadHistory(hex, false);
    void loadLegs(hex);
    announce(`${title(craft)} selected. ${craft.inferred ? inferredText(craft.inferred, placeName(craft.inferred.airport)) + '.' : craft.parked ? 'Parked.' : altText(craft) + ', ' + speedText(craft) + '.'}`);
  }
  paintAircraft();
  // An inferred aircraft is shown at its airport, from far enough out to see it is the airport.
  if (fly) flyTo(craft.lat, craft.lon, craft.inferred ? Math.max(map?.getZoom() ?? 0, 10) : Math.max(map?.getZoom() ?? 0, craft.parked || craft.ground ? 12.5 : 8));
  if (changed) $('#p-title').focus({ preventScroll: true });
}

/** In a playback an aircraft is opened as it was at that moment, if anyone heard it then. */
function selectPast(hex: string, fly: boolean) {
  const craft = past.craft(hex);
  if (!craft) return toast(`${hex.toUpperCase()} was not heard at this moment.`);
  past.pick(hex);
  if (!map) return;
  // The panel or the bar may lie over it now: then the map brings it out.
  const { x, y } = map.project([craft.lon, craft.lat]);
  const [bar, panel] = [$('#past-bar'), el.panel].map((box) => box.getBoundingClientRect()) as [DOMRect, DOMRect];
  const covered = [bar, panel].some((box) => x > box.left - 20 && x < box.right + 20 && y > box.top - 20 && y < box.bottom);
  if (fly || covered) flyTo(craft.lat, craft.lon, fly ? Math.max(map.getZoom(), 8) : map.getZoom());
}

/** Opens an aircraft as it is now, for what is only about now: a favourite and its alerts. */
function openNow(hex: string) {
  if (past.active) past.leave();
  void openLinkedAircraft(hex, true);
}

async function openLinkedAircraft(hex: string, fly: boolean) {
  if (past.active) return selectPast(hex, fly);
  const craft = store.get(hex) ?? (await lookup(hex)) ?? (await lookupParked(hex));
  if (!craft) {
    toast(failures > 0 ? `Aircraft ${hex.toUpperCase()} could not be looked up: the server is not answering.` : `No aircraft ${hex.toUpperCase()} is known to the server right now.`);
    return;
  }
  selectAircraft(craft.hex, fly);
}

/** A parked aircraft is not in the backend's `/v2/hex`, and an older backend lists no estimated or inferred one there. A newer backend's search finds them by address. */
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
  // An airport's page is of now: in a playback it is a place to look at.
  if (past.active) return fly ? flyTo(airport.lat, airport.lon, Math.max(map?.getZoom() ?? 0, 10)) : undefined;
  show(null);
  show({ kind: 'airport', airport });
  // The routes are read after the board: until then the tab is not there to stay on.
  if (boardTab === 'routes') setBoardTab('arrivals');
  usualAll = false;
  if (fly) flyTo(airport.lat, airport.lon, Math.max(map?.getZoom() ?? 0, 10));
  else if (!syntheticCount) schedule(0);
  paintAirport();
  void loadBoard(airport);
  void loadWeather(airport);
  announce(`${airport.name} selected.`);
  $('#ap-title').focus({ preventScroll: true });
}

/** Where the target should land on screen, from the map's middle: clear of the open panel. */
function offset(): [number, number] {
  if (!open) return [0, 0];
  // In a playback the bar stands on a phone's sheet, and leaves less of the map.
  return phone.matches ? [0, -Math.round(innerHeight * (past.active ? 0.24 : 0.16))] : [-206, 0];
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
    const history = parseHistory(await getJson(api, historyPath(hex)));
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
  $('#p-profile-h').textContent = craft?.parked || craft?.inferred || flight?.times.ended ? 'Last flight' : 'Flight profile';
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
  // Estimated by the backend, and still listed: a pinned one the replies dropped is only quiet.
  const estimate = craft.estimated && now - (craft.heardAt ?? 0) < 60_000 ? craft.estimated : null;
  const heardAge = craft.estimated ? now - craft.estimated.lastAt : age;
  // "Estimated" is the backend's word for an aircraft nobody hears, at a place it worked out. A fix a few
  // seconds old is a fix: the aircraft is live, and the line beside the badge says how old its position is.
  const state = craft.inferred ? 'inferred' : craft.parked ? 'parked' : estimate ? 'estimated' : craft.estimated || age > 60_000 ? 'quiet' : 'live';
  const badge = $('#p-badge');
  badge.textContent = state[0]!.toUpperCase() + state.slice(1);
  badge.dataset.state = state;
  $('#p-seen').textContent = craft.inferred ? `last heard ${ageText(now - craft.inferred.since)}` : estimate ? estimatedText(estimate, now) : craft.parked || craft.estimated ? `last heard ${ageText(heardAge)}` : `position from ${ageText(age)}`;
  $('#p-title').textContent = title(craft);
  $('#p-sub').textContent = [craft.reg && craft.reg !== title(craft) ? craft.reg : '', craft.type, KIND_LABEL[craft.kind]].filter(Boolean).join(' · ');
  $('#p-strip').style.setProperty('--edge', craft.parked || craft.inferred ? '#93a0b2' : altitudeCss(craft.alt));
  // Nothing is measured of an aircraft that is only taken to stand somewhere.
  $('#p-alt').textContent = craft.inferred ? '—' : altText(craft);
  $('#p-gs').textContent = craft.inferred ? '—' : speedText(craft);
  $('#p-hdg').textContent = craft.inferred ? '—' : headingText(craft);
  const derived = craft.vrate === null && !craft.parked && !craft.ground && !craft.inferred ? climbRate(trackPoints(), now) : null;
  const rate = craft.vrate ?? derived;
  $('#p-rate-cell').hidden = rate === null;
  if (rate !== null) {
    $('#p-rate').textContent = rateText(rate);
    $('#p-rate-l').textContent = craft.vrate === null ? 'Vertical rate (est.)' : 'Vertical rate';
    $('#p-rate').title = craft.vrate === null ? 'Worked out from the last two points of the recorded track' : '';
  }
  const squawk = craft.parked ? '' : (craft.squawk ?? '');
  $('#p-squawk-cell').hidden = !squawk;
  $('#p-squawk').textContent = squawk;
  const emergency = craft.parked ? '' : (craft.emergency ?? '');
  const alertLine = $('#p-alert');
  alertLine.hidden = !emergency;
  if (emergency) {
    alertLine.textContent = `${emergencyLabel(emergency)}${squawk ? ` · squawk ${squawk}` : ''}`;
    alertLine.dataset.level = isDistress(emergency) ? 'distress' : 'priority';
  }
  // The cells sit two to a row: mark the right-hand ones, and let the last span the row when it is alone.
  const cells = Array.from(document.querySelectorAll<HTMLElement>('#p-cells > div')).filter((cell) => !cell.hidden);
  cells.forEach((cell, i) => cell.classList.toggle('right', i % 2 === 1));
  $('#p-cells').classList.toggle('odd', cells.length % 2 === 1);
  $('#a-history').hidden = !craft.callsign || !routes || gone.callsign;
  $('#p-reg').textContent = craft.reg || '—';
  $('#p-type').textContent = craft.type || '—';
  $('#p-hex').textContent = craft.hex.toUpperCase();
  const p = positionAt(craft, now, layer.animate);
  $('#p-pos').textContent = craft.inferred ? 'not heard' : `${p.lat.toFixed(3)}, ${p.lon.toFixed(3)}`;

  const facts: Fact[] = [];
  if (craft.inferred) {
    const at = craft.inferred;
    const out = [at.lastKm !== null ? `${Math.round(at.lastKm).toLocaleString('en-US')} km out` : '', at.lastAlt !== null ? `at ${at.lastAlt.toLocaleString('en-US')} ft` : ''].filter(Boolean).join(' ');
    facts.push({ label: 'Where', value: inferredText(at, placeName(at.airport)) });
    facts.push({ label: 'Last fix', value: [localClock(at.since), out].filter(Boolean).join(', ') });
  }
  if (craft.parked && craft.parkedAt) facts.push({ label: 'Parked at', value: placeName(craft.parkedAt) });
  if (craft.parked && craft.parkedSince !== null) facts.push({ label: 'Parked since', value: parkedFact(craft.parkedSince, now) });
  // A parked aircraft stays listed through 30 days of silence: how long it has been says how far to trust it.
  if (craft.parked && silentFor(heardAge)) facts.push({ label: 'Transponder', value: silentFor(heardAge) });
  if (estimate) facts.push({ label: 'Estimate', value: estimateFact(estimate) });
  // The backend's own leg names the airports and the take-off. Without one, the times are read from the track.
  const leg = currentLeg(craft);
  if (leg) facts.push(...legFacts(leg, now, placeName));
  else if (flight) facts.push(...flightFacts(flight.times, now));
  const host = $('#p-facts');
  const text = facts.map((f) => f.label + f.value).join('|');
  if (host.dataset.text !== text) {
    host.dataset.text = text;
    host.replaceChildren(...facts.map((f) => h('div', null, h('dt', { text: f.label }), h('dd', { text: f.value }))));
  }
  // What is left is measured from where the aircraft is now, as the backend measures it from its last fix.
  const to = leg?.predicted?.destination;
  paintExpect($('#p-expect'), leg, to ? kmBetween(p.lat, p.lon, to.lat, to.lon) : 0, now);
}

/**
 * The "expected" box of a flight in the air: where it is expected to land, how much of the way is
 * behind it, when it should land and what the guess rests on. Hidden when the backend predicts
 * nothing, as an older one never does. It stands apart from the observed facts and says it is a prediction.
 */
function paintExpect(host: HTMLElement, leg: Leg | null, remainingKm: number, now: number) {
  const p = leg?.predicted ?? null;
  host.hidden = !p || !leg;
  if (!p || !leg) {
    host.dataset.text = '';
    return;
  }
  const facts = expectFacts(p, remainingKm, now, placeName);
  const done = progress(leg, p.destination, remainingKm);
  const pct = done === null ? null : Math.round(done * 100);
  const text = [leg.id, pct, ...facts.map((f) => f.label + f.value)].join('|');
  if (host.dataset.text === text) return;
  host.dataset.text = text;
  const hadFocus = host.contains(document.activeElement);
  const airport = airportByIcao.get(p.destination.icao);
  const to = placeCode(p.destination);
  const parts = [
    h('p', { class: 'eyebrow' }, h('span', { class: 'badge', 'data-state': 'expected', text: 'Expected' }), h('span', { text: 'a prediction, not a schedule' })),
    h('div', { class: 'expect-line' },
      h('b', { text: placeCode(leg.origin) || '—' }),
      pct === null
        ? h('i', { class: 'meter none', 'aria-hidden': 'true' })
        : h('div', { class: 'meter', role: 'progressbar', 'aria-valuemin': 0, 'aria-valuemax': 100, 'aria-valuenow': pct, 'aria-label': `Share of the way to ${to} flown, if it lands there`, style: `--done:${pct}%` }),
      airport
        ? h('button', { type: 'button', class: 'expect-to', title: `Open ${airport.name}`, onclick: () => selectAirport(airport, true) }, to)
        : h('b', { class: 'expect-to', text: to }),
    ),
    pct === null ? null : h('p', { class: 'expect-pct', text: `${pct}% of the way, if it lands at ${to}` }),
    h('dl', { class: 'facts' }, ...facts.map((f) => h('div', null, h('dt', { text: f.label }), h('dd', { text: f.value })))),
  ];
  host.replaceChildren(...parts.filter((node) => node !== null));
  if (hadFocus) host.querySelector<HTMLElement>('button')?.focus({ preventScroll: true });
}

function paintTail() {
  const craft = selectedCraft();
  const points = trackPoints();
  // With no track to hand, the line to an estimated position starts where the aircraft was last heard.
  const heard = craft?.estimated ? { t: craft.estimated.lastAt, lat: craft.estimated.lastLat, lon: craft.estimated.lastLon, alt: craft.alt, gs: craft.gs } : undefined;
  const last = points[points.length - 1] ?? heard;
  if (!craft || craft.parked || craft.inferred || !last || (flight?.times.ended && !craft.estimated)) {
    if (sources.tail.features.length) setData(map, sources, 'tail', NO_LINES);
    return;
  }
  const now = Date.now();
  const p = positionAt(craft, now, layer.animate);
  // Nobody heard the way to an estimated position: it is dashed, like a silence in the track.
  if (craft.estimated) setData(map, sources, 'tail', estimateLine(last, { lat: p.lat, lon: p.lon, alt: craft.alt }));
  else setData(map, sources, 'tail', trailLines([last, { t: last.t + 1, lat: p.lat, lon: p.lon, alt: craft.alt, gs: craft.gs }]));
}

// ---------- flights the backend recorded

/**
 * One request to a flight route. Null when this backend does not have it: it answered 404, or with
 * something that is not the reply. Any other failure throws, and a `Retry-After` holds every
 * automatic request as it does for the map.
 */
async function ask<T>(path: string, parse: (body: unknown) => T | null): Promise<T | null> {
  if (Date.now() < holdUntil) throw new ApiError(429);
  try {
    return parse(await getJson(api, path));
  } catch (error) {
    if (error instanceof ApiError && error.status === 404) return null;
    if (error instanceof ApiError && error.retryAfterS) holdUntil = Math.max(holdUntil, heldUntil(Date.now(), error.retryAfterS));
    throw error;
  }
}

/**
 * "BCN · Barcelona", from the airport list bundled with the app: the backend sends an airport's codes only.
 * A heliport or a small airfield is not in that list, and comes with its name.
 */
function placeName(place: Place): string {
  if (place.name) return place.name;
  const airport = airportByIcao.get(place.icao);
  const code = place.iata || place.icao;
  return airport ? `${code} · ${airport.city || airport.name}` : code;
}

const placeCode = (place: Place | null) => (place ? place.iata || place.name || place.icao : '');
const legTitle = (leg: { callsign: string; reg: string; hex: string }) => leg.callsign || leg.reg || leg.hex.toUpperCase();
const legColour = (leg: Leg) => (leg.status === 'airborne' ? GREEN : leg.status === 'lost' ? 'var(--amber)' : GREY);

/** "07:02–09:10", or "07:02–now" for a leg in the air. */
function legClock(leg: Leg, now: number): string {
  const { from, to } = legSpan(leg, now);
  return `${localClock(from)}–${leg.status === 'airborne' ? 'now' : localClock(to)}`;
}

/** The newest leg, when it is the flight the panel is about: the one in the air, or the last one flown. */
function currentLeg(craft: Craft): Leg | null {
  const leg = legs?.[0];
  // A flight from an archive is never the one the panel is about: Skytrace did not hear it.
  if (!leg || leg.source || leg.hex !== craft.hex) return null;
  // One last seen landing is on the leg that came down, which is its last flight.
  if (craft.inferred) return leg.status === 'landed' && (!craft.inferred.legId || leg.id === craft.inferred.legId) ? leg : null;
  // An estimated aircraft is on the leg it was lost on, which the backend closes after half an hour.
  if (craft.estimated) return leg.status === 'landed' ? null : leg;
  const flying = !craft.parked && !craft.ground;
  return flying === (leg.status === 'airborne') ? leg : null;
}

async function loadLegs(hex: string) {
  if (syntheticCount || gone.flights || !/^[0-9a-f]{6}$/.test(hex)) return;
  legsFor = hex;
  legsAt = Date.now();
  let found: AircraftLegs | null;
  try {
    found = await ask(flightsPath(hex), parseAircraftLegs);
  } catch {
    // What is shown stays, and it is asked again in five minutes.
    return;
  }
  if (found === null) gone.flights = true;
  else routes = true;
  if (legsFor !== hex || open?.kind !== 'aircraft' || open.hex !== hex) return;
  if (found && legs && legsEarlier && found.nextBefore !== null) {
    // The earlier pages on screen stay under the first page as it is now, with their own way on.
    legs = joinLegs(found.legs, legs);
    legsArchive = found.archive ?? legsArchive;
  } else {
    legs = found?.legs ?? null;
    legsArchive = found?.archive ?? null;
    legsNext = found?.nextBefore ?? null;
    legsEarlier = false;
  }
  paintLegs();
  paintAircraft();
}

/** The page of flights before those listed: the rest the backend heard, then those of the archive. */
async function loadEarlierLegs() {
  const hex = legsFor;
  const from = legsNext;
  if (!legs || from === null) return;
  const button = $<HTMLButtonElement>('#p-legs-earlier');
  button.disabled = true;
  let found: AircraftLegs | null = null;
  try {
    found = await ask(flightsPath(hex, 20, from), parseAircraftLegs);
  } catch {
    toast('The earlier flights did not load. Try again in a moment.');
  }
  button.disabled = false;
  if (!found || !legs || legsFor !== hex || legsNext !== from || open?.kind !== 'aircraft' || open.hex !== hex) return;
  const had = legs.length;
  legs = joinLegs(legs, found.legs);
  legsArchive = found.archive ?? legsArchive;
  // A backend that sent the same flights again knows no pages: there is no way on.
  legsNext = found.nextBefore !== null && found.nextBefore < from ? found.nextBefore : null;
  legsEarlier = true;
  paintLegs();
  announce(legs.length > had ? `${legs.length - had} earlier flights shown.` : 'No earlier flights.');
}

async function loadEarlierCallsign() {
  const shown = callsignLegs;
  const from = shown?.nextBefore ?? null;
  if (open?.kind !== 'callsign' || !shown || from === null) return;
  const callsign = open.callsign;
  const button = $<HTMLButtonElement>('#c-earlier');
  button.disabled = true;
  let found: CallsignLegs | null = null;
  try {
    found = await ask(callsignPath(callsign, 40, from), parseCallsignLegs);
  } catch {
    toast('The earlier flights did not load. Try again in a moment.');
  }
  button.disabled = false;
  if (!found || callsignLegs !== shown || open?.kind !== 'callsign' || open.callsign !== callsign) return;
  const joined = joinLegs(shown.legs, found.legs);
  const nextBefore = found.nextBefore !== null && found.nextBefore < from ? found.nextBefore : null;
  callsignLegs = { ...shown, legs: joined, archive: found.archive ?? shown.archive, nextBefore };
  paintCallsign();
  announce(joined.length > shown.legs.length ? `${joined.length - shown.legs.length} earlier flights shown.` : 'No earlier flights.');
}

/**
 * `expected` rows are predictions: their mark is a ring, not the solid dot of something heard.
 * A row that says a prediction, expected or not, may take two lines, so how sure it is is never cut off.
 */
function legRow(leg: Leg, name: string, detail: string, time: string, expected = false, hollow = false): HTMLElement {
  // A leg's row wraps: on one line the registration was cut to "G-ZBK…" and the time flown to "12 h 42…".
  return h('li', null,
    h('button', { type: 'button', class: 'wrap', 'data-key': leg.id, 'data-leg': leg.id, onclick: () => void openLeg(leg.id, true) },
      // A ring is something worked out, a dot something heard: an inferred landing gets the ring, in grey.
      h('i', { class: expected || hollow ? 'swatch ring' : 'swatch', style: expected ? `color:${GREEN}` : hollow ? `color:${GREY}` : `background:${legColour(leg)}` }),
      h('b', { text: name }),
      h('span', { text: detail }),
      h('time', { text: time }),
    ),
  );
}

/**
 * The notice that adsb.lol's licence asks to be shown with what is made from its archive, with
 * links to the database and the licence. Shown only where an archive flight is on screen.
 */
function paintArchiveNote(el: HTMLElement, notice: ArchiveNotice | null, shown: boolean) {
  el.hidden = !notice || !shown;
  if (!notice || !shown) return;
  const link = (href: string, text: string) => (href.startsWith('https://') ? [' ', h('a', { href, target: '_blank', rel: 'noopener noreferrer', text })] : []);
  el.replaceChildren('Flights marked "', notice.source, '" were not heard by Skytrace. ', notice.notice, ...link(notice.url, 'Database'), ...link(notice.licenceUrl, notice.licence || 'Licence'));
}

function paintLegs() {
  const box = $('#p-legs-box');
  box.hidden = gone.flights || legs === null;
  if (box.hidden || !legs) return;
  paintArchiveNote($('#p-legs-archive'), legsArchive, legs.some((leg) => leg.source));
  $('#p-legs-more').hidden = legsNext === null;
  const now = Date.now();
  fillRows($('#p-legs'), [{
    heading: '',
    rows: legs.map((leg) => {
      const how = leg.status === 'airborne' ? (leg.predicted ? `in the air, ${expectShort(leg.predicted)}` : 'in the air') : leg.status === 'lost' ? 'contact lost' : durationText(leg, now);
      // A callsign is said only when it is not the one in the panel's title.
      const other = leg.callsign && leg.callsign !== selectedCraft()?.callsign ? leg.callsign : '';
      return legRow(leg, routeText(leg) || '— → —', [legClock(leg, now), how, other, leg.source].filter(Boolean).join(' · '), localDay(leg.takeoff ?? leg.firstSeen));
    }),
    empty: 'No flight of this aircraft was recorded in the last 30 days.',
  }]);
}

// ---------- one flight leg and its replay

function closeLeg(message: string) {
  if (open?.kind === 'leg') show(null);
  toast(message);
}

async function openLeg(id: string, fit: boolean) {
  show(null);
  show({ kind: 'leg', id });
  $('#g-title').textContent = id.split('-')[0]!.toUpperCase();
  $('#g-sub').textContent = '';
  $('#g-day').textContent = '';
  $('#g-badge').textContent = 'Flight';
  $('#g-route').hidden = true;
  $('#g-facts').replaceChildren();
  // The last leg's prediction is not this one's.
  paintExpect($('#g-expect'), null, 0, 0);
  $('#g-body').hidden = true;
  $('#g-wait').hidden = false;
  $('#g-wait').textContent = 'Loading the flight…';
  $('#g-title').focus({ preventScroll: true });
  await loadLeg(id, fit, false);
}

async function loadLeg(id: string, fit: boolean, quiet: boolean) {
  if (syntheticCount) return closeLeg('Simulated aircraft have no recorded flights.');
  legAt = Date.now();
  let found: LegTrack | null;
  try {
    found = await ask(legPath(id), parseLegTrack);
  } catch {
    if (!quiet && open?.kind === 'leg' && open.id === id) $('#g-wait').textContent = 'The flight did not load. Close this and try again in a moment.';
    return;
  }
  if (open?.kind !== 'leg' || open.id !== id) return;
  if (!found) {
    if (!quiet) closeLeg('That flight is not on the server. Flights it heard are kept for 30 days, and an older server keeps none.');
    return;
  }
  routes = true;
  const first = !legTrack;
  legTrack = found;
  const { points } = found;
  setData(map, sources, 'trail', trailLines(points));
  $('#g-wait').hidden = points.length >= 2;
  $('#g-wait').textContent = 'No track was recorded for this flight.';
  $('#g-body').hidden = points.length < 2;
  paintLeg();
  if (points.length >= 2) {
    renderProfile($('#g-profile'), points, (p) => {
      if (p && !replay.playing) setReplay(p.t);
    });
    // A leg in the air grows while it is open. The replay stays where it was left.
    setReplay(first ? points[0]!.t : replay.t);
    if (first && fit) fitTrack();
  }
  if (first) announce(`Flight ${legTitle(found.leg)} ${routeText(found.leg)} opened. ${STATUS_LABEL[found.leg.status]}.`);
}

function paintLeg() {
  if (!legTrack) return;
  const { leg } = legTrack;
  const now = Date.now();
  const badge = $('#g-badge');
  badge.textContent = STATUS_LABEL[leg.status];
  badge.dataset.state = leg.status === 'airborne' ? 'live' : leg.status === 'lost' ? 'estimated' : 'parked';
  $('#g-day').textContent = localDay(leg.takeoff ?? leg.firstSeen);
  $('#g-title').textContent = legTitle(leg);
  $('#g-sub').textContent = [leg.reg && leg.reg !== legTitle(leg) ? leg.reg : '', leg.type, leg.hex.toUpperCase(), leg.source].filter(Boolean).join(' · ');
  paintArchiveNote($('#g-archive'), legTrack.archive, leg.source !== '');
  $('#g-strip').style.setProperty('--edge', leg.maxAlt === null ? GREY : altitudeCss(leg.maxAlt));
  const end = (place: Place | null, missing: string) => {
    const airport = place ? airportByIcao.get(place.icao) : undefined;
    const what = place?.kind === 'heliport' ? 'Heliport' : place?.kind === 'airfield' ? 'Airfield' : 'Airport';
    const body = [h('b', { text: placeCode(place) || '—' }), h('span', { text: place ? (airport ? airport.city || airport.name : what) : missing })];
    return airport ? h('button', { type: 'button', title: `Open ${airport.name}`, onclick: () => selectAirport(airport, true) }, ...body) : h('div', null, ...body);
  };
  const route = $('#g-route');
  route.hidden = false;
  route.replaceChildren(
    end(leg.origin, leg.takeoff === null ? 'First heard in the air' : 'Not near a known airport'),
    h('i', { 'aria-hidden': 'true', text: '→' }),
    end(leg.destination, leg.status === 'airborne' ? (leg.predicted ? `Still in the air, expected ${placeCode(leg.predicted.destination)}` : 'Still in the air') : leg.status === 'lost' ? 'Contact lost' : 'Not near a known airport'),
  );
  // The leg is read again once a minute while it flies, so what is left is as of its last fix.
  paintExpect($('#g-expect'), leg, leg.predicted?.remainingKm ?? 0, now);
  const facts = legFacts(leg, now, placeName).filter((f) => f.label !== 'From' && f.label !== 'To');
  if (leg.distanceKm > 0) facts.push({ label: 'Distance flown', value: `${Math.round(leg.distanceKm).toLocaleString('en-US')} km · ${Math.round(leg.distanceKm / 1.852).toLocaleString('en-US')} nm` });
  if (leg.maxAlt !== null) facts.push({ label: 'Highest', value: `${leg.maxAlt.toLocaleString('en-US')} ft` });
  if (leg.touchAndGoes > 0) facts.push({ label: 'Touch-and-goes', value: String(leg.touchAndGoes) });
  $('#g-facts').replaceChildren(...facts.map((f) => h('div', null, h('dt', { text: f.label }), h('dd', { text: f.value }))));
  $('#g-history').hidden = !leg.callsign || gone.callsign;
}

/** Moves the map to hold the whole track, clear of the panel. */
function fitTrack() {
  const points = legTrack?.points ?? [];
  if (!map || points.length < 2) return;
  const lons = unwrapLons(points.map((p) => p.lon));
  const lats = points.map((p) => p.lat);
  const padding = phone.matches
    ? { top: 130, bottom: Math.round(innerHeight * 0.42) + 40, left: 80, right: 110 }
    : { top: 90, bottom: 80, left: 100, right: 500 };
  map.fitBounds([[Math.min(...lons), Math.min(...lats)], [Math.max(...lons), Math.max(...lats)]], { padding, maxZoom: 11, duration: reduced.matches ? 0 : 900 });
}

/** Puts the replay at `t`: the ghost aircraft on the map, the scrubber and the readout. */
function setReplay(t: number) {
  // The map is at a moment of its own: a second clock on it would be taken for the first.
  if (past.active) return;
  const points = legTrack?.points ?? [];
  const fix = replayAt(points, t);
  if (!fix || !map || !mapLib || !legTrack) return;
  const from = points[0]!.t;
  const to = points[points.length - 1]!.t;
  replay.t = fix.t;
  if (!ghost) {
    const kind = kindFor(legTrack.leg.type, '');
    const icon = s('svg', { viewBox: '-14 -14 28 28', width: 34, height: 34, 'aria-hidden': 'true' }, s('path', { d: shapePath(kind === 'vehicle' ? 'unknown' : kind) }));
    const tag = h('span', { class: 'ghost-tag' });
    const marker = new mapLib.Marker({ element: h('div', { class: 'ghost' }, icon, tag) }).setLngLat([fix.lon, fix.lat]).addTo(map);
    ghost = { marker, icon, tag };
  }
  const text = [localClock(fix.t), fix.alt <= 0 ? 'On ground' : `${Math.round(fix.alt).toLocaleString('en-US')} ft`, `${Math.round(fix.gs).toLocaleString('en-US')} kt`];
  ghost.marker.setLngLat([fix.lon, fix.lat]);
  ghost.icon.style.transform = `rotate(${fix.track.toFixed(1)}deg)`;
  ghost.icon.style.color = altitudeCss(fix.alt);
  ghost.tag.textContent = fix.silent ? `${text[0]} · not heard here` : text.join(' · ');
  const box = ghost.marker.getElement();
  box.classList.toggle('silent', fix.silent);
  // Near a side of the map the label hangs inwards, so it is not cut off.
  const x = map.project([fix.lon, fix.lat]).x;
  box.classList.toggle('at-left', x < 110);
  box.classList.toggle('at-right', x > map.getCanvas().clientWidth - 110);
  const scrub = $<HTMLInputElement>('#r-scrub');
  const step = String(toStep(fix.t, from, to, SCRUB_STEPS));
  if (scrub.value !== step) scrub.value = step;
  const say = fix.silent ? `${text[0]}, not heard here` : text.join(', ');
  if (scrub.getAttribute('aria-valuetext') !== say) scrub.setAttribute('aria-valuetext', say);
  scrub.style.setProperty('--done', `${(Number(step) / SCRUB_STEPS) * 100}%`);
  const read = $('#r-read');
  const cells = fix.silent ? [text[0]!, 'Not heard here: the line is straight across the silence'] : text;
  if (read.dataset.text !== cells.join('|')) {
    read.dataset.text = cells.join('|');
    read.replaceChildren(...cells.map((cell) => h('span', { text: cell })));
  }
  // The replay runs on without the reader: keep the aircraft on the map.
  if (replay.playing && !map.isMoving()) {
    const p = map.project([fix.lon, fix.lat]);
    const canvas = map.getCanvas();
    const right = canvas.clientWidth - (phone.matches ? 40 : 440);
    const bottom = canvas.clientHeight - (phone.matches ? Math.round(innerHeight * 0.42) : 40);
    if (p.x < 40 || p.x > right || p.y < 90 || p.y > bottom) map.easeTo({ center: [fix.lon, fix.lat], duration: reduced.matches ? 0 : 600, offset: offset() });
  }
}

function playReplay() {
  const points = legTrack?.points ?? [];
  if (points.length < 2) return;
  const from = points[0]!.t;
  const to = points[points.length - 1]!.t;
  // Play from the end starts over.
  if (replay.t >= to) setReplay(from);
  replay.playing = true;
  replay.last = performance.now();
  paintPlay();
  const frame = (now: number) => {
    if (!replay.playing) return;
    const next = advance(replay.t, now - replay.last, replay.speed, from, to);
    replay.last = now;
    setReplay(next.t);
    if (next.ended) return stopReplay();
    replay.frame = requestAnimationFrame(frame);
  };
  replay.frame = requestAnimationFrame(frame);
}

function stopReplay() {
  replay.playing = false;
  cancelAnimationFrame(replay.frame);
  paintPlay();
}

function paintPlay() {
  const button = $('#r-play');
  // The label says what the button does next, so it carries no pressed state as well.
  button.textContent = replay.playing ? 'Pause' : 'Play';
  button.dataset.playing = String(replay.playing);
}

// ---------- a flight number across days

async function openCallsign(callsign: string) {
  if (syntheticCount) return toast('Simulated aircraft have no recorded flights.');
  show(null);
  show({ kind: 'callsign', callsign });
  $('#c-title').textContent = callsign;
  $('#c-sub').textContent = '';
  $('#c-count').textContent = '';
  $('#c-live').hidden = true;
  // The last flight number's usual routes are not this one's, and these may never load.
  paintCallsignRoutes();
  $('#c-rows').replaceChildren(h('p', { class: 'empty', text: 'Loading the flights…' }));
  $('#c-title').focus({ preventScroll: true });
  let found: CallsignLegs | null;
  try {
    found = await ask(callsignPath(callsign), parseCallsignLegs);
  } catch {
    if (open?.kind === 'callsign' && open.callsign === callsign) $('#c-rows').replaceChildren(h('p', { class: 'empty', text: 'The flights did not load. Close this and try again in a moment.' }));
    return;
  }
  if (found === null) gone.callsign = true;
  else routes = true;
  if (open?.kind !== 'callsign' || open.callsign !== callsign) return;
  if (!found) {
    show(null);
    return toast('This server does not keep flight history yet.');
  }
  callsignLegs = found;
  paintCallsign();
  const old = found.legs.filter((leg) => leg.source).length;
  announce(old ? `${callsign}: ${found.legs.length} flights, ${old} of them from ${found.archive?.source || 'an archive'}.` : `${callsign}: ${found.legs.length} flights in the last 30 days.`);
  void loadCallsignRoutes(callsign);
}

/** The routes a flight number was heard flying, and the ones published for it. A backend without the route shows nothing. */
async function loadCallsignRoutes(callsign: string) {
  if (gone.callsignRoutes) return;
  let found: CallsignRoutes | null;
  try {
    found = await ask(callsignRoutesPath(callsign), parseCallsignRoutes);
  } catch {
    // The flights are listed without their usual routes.
    return;
  }
  if (found === null) gone.callsignRoutes = true;
  if (open?.kind !== 'callsign' || open.callsign !== callsign) return;
  csRoutes = found;
  paintCallsignRoutes();
}

function paintCallsignRoutes() {
  const found = csRoutes;
  const published = found ? publishedOnly(found) : [];
  const box = $('#c-routes');
  box.hidden = !found || (!found.routes.length && !published.length);
  paintRouteMap();
  if (box.hidden || !found) return;
  const now = Date.now();
  const routeName = (r: { origin: Place; destination: Place }) => `${placeCode(r.origin)} → ${placeCode(r.destination)}`;
  fillRows($('#c-route-rows'), [
    {
      heading: 'Usual routes',
      rows: found.routes.map((r) => h('li', null,
        h('div', { class: 'bar', style: `--share:${r.share.toFixed(3)}` },
          h('i', { class: 'swatch', style: 'background:var(--gold)' }),
          h('b', { text: routeName(r) }),
          h('span', { text: `${routeDetail(r, now)}${r.predicts ? ` · expected for its next flight from ${placeCode(r.origin)}` : ''}` }),
          h('time', { title: `Share of this flight number's flights from ${placeCode(r.origin)}, recent ones counting more`, text: `${Math.round(r.share * 100)}%` }),
        ))),
      empty: 'No route has been heard often enough to call usual. A landing must be heard at both ends.',
    },
    ...(published.length ? [{
      heading: 'Published, not heard here',
      rows: published.map((r) => h('li', null,
        h('div', { class: 'bar' },
          h('i', { class: 'swatch ring', style: 'color:var(--gold)' }),
          h('b', { text: routeName(r) }),
          h('span', { text: `VRS standing data${found.standingAsOf ? ` as of ${found.standingAsOf}` : ''} · ${distanceText(r.distanceKm)}` }),
        ))),
      empty: '',
    }] : []),
  ]);
}

// ---------- routes drawn on the map

/** The lines for what is open: an airport's Routes tab, or a flight number's routes. Nothing otherwise. */
function paintRouteMap() {
  const from = open?.kind === 'airport' && board && boardTab === 'routes' ? apRoutes : open?.kind === 'callsign' ? csRoutes : null;
  if (from === routeMapOf) return;
  routeMapOf = from;
  const next: RouteMap = !from ? NO_ROUTES : 'airport' in from ? airportRouteMap(from) : callsignRouteMap(from);
  setData(map, sources, 'routes', next.lines);
  setData(map, sources, 'routeEnds', next.ends);
}

/** Moves the map to hold every route line, clear of the panel. */
function fitRoutes() {
  const box = routeBounds({ lines: sources.routes, ends: sources.routeEnds });
  if (!map || !box) return;
  const padding = phone.matches
    ? { top: 110, bottom: Math.round(innerHeight * 0.42) + 30, left: 40, right: 60 }
    : { top: 90, bottom: 70, left: 90, right: 470 };
  map.fitBounds([[box[0], box[1]], [box[2], box[3]]], { padding, maxZoom: 9, duration: reduced.matches ? 0 : 900 });
}

function setBoardTab(tab: BoardTab) {
  boardTab = tab;
  for (const input of document.querySelectorAll<HTMLInputElement>('input[name="ap-tab"]')) input.checked = input.value === tab;
}

function paintCallsign() {
  if (open?.kind !== 'callsign' || !callsignLegs) return;
  const { legs: found, tried } = callsignLegs;
  const asked = open.callsign;
  const others = tried.filter((x) => x !== asked);
  const now = Date.now();
  const old = found.filter((leg) => leg.source).length;
  $('#c-count').textContent = old ? `${found.length} ${found.length === 1 ? 'flight' : 'flights'}, ${old} from an archive` : `${found.length} ${found.length === 1 ? 'flight' : 'flights'} in 30 days`;
  paintArchiveNote($('#c-archive'), callsignLegs.archive, old > 0);
  $('#c-more').hidden = callsignLegs.nextBefore === null;
  $('#c-sub').textContent = others.length ? `Also looked up as ${others.join(', ')}` : 'Callsign as the aircraft sends it';
  const flying = found.find((leg) => leg.status === 'airborne');
  const live = $('#c-live');
  live.hidden = !flying;
  live.dataset.hex = flying?.hex ?? '';
  const days = groupByDay(found, (leg) => leg.takeoff ?? leg.firstSeen, localDay);
  fillRows($('#c-rows'), days.length ? days.map((day) => ({
    heading: day.day,
    count: null,
    rows: day.items.map((leg) => {
      const detail = [leg.callsign !== asked ? leg.callsign : '', leg.status === 'airborne' ? (leg.predicted ? `in the air, ${expectShort(leg.predicted)}` : 'in the air') : leg.status === 'lost' ? 'contact lost' : durationText(leg, now), leg.reg, leg.type, leg.source].filter(Boolean).join(' · ');
      return legRow(leg, routeText(leg) || '— → —', detail, legClock(leg, now));
    }),
    empty: '',
  })) : [{ heading: '', rows: [], empty: `No flight was heard as ${tried.join(' or ') || asked} in the last 30 days. A callsign must be whole: IBE317 does not find IBE0317.` }]);
}

// ---------- emergencies and statistics

async function loadAlerts() {
  if (syntheticCount || gone.emergencies || document.hidden) return;
  alertsAt = Date.now();
  try {
    const found = await ask(EMERGENCIES_PATH, (body) => parseEmergencies(body, Date.now()));
    if (found === null) gone.emergencies = true;
    else {
      routes = true;
      alertsOkAt = Date.now();
    }
    alerts = found ?? [];
  } catch {
    // The last list stays until it is three minutes old: paintAlerts drops it then.
  }
  paintAlerts();
}

function paintAlerts() {
  // A list that could not be read again for three minutes says nothing about now.
  const fresh = Date.now() - alertsOkAt < 180_000;
  const shown = fresh ? alerts : [];
  const distress = shown.filter((c) => isDistress(c.emergency ?? ''));
  const chip = $('#alert');
  chip.hidden = !shown.length;
  if (shown.length) {
    const n = distress.length || shown.length;
    const text = distress.length ? `${n} ${n === 1 ? 'emergency' : 'emergencies'}` : `${n} priority ${n === 1 ? 'flight' : 'flights'}`;
    if (chip.textContent !== text) chip.textContent = text;
    chip.dataset.level = distress.length ? 'distress' : 'priority';
  }
  $('#b-stats').hidden = !routes || gone.stats;
  if (open?.kind !== 'alerts') return;
  const priority = shown.filter((c) => !isDistress(c.emergency ?? ''));
  $('#e-count').textContent = !alertsOkAt ? '' : fresh ? `read ${ageText(Date.now() - alertsOkAt)}` : 'could not be read';
  const row = (c: Craft) => h('li', null,
    h('button', { type: 'button', 'data-key': c.hex, 'data-hex': c.hex, onclick: () => {
      store.upsert(c, Date.now(), layer.animate);
      selectAircraft(c.hex, true);
    } },
      h('i', { class: 'swatch', style: `background:${isDistress(c.emergency ?? '') ? '#ff6b5e' : 'var(--amber)'}` }),
      h('b', { text: title(c) }),
      h('span', { text: [emergencyLabel(c.emergency ?? ''), c.type, c.ground ? 'on ground' : c.alt ? altText(c) : ''].filter(Boolean).join(' · ') }),
      h('time', { text: c.squawk ?? '' }),
    ),
  );
  fillRows($('#e-rows'), !shown.length
    ? [{ heading: '', rows: [], empty: !alertsOkAt ? 'Reading the list…' : fresh ? 'No aircraft is declaring an emergency right now.' : 'The list could not be read. It is tried again every minute.' }]
    : [
        ...(distress.length ? [{ heading: 'Emergency', rows: distress.map(row), empty: '' }] : []),
        ...(priority.length ? [{ heading: 'Asking for priority', rows: priority.map(row), empty: '' }] : []),
      ]);
}

async function openAlerts() {
  if (syntheticCount) return toast('Simulated aircraft declare no emergencies.');
  if (gone.emergencies) return toast('This server does not list emergencies yet.');
  show(null);
  show({ kind: 'alerts' });
  paintAlerts();
  $('#e-title').focus({ preventScroll: true });
  await loadAlerts();
  if (gone.emergencies && open?.kind === 'alerts') {
    show(null);
    toast('This server does not list emergencies yet.');
  }
}

async function loadStats() {
  if (syntheticCount || gone.stats) return;
  statsAt = Date.now();
  try {
    const found = await ask(STATS_PATH, parseStats);
    if (found === null) gone.stats = true;
    else routes = true;
    stats = found;
    statsOkAt = Date.now();
    statsFailed = false;
  } catch {
    // The numbers shown stay, dated by the reading that gave them.
    statsFailed = true;
    if (open?.kind === 'stats' && stats) $('#s-age').textContent = statsAge(Date.now());
    if (!stats && open?.kind === 'stats') $('#s-body').replaceChildren(h('p', { class: 'empty', text: 'The statistics did not load. They are tried again every minute.' }));
    return;
  }
  $('#b-stats').hidden = !routes || gone.stats;
  if (open?.kind !== 'stats') return;
  if (!stats) {
    show(null);
    return toast('This server has no statistics yet.');
  }
  paintStats();
}

async function openStats() {
  if (syntheticCount) return toast('There are no statistics for simulated aircraft.');
  if (gone.stats) return toast('This server has no statistics yet.');
  closePops();
  show(null);
  show({ kind: 'stats' });
  if (stats) paintStats();
  else $('#s-body').replaceChildren(h('p', { class: 'empty', text: 'Loading the statistics…' }));
  $('#s-title').focus({ preventScroll: true });
  await loadStats();
}

const statsAge = (now: number) => `read ${ageText(now - statsOkAt)}${statsFailed ? ' · could not be read again' : ''}`;

const FEED_NAME: Record<string, string> = { opensky: 'OpenSky Network', 'adsb.fi': 'adsb.fi', 'adsb.lol': 'adsb.lol', flyitaly: 'FlyItalyADSB' };

function paintStats() {
  if (!stats) return;
  const st = stats;
  const int = (n: number) => n.toLocaleString('en-US');
  const cell = (label: string, value: number, hint: string) => h('div', { title: hint }, h('dt', { text: label }), h('dd', { text: int(value) }));
  $('#s-age').textContent = statsAge(Date.now());
  const working = st.feeds.filter((f) => f.state === 'ok').length;
  const used = st.feeds.filter((f) => f.state !== 'off').length;
  const top = Math.max(1, ...st.busiest.map((a) => a.movements));
  const feedRow = (f: Stats['feeds'][number]) => h('li', { 'data-state': f.state },
    h('i', { class: 'swatch', style: `background:${f.state === 'ok' ? GREEN : f.state === 'failing' ? '#ff6b5e' : 'transparent'}` }),
    h('b', { text: FEED_NAME[f.src] ?? f.src }),
    h('span', {
      text: f.state === 'off'
        ? 'not in use'
        : f.state === 'ok'
          ? `${int(f.live)} aircraft shown from it · ${int(f.polls)} polls this hour${f.errors ? `, ${int(f.errors)} failed` : ''}`
          : `failing${f.lastError ? `: ${f.lastError.slice(0, 60)}` : ''}${f.lastOk ? ` · last worked ${ageText(st.serverNow - f.lastOk)}` : ''}`,
    }),
  );
  const airportRow = (a: Stats['busiest'][number]) => {
    const airport = airportByIcao.get(a.icao);
    const body = [
      h('i', { class: 'swatch', style: 'background:var(--gold)' }),
      h('b', { text: a.iata || a.icao }),
      h('span', { text: `${airport ? `${airport.city || airport.name} · ` : ''}${int(a.departures)} left, ${int(a.arrivals)} landed` }),
      h('time', { text: int(a.movements) }),
    ];
    const bar = `--share:${(a.movements / top).toFixed(3)}`;
    return h('li', null, airport
      ? h('button', { type: 'button', class: 'bar', style: bar, 'data-key': a.icao, onclick: () => selectAirport(airport, true) }, ...body)
      : h('div', { class: 'bar', style: bar }, ...body));
  };
  const hours = Math.round(st.busiestWindowMs / 3_600_000);
  const parts: (HTMLElement | null)[] = [
    h('dl', { class: 'cells stats-cells' },
      cell('In the air', st.airborne, 'Aircraft heard flying in the last 3 minutes'),
      cell('On the ground', st.onGround, 'Aircraft heard on the ground in the last 3 minutes, moving or standing'),
      cell('Parked', st.parked, 'Aircraft standing still on the ground, heard in the last 30 days. One whose transponder is still on is counted on the ground too'),
      cell('Tracked', st.tracked, 'Every aircraft the backend holds: flying, on the ground, parked or gone quiet'),
      cell('Flights today', st.flightsToday, 'Flights that began since 00:00 UTC'),
      cell('Flights in the air', st.legsAirborne, 'Flights the backend is following now'),
    ),
    gone.emergencies ? null : h('div', { class: 'actions' }, h('button', { type: 'button', onclick: () => void openAlerts() }, alerts.length ? `Emergencies now: ${alerts.length}` : 'No emergencies now')),
    h('h3', null, 'Feeds', h('span', { class: 'count', text: `${working} of ${used} working` })),
    h('ul', { class: 'rows feeds' }, ...st.feeds.map(feedRow)),
    h('h3', null, `Busiest airports, last ${hours === 1 ? 'hour' : `${hours} hours`}`),
    st.busiest.length ? h('ul', { class: 'rows legs' }, ...st.busiest.map(airportRow)) : h('p', { class: 'empty', text: 'No take-off or landing was heard in that time.' }),
    h('p', { class: 'note', text: 'The number is take-offs and landings together, counted from what the feeds heard. An airport without a receiver nearby shows fewer than it had.' }),
    ...predictionParts(st),
    ...habitParts(st),
  ];
  const focused = (document.activeElement as HTMLElement | null)?.dataset?.key;
  const hadFocus = !!focused && $('#s-body').contains(document.activeElement);
  $('#s-body').replaceChildren(...parts.filter((node) => node !== null));
  if (hadFocus) $('#s-body').querySelector<HTMLElement>(`[data-key="${CSS.escape(focused)}"]`)?.focus({ preventScroll: true });
}

/** How many flights in the air have an expected destination, and how often the expected ones landed there. Nothing from a backend that predicts nothing. */
function predictionParts(st: Stats): HTMLElement[] {
  const p = st.predictions;
  if (!p) return [];
  const int = (n: number) => n.toLocaleString('en-US');
  const flying = p.airborne.learned + p.airborne.standing + p.airborne.none;
  // What the backend measured on the flights it heard land: the first destination each was given.
  const measured = p.accuracy ? accuracyText(p.accuracy) : null;
  const line = (name: string, now: number, text: string | null) => h('li', { 'data-state': text ? 'ok' : 'off' },
    h('i', { class: 'swatch', style: `background:${text ? 'var(--gold)' : 'transparent'}` }),
    h('b', { text: name }),
    h('span', { text: `${int(now)} in the air now · ${text ?? 'none has landed yet'}` }),
  );
  return [
    h('h3', null, 'Expected destinations', h('span', { class: 'count', text: `${int(p.airborne.learned + p.airborne.standing)} of ${int(flying)} flights` })),
    h('ul', { class: 'rows feeds' },
      line('Usual route', p.airborne.learned, tallyText(p.learned)),
      line('Published route', p.airborne.standing, tallyText(p.standing)),
    ),
    ...(measured ? [h('p', { class: 'note accuracy', text: measured })] : []),
    h('p', { class: 'note', text: `A flight in the air is expected where its flight number usually landed (${int(p.routes)} routes heard in 30 days), or else where its published route goes. The shares count the flights that landed since the backend last started, so they say how far to trust "expected".` }),
  ];
}

/** How many of the flights the boards listed as usually leaving did. Nothing from a backend that lists none. */
function habitParts(st: Stats): HTMLElement[] {
  if (!st.habits) return [];
  return [
    h('h3', null, 'Usual flights'),
    h('p', { class: 'note', text: habitTallyText(st.habits) ?? 'None of the flights listed as usually leaving has been counted yet.' }),
    h('p', { class: 'note', text: 'An airport lists flight numbers that left around the same time on the days before. That is habit, not a schedule, and this is how often it held.' }),
  ];
}

// ---------- airport and list panels

function rowFor(row: BoardRow, detail: string): HTMLElement {
  const c = row.craft;
  return h('li', null,
    h('button', { type: 'button', 'data-key': c.hex, 'data-hex': c.hex, onclick: () => selectAircraft(c.hex, false) },
      h('i', { class: 'swatch', style: `background:${c.parked ? GREY : altitudeCss(c.alt)}` }),
      h('b', { text: title(c) }),
      h('span', { text: [c.type, detail].filter(Boolean).join(' · ') }),
    ),
  );
}

/** `count` is the number beside a heading: the rows by default, another number, or null for none. */
function fillRows(host: HTMLElement, sections: { heading: string; rows: HTMLElement[]; empty: string; more?: number; count?: number | null; note?: string; tail?: HTMLElement | null }[]) {
  const focused = (document.activeElement as HTMLElement | null)?.dataset?.key;
  const hadFocus = !!focused && host.contains(document.activeElement);
  host.replaceChildren(...sections.flatMap((sec) => [
    sec.heading ? h('h3', null, sec.heading, sec.count === null ? null : h('span', { class: 'count', text: String(sec.count ?? sec.rows.length + (sec.more ?? 0)) })) : null,
    sec.note && sec.rows.length ? h('p', { class: 'note over', text: sec.note }) : null,
    sec.rows.length ? h('ul', { class: 'rows' }, ...sec.rows) : sec.empty ? h('p', { class: 'empty', text: sec.empty }) : null,
    sec.tail ?? null,
    sec.more ? h('p', { class: 'note', text: `and ${sec.more} more` }) : null,
  ]).filter((node) => node !== null));
  if (hadFocus) host.querySelector<HTMLElement>(`[data-key="${CSS.escape(focused)}"]`)?.focus({ preventScroll: true });
}

async function loadBoard(airport: Airport) {
  if (syntheticCount || gone.emergencies || noBoard.has(airport.icao)) return;
  boardAt = Date.now();
  let found: AirportBoard | null;
  try {
    found = await ask(boardPath(airport.icao), parseBoard);
  } catch {
    // The lists read from positions stay, and it is asked again in a minute.
    return;
  }
  if (found === null) noBoard.add(airport.icao);
  else routes = true;
  if (open?.kind !== 'airport' || open.airport.icao !== airport.icao) return;
  board = found;
  paintAirport();
  if (found && Date.now() - apRoutesAt > ROUTES_EVERY_MS) void loadAirportRoutes(airport);
}

/**
 * The airport's weather report, from the backend, which fetches and keeps the METAR. A 404 means the station files
 * none or the backend is older, and either way it is not asked again for ten minutes.
 */
async function loadWeather(airport: Airport) {
  if (syntheticCount || gone.emergencies || !/^[A-Z]{4}$/.test(airport.icao)) return;
  const held = weatherOf.get(airport.icao);
  if (held && Date.now() - held.at < WEATHER_EVERY_MS) return;
  weatherOf.set(airport.icao, { at: Date.now(), weather: held?.weather ?? null });
  let found: Weather | null;
  try {
    found = await ask(weatherPath(airport.icao), parseWeather);
  } catch {
    // What was shown stays, and it is asked again in a minute.
    weatherOf.set(airport.icao, { at: Date.now() - WEATHER_EVERY_MS + SLOW_EVERY_MS, weather: held?.weather ?? null });
    return;
  }
  weatherOf.set(airport.icao, { at: Date.now(), weather: found });
  if (open?.kind === 'airport' && open.airport.icao === airport.icao) paintAirport();
}

/** The weather block of the airport panel: what the backend decoded, the report whole, and whose it is. */
function paintWeather(icao: string) {
  const host = $('#ap-weather');
  const weather = weatherOf.get(icao)?.weather ?? null;
  host.hidden = !weather;
  if (!weather) {
    host.replaceChildren();
    return;
  }
  const age = reportAge(weather);
  const facts = [
    { label: 'Wind', value: windText(weather.wind) },
    { label: 'Pressure', value: pressureText(weather.pressure) },
    { label: 'Dew point', value: dewpointText(weather) },
  ].filter((f) => f.value);
  host.replaceChildren(
    h('div', { class: 'now' },
      h('b', { text: weather.tempC !== null ? `${weather.tempC}°C` : '—' }),
      h('span', null, h('strong', { text: weather.conditions || '—' }), age ? h('small', { text: `Report ${age}` }) : null),
    ),
    h('dl', { class: 'facts' }, ...facts.map((f) => h('div', null, h('dt', { text: f.label }), h('dd', { text: f.value })))),
    h('p', { class: 'raw', text: weather.raw }),
    h('p', { class: 'note' }, 'Weather report (METAR): ', h('a', { href: weather.sourceUrl, target: '_blank', rel: 'noopener noreferrer', text: weather.source }), ', public domain, read through the Skytrace backend.'),
  );
}

/** Where this airport's departures were heard to land. Asked once the board answered, so a 404 means the backend is older. */
async function loadAirportRoutes(airport: Airport) {
  if (gone.airportRoutes) return;
  apRoutesAt = Date.now();
  let found: AirportRoutes | null;
  try {
    found = await ask(airportRoutesPath(airport.icao), parseAirportRoutes);
  } catch {
    // The tab stays as it is, and it is asked again in ten minutes.
    return;
  }
  if (found === null) gone.airportRoutes = true;
  if (open?.kind !== 'airport' || open.airport.icao !== airport.icao) return;
  apRoutes = found;
  paintAirport();
}

/** The outline of an aircraft's shape, unfilled: something the backend inferred and nobody measured. */
function outline(type: string, category: string): SVGElement {
  return s('svg', { class: 'outline', viewBox: '-14 -14 28 28', width: 14, height: 14, 'aria-hidden': 'true' }, s('path', { d: shapePath(kindFor(type, category)), fill: 'none', stroke: 'currentColor', 'stroke-width': 1.6 }));
}

/** An aircraft last seen landing here that nobody hears on the ground. It opens the leg that came down: there is no live aircraft to open. */
function inferredRow(row: InferredRow, now: number): HTMLElement {
  const kind = kindFor(row.type, row.category);
  const last = [row.lastKm !== null ? `${row.lastKm.toLocaleString('en-US')} km out` : '', row.lastAlt !== null ? `${Math.round(row.lastAlt).toLocaleString('en-US')} ft` : ''].filter(Boolean).join(' at ');
  const from = placeCode(row.leg?.origin ?? null);
  const detail = [row.type, kind === 'heli' ? 'helicopter' : '', `last heard ${ageText(now - row.since)}${last ? `, ${last}` : ''}`, basisText(row.basis), from ? `from ${from}` : ''].filter(Boolean).join(' · ');
  const body = [outline(row.type, row.category), h('b', { text: row.callsign || row.reg || row.hex.toUpperCase() }), h('span', { text: detail })];
  return h('li', { class: 'inferred' }, row.legId
    ? h('button', { type: 'button', class: 'wrap', 'data-key': `inferred-${row.hex}`, 'data-leg': row.legId, title: 'Open the flight that came down here', onclick: () => void openLeg(row.legId, true) }, ...body)
    : h('div', { class: 'bar' }, ...body));
}

function groundRow(row: GroundRow, now: number): HTMLElement {
  const parked = row.parked ? (row.since !== null ? `parked ${span(now - row.since)}` : 'parked') : (row.gs ?? 0) > 3 ? 'taxiing' : 'standing';
  // Kept through 30 days of silence: a parked row says how long nobody has heard it.
  const silent = row.parked && row.lastSeen !== null ? silentFor(now - row.lastSeen) : '';
  const state = [parked, silent].filter(Boolean).join(', ');
  const from = placeCode(row.leg?.origin ?? null);
  return h('li', null,
    h('button', { type: 'button', 'data-key': row.hex, 'data-hex': row.hex, onclick: () => void openLinkedAircraft(row.hex, false) },
      h('i', { class: 'swatch', style: `background:${row.parked ? GREY : altitudeCss(0)}` }),
      h('b', { text: legTitle(row) }),
      h('span', { text: [row.type, state, from ? `from ${from}` : ''].filter(Boolean).join(' · ') }),
    ),
  );
}

/** How many usual flights are shown before the button for the rest: the flights heard are under them. */
const USUAL_FIRST = 6;

/** What usually leaves or arrives here in the next hours. Nothing from a backend that does not say. */
function usualSection(usual: Usual | null, way: Way, now: number) {
  if (!usual) return [];
  const all = usual[way];
  const shown = usualAll ? all : all.slice(0, USUAL_FIRST);
  return [{
    heading: way === 'departures' ? 'Usually leaves' : 'Usually arrives',
    count: usual.counts[way],
    note: usualNote(usual, way),
    rows: shown.map((row) => h('li', null,
      h('button', { type: 'button', class: 'wrap usual', 'data-key': `usual-${row.callsign}-${row.leaves}`, title: 'Open the flights heard under this flight number', onclick: () => void openCallsign(row.callsign) },
        h('i', { class: 'swatch ring', style: `color:${row.late ? GREY : 'var(--gold)'}` }),
        h('b', { text: row.callsign }),
        h('span', { text: usualDetail(row, way, now, placeName) }),
        h('time', { text: usualTime(row) }),
      ),
    )),
    tail: shown.length < all.length
      ? h('div', { class: 'actions' }, h('button', { type: 'button', 'data-key': 'usual-all', onclick: () => { usualAll = true; paintAirport(); } }, `Show ${all.length - shown.length} more`))
      : null,
    more: usualAll ? Math.max(0, usual.counts[way] - all.length) : 0,
    empty: usualEmpty(usual, way),
  }];
}

/** The board the backend recorded: what landed, what left, what stands here. */
function paintBoard(b: AirportBoard, likely: BoardRow[]) {
  const now = b.serverNow || Date.now();
  const hours = Math.round(b.windowMs / 3_600_000);
  $('#ap-n-arrivals').textContent = String(b.counts.arrivals);
  $('#ap-n-departures').textContent = String(b.counts.departures);
  // Measured and inferred are counted apart: "3 + 2?" is three heard on the ground and two taken to be here.
  $('#ap-n-ground').textContent = b.counts.groundInferred ? `${b.counts.ground} + ${b.counts.groundInferred}?` : String(b.counts.ground);
  $('#ap-n-ground').title = b.counts.groundInferred ? `${b.counts.ground} heard on the ground, ${b.counts.groundInferred} last seen landing here and not heard on the ground` : '';
  $('#ap-tab-routes').hidden = !apRoutes;
  $('#ap-n-routes').textContent = apRoutes ? String(apRoutes.count) : '';
  const tab = boardTab === 'routes' && !apRoutes ? 'arrivals' : boardTab;
  $('#ap-routes-actions').hidden = !(tab === 'routes' && apRoutes?.routes.length);
  paintRouteMap();
  const note = $('#ap-note');
  if (tab === 'routes' && apRoutes) {
    const found = apRoutes;
    const int = (n: number) => n.toLocaleString('en-US');
    const days = Math.round(found.windowMs / 86_400_000);
    const top = Math.max(1, ...found.routes.map((r) => r.observations));
    note.textContent = `Where flights that left here were heard to land, on routes flown in the last ${days} days: ${int(found.observations)} ${found.observations === 1 ? 'flight' : 'flights'} to ${int(found.count)} ${found.count === 1 ? 'airport' : 'airports'}, airline flight numbers only. A line on the map is thicker the more flights were heard. This is what was heard, not a timetable.`;
    fillRows($('#ap-board'), [{
      heading: 'Destinations heard',
      count: found.count,
      rows: found.routes.map((r) => {
        const airport = airportByIcao.get(r.destination.icao);
        const body = [
          h('i', { class: 'swatch', style: 'background:var(--gold)' }),
          h('b', { text: placeCode(r.destination) }),
          h('span', { text: [airport ? airport.city || airport.name : '', `${int(r.callsigns)} flight ${r.callsigns === 1 ? 'number' : 'numbers'}`, `${int(Math.round(r.distanceKm))} km`].filter(Boolean).join(' · ') }),
          h('time', { title: 'Flights heard', text: int(r.observations) }),
        ];
        const bar = `--share:${(r.observations / top).toFixed(3)}`;
        return h('li', null, airport
          ? h('button', { type: 'button', class: 'bar', style: bar, 'data-key': r.destination.icao, title: `Open ${airport.name}`, onclick: () => selectAirport(airport, true) }, ...body)
          : h('div', { class: 'bar', style: bar }, ...body));
      }),
      more: Math.max(0, found.count - found.routes.length),
      empty: `No flight that left here was heard to land in the last ${days} days.`,
    }]);
  } else if (tab === 'arrivals') {
    // An aircraft that is expected here is listed once, as expected, not again as likely.
    const expected = new Set(b.inbound.map((leg) => leg.hex));
    const approach = likely.filter((r) => !expected.has(r.craft.hex));
    const unheard = unheardNote(b.counts) && ` ${unheardNote(b.counts)}`;
    note.textContent = (b.predicts
      ? `Flights that landed here in the last ${hours} hours. "Expected" is a prediction, not a schedule: where each flight number usually landed before, or its published route, with a time worked out from its distance and its speed, or how long the route usually takes when that is sooner. "On approach" is read from position, height and heading.`
      : `Flights that landed here in the last ${hours} hours. Nothing says where a flight in the air is going, so "on approach" is read from position, height and heading.`) + unheard;
    fillRows($('#ap-board'), [
      ...(b.predicts ? [{
        heading: 'Expected',
        count: b.counts.inbound,
        rows: b.inbound.map((leg) => {
          const p = leg.predicted!;
          return legRow(leg, legTitle(leg), [inboundBasis(p), leg.origin ? `from ${placeName(leg.origin)}` : 'origin not heard', leg.type].filter(Boolean).join(' · '), etaClock(p, now) ?? `${Math.round(p.remainingKm).toLocaleString('en-US')} km out`, true);
        }),
        more: Math.max(0, b.counts.inbound - b.inbound.length),
        empty: 'No flight in the air is expected here right now.',
      }] : []),
      ...(approach.length ? [{ heading: 'Likely on approach', rows: approach.slice(0, 20).map((r) => rowFor(r, `${Math.round(r.distNm)} nm out · about ${r.etaMin} min`)), empty: '' }] : []),
      ...usualSection(b.usual, 'arrivals', now),
      {
        heading: 'Landed',
        count: b.counts.arrivals,
        rows: b.arrivals.map((leg) => legRow(leg, legTitle(leg), [leg.origin ? `from ${placeName(leg.origin)}` : 'origin not heard', leg.type, landingText(leg)].filter(Boolean).join(' · '), localClock(leg.landed ?? leg.lastSeen), false, leg.landing === 'inferred')),
        more: Math.max(0, b.counts.arrivals - b.arrivals.length),
        empty: `No flight is known to have landed here in the last ${hours} hours.`,
      },
    ]);
  } else if (tab === 'departures') {
    note.textContent = `Flights heard leaving here in the last ${hours} hours, newest first. A destination is known once the flight has landed${b.predicts ? ': until then "expected" is a prediction from earlier flights or the published route' : ''}.`;
    fillRows($('#ap-board'), [...usualSection(b.usual, 'departures', now), {
      heading: 'Departed',
      count: b.counts.departures,
      rows: b.departures.map((leg) => legRow(leg, legTitle(leg), [leg.destination ? `to ${placeName(leg.destination)}` : leg.predicted ? expectShort(leg.predicted, placeName(leg.predicted.destination)) : leg.status === 'airborne' ? 'in the air' : leg.status === 'lost' ? 'contact lost' : 'landing not heard near an airport', leg.type, leg.habit ? offText(leg.habit) : ''].filter(Boolean).join(' · '), localClock(leg.takeoff ?? leg.firstSeen))),
      more: Math.max(0, b.counts.departures - b.departures.length),
      empty: `No take-off was heard here in the last ${hours} hours.`,
    }]);
  } else {
    note.textContent = b.counts.groundInferred
      ? 'Aircraft heard within 7 km of the airport, the latest to arrive first. Below them, aircraft whose last flight was last heard coming down here: no receiver heard them on the ground, so they may have left unheard. Each goes when it is heard again anywhere.'
      : 'Aircraft within 7 km of the airport, the latest to arrive first.';
    fillRows($('#ap-board'), [{
      heading: 'On the ground',
      count: b.counts.ground,
      rows: b.ground.map((row) => groundRow(row, now)),
      more: Math.max(0, b.counts.ground - b.ground.length),
      empty: b.counts.groundInferred ? 'No aircraft is heard on the ground here.' : 'No aircraft is known on the ground here.',
    }, ...(b.counts.groundInferred ? [{
      heading: 'Last seen landing here, not heard on the ground',
      count: b.counts.groundInferred,
      rows: b.groundInferred.map((row) => inferredRow(row, now)),
      more: Math.max(0, b.counts.groundInferred - b.groundInferred.length),
      empty: '',
    }] : [])]);
  }
}

function paintAirport() {
  if (open?.kind !== 'airport') return;
  const a = open.airport;
  $('#ap-title').textContent = a.name;
  $('#ap-codes').textContent = [a.iata, a.icao].filter(Boolean).join(' / ');
  $('#ap-sub').textContent = [a.city, a.kind === 'L' ? 'Large airport' : 'Medium airport'].filter(Boolean).join(' · ');
  paintWeather(a.icao);
  const covered = !!query && query.kind === 'point' && distanceNm(a.lat, a.lon, query.lat, query.lon) + ARRIVE_NM <= query.radiusNm + 1;
  const wide = query?.kind === 'bbox';
  $('#ap-note').textContent = covered
    ? 'Arriving and departing are read from position, height and heading, not from a schedule.'
    : wide
      ? 'Zoom in on the airport to list parked aircraft too. Arriving and departing are read from position, height and heading.'
      : 'The map has moved away. Centre on the airport to refresh this list.';
  const now = Date.now();
  const live = store.list.filter((c) => c.parked || now - c.fixAt < (store.wide ? 180_000 : 75_000));
  const seen = airportBoard(a.lat, a.lon, live);
  $('#ap-tabs').hidden = !board;
  if (board) return paintBoard(board, covered ? seen.arriving : []);
  $('#ap-routes-actions').hidden = true;
  const cap = <T,>(rows: T[]) => rows.slice(0, 40);
  fillRows($('#ap-board'), [
    { heading: 'Likely arriving', rows: seen.arriving.slice(0, 40).map((r) => rowFor(r, `${Math.round(r.distNm)} nm out · about ${r.etaMin} min`)), empty: 'Nothing on approach.' },
    { heading: 'Likely departing', rows: cap(seen.departing).map((r) => rowFor(r, `${Math.round(r.distNm)} nm away · ${altText(r.craft)}`)), empty: 'Nothing climbing away.' },
    {
      heading: 'On the ground',
      rows: cap(seen.ground).map((r) => rowFor(r, r.craft.parked ? (r.craft.parkedSince ? `parked ${ageText(now - r.craft.parkedSince).replace(' ago', '')}` : 'parked') : r.craft.gs > 3 ? 'taxiing' : 'standing')),
      more: Math.max(0, seen.ground.length - 40),
      empty: wide ? 'Zoom in to list aircraft on the ground.' : 'No aircraft heard on the ground.',
    },
  ]);
}

function paintList() {
  if (open?.kind !== 'list') return;
  const rows = layer.drawn.filter((d) => !d.craft.parked).map((d) => d.craft);
  rows.sort((a, b) => title(a).localeCompare(title(b)));
  // The parked ones are counted in the line above, so they are listed too: "5 parked" stood over "No aircraft in this view".
  const stood = layer.drawn.filter((d) => d.craft.parked).map((d) => d.craft);
  stood.sort((a, b) => title(a).localeCompare(title(b)));
  const parked = stood.length;
  const now = Date.now();
  const estimated = rows.filter((c) => c.estimated).length;
  const heard = rows.length - estimated;
  $('#l-count').textContent = `${heard.toLocaleString('en-US')} flying or taxiing${estimated ? `, ${estimated.toLocaleString('en-US')} estimated` : ''}${parked ? `, ${parked.toLocaleString('en-US')} parked` : ''}`;
  fillRows($('#l-rows'), [{
    heading: '',
    rows: rows.slice(0, 150).map((c) => rowFor({ craft: c, distNm: 0, etaMin: null }, c.estimated ? 'estimated position' : `${altText(c)} · ${speedText(c)}`)),
    more: Math.max(0, rows.length - 150),
    empty: parked ? 'No aircraft is flying or taxiing in this view.' : 'No aircraft in this view. Move the map or clear the filters.',
  }, ...(parked ? [{
    heading: 'Parked',
    rows: stood.slice(0, 150).map((c) => rowFor({ craft: c, distNm: 0, etaMin: null }, [c.parkedSince !== null ? `parked ${span(now - c.parkedSince)}` : 'parked', c.parkedAt ? `at ${placeCode(c.parkedAt)}` : ''].filter(Boolean).join(' '))),
    more: Math.max(0, stood.length - 150),
    empty: '',
  }] : [])]);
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
      // A leg with an expected landing is read again each minute, so its time follows the aircraft's speed.
      if (!document.hidden && now - legsAt > (legs?.[0]?.predicted ? SLOW_EVERY_MS : LEGS_EVERY_MS) && now >= holdUntil) void loadLegs(craft.hex);
      if (follow && map && !map.isMoving()) {
        const p = positionAt(craft, now, layer.animate);
        map.easeTo({ center: [p.lon, p.lat], duration: reduced.matches ? 0 : 900, easing: (t) => t, offset: offset() });
      }
    }
  }
  // What is open is read again once a minute, and the emergencies whatever is open.
  if (!document.hidden && !syntheticCount && !past.active && now >= holdUntil) {
    if (open?.kind === 'airport' && now - boardAt > SLOW_EVERY_MS) void loadBoard(open.airport);
    if (open?.kind === 'airport') void loadWeather(open.airport);
    if (open?.kind === 'stats' && now - statsAt > SLOW_EVERY_MS) void loadStats();
    if (open?.kind === 'leg' && legTrack?.leg.status === 'airborne' && now - legAt > SLOW_EVERY_MS) void loadLeg(open.id, false, true);
    if (now - alertsAt > SLOW_EVERY_MS) void loadAlerts();
  }
  if (open?.kind === 'stats' && stats) $('#s-age').textContent = statsAge(now);
  paintLabels();
  paintStatus();
  if (!layer.animate) map?.triggerRepaint();
}

/**
 * The count beside each airport: the backend's own, over every aircraft it holds. A reply without one,
 * from an older backend, leaves the airports as bare dots, as they were before the backend counted.
 */
function paintGround(ground: GroundAirport[] | null, inferred: InferredAirport[]) {
  // Those the backend takes to stand at an airport unheard get a hollow ring of their own there, and
  // are never added to the count of the aircraft heard on its ground.
  const rings = inferredPoints(inferred);
  if (rings.features.length || sources.inferred.features.length) setData(map, sources, 'inferred', rings);
  const points = groundPoints(ground);
  window.__skytrace.ground = points.features.length;
  if (!points.features.length && !sources.ground.features.length) return;
  setData(map, sources, 'ground', points);
}

function paintLabels() {
  if (!map) return;
  const zoom = map.getZoom();
  const features = zoom < 7.5 ? [] : layer.drawn
    .filter((d) => d.icon && !d.craft.parked && (d.craft.callsign || d.craft.reg))
    .slice(0, 160)
    .map((d) => ({ type: 'Feature', properties: { n: (d.craft.callsign || d.craft.reg) + (isDistress(d.craft.emergency ?? '') ? ` [${d.craft.squawk || 'emergency'}]` : '') }, geometry: { type: 'Point', coordinates: [d.lon, d.lat] } }));
  if (!features.length && !sources.labels.features.length) return;
  setData(map, sources, 'labels', { type: 'FeatureCollection', features });
}

function paintStatus() {
  const shown = layer.drawn.length;
  window.__skytrace.count = shown;
  let text: string;
  let state = 'ok';
  if (past.active) {
    state = 'past';
    text = past.statusText(shown);
    if (filtersActive(filters)) text += ' · filtered';
  } else if (syntheticCount) text = `${shown.toLocaleString('en-US')} simulated aircraft · ${window.__skytrace.fps} fps`;
  else if (failures > 0) {
    state = failures > 2 ? 'down' : 'late';
    text = `${lastError}. Trying again${lastOk ? ` · last update ${ageText(Date.now() - lastOk)}` : ''}`;
  } else if (!lastOk) text = 'Listening for aircraft';
  else {
    const hidden = store.list.length - shown;
    text = countText(layer.drawn.map((d) => d.craft));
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
  // A click on the empty map puts away what was picked on the map. A replay or a list stays.
  if (open?.kind === 'aircraft' || open?.kind === 'past' || open?.kind === 'airport') show(null);
}

let hoverFrame = 0;
function onMapHover(event: MapMouseEvent) {
  if (hoverFrame) return;
  hoverFrame = requestAnimationFrame(() => {
    hoverFrame = 0;
    if (!map) return;
    const craft = pick(event.point.x, event.point.y, 16);
    const airport = craft ? null : airportAt(event);
    map.getCanvas().style.cursor = craft || (airport && !past.active) ? 'pointer' : '';
    const text = craft ? [title(craft), craft.type, craft.parked ? 'parked' : craft.estimated ? 'estimated position' : altText(craft), !craft.parked && craft.emergency ? emergencyLabel(craft.emergency) : ''].filter(Boolean).join(' · ') : airport ? `${airport.iata || airport.icao} · ${airport.name}` : '';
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

function askStyle(id: StyleId) {
  const turn = ++styleTurn;
  return loadStyle(id, () => turn === styleTurn, () => toast('The background map is not loading. Aircraft are still live.'));
}

/** Colours the page for the basemap the map draws from here on, and credits it. */
function nameBasemap(id: StyleId) {
  shownStyle = id;
  document.documentElement.dataset.map = id;
  $('#map-credit').replaceChildren(...mapCredit(id));
}

/** Draws basemap `id` once its style is here. Until then the map keeps the one it has. */
function showStyle(id: StyleId, coming: typeof comingStyle) {
  void coming.then((style) => {
    if (!style || !map) return;
    nameBasemap(id);
    // A full reload, so `style.load` fires and installLayers puts Skytrace's layers back.
    map.setStyle(style, { diff: false });
  });
}

function setStyle(id: StyleId) {
  if (id === styleId) return;
  styleId = id;
  try {
    localStorage.setItem('skytrace.style', id);
  } catch {
    // Not remembered, still applied.
  }
  comingStyle = askStyle(id);
  showStyle(id, comingStyle);
}

function closePops(except?: string) {
  for (const [button, pop] of POPS) {
    if (pop === except) continue;
    $(pop).hidden = true;
    $(button).setAttribute('aria-expanded', 'false');
  }
}

function setupControls() {
  nameBasemap(styleId);
  $('#cr-api').textContent = `Aircraft data is read from ${api}.`;

  for (const [button, pop] of POPS) {
    $(button).addEventListener('click', () => {
      const opening = $(pop).hidden;
      closePops();
      $(pop).hidden = !opening;
      $(button).setAttribute('aria-expanded', String(opening));
      if (opening && pop === '#pop-past') past.opening();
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
    [glyph('star', '#ffd25a'), 'One of your favourites'],
    [glyph('dot', altitudeCss(30_000)), 'Zoomed out: on the ground, or one of a crowd'],
    [s('svg', { viewBox: '-14 -14 28 28', width: 22, height: 22, 'aria-hidden': 'true' }, s('circle', { r: 8, fill: 'none', stroke: '#93a0b2', 'stroke-width': 1.6 })), 'Ring and "+n?" at an airport: last seen landing there, not heard on the ground'],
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
  for (const id of ['#a-share', '#ap-share', '#g-share', '#c-share', '#e-share', '#pp-share', '#past-share']) $(id).addEventListener('click', share);
  $('#pp-flight').addEventListener('click', () => void openLeg($('#pp-flight').dataset.leg!, false));
  $('#pp-centre').addEventListener('click', () => {
    const craft = open?.kind === 'past' ? past.craft(open.hex) : undefined;
    if (craft) flyTo(craft.lat, craft.lon, Math.max(map?.getZoom() ?? 0, 8));
  });
  $('#b-stats').addEventListener('click', () => (open?.kind === 'stats' ? show(null) : void openStats()));
  $('#alert').addEventListener('click', () => void openAlerts());
  $('#a-history').addEventListener('click', () => {
    const craft = selectedCraft();
    if (craft?.callsign) void openCallsign(craft.callsign);
  });
  $('#g-history').addEventListener('click', () => legTrack?.leg.callsign && void openCallsign(legTrack.leg.callsign));
  $('#g-aircraft').addEventListener('click', () => legTrack && void openLinkedAircraft(legTrack.leg.hex, true));
  $('#g-fit').addEventListener('click', fitTrack);
  $('#ap-fit').addEventListener('click', fitRoutes);
  $('#c-fit').addEventListener('click', fitRoutes);
  $('#p-legs-earlier').addEventListener('click', () => void loadEarlierLegs());
  $('#c-earlier').addEventListener('click', () => void loadEarlierCallsign());
  $('#c-live').addEventListener('click', () => {
    const hex = $('#c-live').dataset.hex;
    if (hex) openNow(hex);
  });
  for (const input of document.querySelectorAll<HTMLInputElement>('input[name="ap-tab"]')) {
    input.addEventListener('change', () => {
      if (!input.checked) return;
      boardTab = input.value as BoardTab;
      paintAirport();
      // The routes reach far past the view: show them all the first time the tab is opened.
      if (boardTab === 'routes') fitRoutes();
    });
  }
  $('#r-play').addEventListener('click', () => (replay.playing ? stopReplay() : playReplay()));
  const scrub = $<HTMLInputElement>('#r-scrub');
  scrub.addEventListener('input', () => {
    const points = legTrack?.points ?? [];
    if (points.length < 2) return;
    // Taking the scrubber takes the replay over.
    stopReplay();
    setReplay(fromStep(Number(scrub.value), points[0]!.t, points[points.length - 1]!.t, SCRUB_STEPS));
  });
  $('#r-speeds').append(...REPLAY_SPEEDS.map((speed) => {
    const input = h('input', { type: 'radio', name: 'r-speed', value: speed, checked: speed === replay.speed });
    input.addEventListener('change', () => {
      if (!input.checked) return;
      replay.speed = speed;
      $('#r-note').textContent = speed >= 60 ? `One second shows ${speed / 60 === 1 ? 'one minute' : `${speed / 60} minutes`} of the flight.` : `One second shows ${speed} seconds of the flight.`;
    });
    return h('label', null, input, h('span', { text: `${speed}×` }));
  }));
  const dialog = $<HTMLDialogElement>('#credits-dialog');
  $('#b-credits').addEventListener('click', () => dialog.showModal());
  dialog.addEventListener('click', (event) => {
    if (event.target === dialog) dialog.close();
  });

  window.addEventListener('keydown', (event) => {
    const target = event.target as HTMLInputElement;
    const typing = /^(INPUT|TEXTAREA|SELECT)$/.test(target.tagName) && !/^(range|radio|checkbox)$/.test(target.type);
    if (event.key === '/' && !typing && !event.ctrlKey && !event.metaKey) {
      event.preventDefault();
      $<HTMLInputElement>('#q').focus();
    } else if (event.key === 'Escape' && !dialog.open) {
      if (POPS.some(([, pop]) => !$(pop).hidden)) closePops();
      else if (!typing && open) show(null);
    }
  });
  reduced.addEventListener('change', () => {
    layer.animate = !reduced.matches && !past.active;
    map?.triggerRepaint();
  });
  window.addEventListener('hashchange', () => {
    const link = parseLink(location.hash);
    if (link.zoom !== undefined) map?.jumpTo({ center: [link.lon!, link.lat!], zoom: link.zoom });
    openLink(link);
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
    at: past.active ? past.t : undefined,
    aircraft: open?.kind === 'aircraft' || open?.kind === 'past' ? open.hex : undefined,
    airport: open?.kind === 'airport' ? open.airport.icao : undefined,
    flight: open?.kind === 'leg' ? open.id : undefined,
    callsign: open?.kind === 'callsign' ? open.callsign : undefined,
    view: open?.kind === 'stats' || open?.kind === 'alerts' ? open.kind : undefined,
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
