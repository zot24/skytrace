import type { GeoJSONSource, Map as MlMap, StyleSpecification } from 'maplibre-gl';
import { h } from './dom.ts';
import { NO_ROUTES, type RouteMap } from './expect.ts';
import type { PlaneLayer } from './plane-layer.ts';
import type { Airport } from './search.ts';
import { NO_LINES, type Lines } from './trail.ts';

export type StyleId = 'dark' | 'light' | 'satellite';
export const STYLE_IDS: StyleId[] = ['dark', 'light', 'satellite'];

/** Verbatim from cloudless.eox.at/license-non-commercial; it must stay visible while the imagery shows. */
const EOX = 'EOxCloudless https://cloudless.eox.at by EOX IT Services GmbH (Contains modified Copernicus Sentinel data 2025)';

const SATELLITE: StyleSpecification = {
  version: 8,
  glyphs: 'https://tiles.openfreemap.org/fonts/{fontstack}/{range}.pbf',
  sources: {
    eox: {
      type: 'raster',
      tileSize: 256,
      minzoom: 0,
      maxzoom: 14,
      tiles: ['https://tiles.maps.eox.at/wmts/1.0.0/s2cloudless-2025_3857/default/GoogleMapsCompatible/{z}/{y}/{x}.jpg'],
    },
  },
  layers: [
    { id: 'bg', type: 'background', paint: { 'background-color': '#05070a' } },
    { id: 'eox', type: 'raster', source: 'eox' },
  ],
};

export function styleFor(id: StyleId): string | StyleSpecification {
  if (id === 'satellite') return SATELLITE;
  return `https://tiles.openfreemap.org/styles/${id === 'light' ? 'positron' : 'dark'}`;
}

const link = (href: string, text: string) => h('a', { href, target: '_blank', rel: 'noopener noreferrer', text });

/** The credit the current basemap needs on screen. */
export function mapCredit(id: StyleId): (Node | string)[] {
  if (id === 'satellite') return ['Imagery: ', link('https://s2maps.eu', 'EOxCloudless'), EOX.replace('EOxCloudless', ''), ', CC BY-NC-SA 4.0.'];
  return ['Map: ', link('https://openfreemap.org', 'OpenFreeMap'), ' © ', link('https://www.openmaptiles.org', 'OpenMapTiles'), ' Data from ', link('https://www.openstreetmap.org/copyright', 'OpenStreetMap'), '.'];
}

type Points = { type: 'FeatureCollection'; features: unknown[] };
const NO_POINTS: Points = { type: 'FeatureCollection', features: [] };

/** `ground` holds the airports the backend counted somebody on the ground at: see ground.ts. Empty against an older backend. */
export type Sources = { trail: Lines; tail: Lines; labels: Points; airports: Points; ground: Points; inferred: Points; probe: Points; routes: RouteMap['lines']; routeEnds: RouteMap['ends'] };

export function emptySources(): Sources {
  return { trail: NO_LINES, tail: NO_LINES, labels: NO_POINTS, airports: NO_POINTS, ground: NO_POINTS, inferred: NO_POINTS, probe: NO_POINTS, routes: NO_ROUTES.lines, routeEnds: NO_ROUTES.ends };
}

export function airportPoints(airports: Airport[]): Points {
  return {
    type: 'FeatureCollection',
    features: airports.map((a) => ({
      type: 'Feature',
      properties: { k: a.kind, icao: a.icao, code: a.iata || a.icao },
      geometry: { type: 'Point', coordinates: [a.lon, a.lat] },
    })),
  };
}

export const GROUND_LAYER = 'airport-ground';
/** The layers a click on an airport can land on: its dot, and the count beside it. Each feature carries `icao`. */
/** The hollow ring and its count at an airport where aircraft are taken to stand unheard: see ground.ts. */
export const INFERRED_LAYER = 'airport-inferred';
export const AIRPORT_LAYERS = ['airports-large', 'airports-medium', GROUND_LAYER, INFERRED_LAYER, `${INFERRED_LAYER}-count`];

/** Adds Skytrace's own sources and layers to whatever basemap just loaded. Runs again after each style switch. */
export function installLayers(map: MlMap, layer: PlaneLayer, id: StyleId, data: Sources) {
  const light = id === 'light';
  const ink = light ? '#1b2430' : '#e8eef6';
  const halo = light ? 'rgba(255,255,255,0.9)' : 'rgba(7,9,12,0.92)';
  for (const [name, value] of Object.entries(data)) {
    map.addSource(name, { type: 'geojson', data: value as never });
  }
  // Routes heard from an airport or under a flight number: wider and stronger the more often flown.
  // They are in the airports' gold, not an altitude colour: they are not a track anything flew today.
  const gold = light ? '#a8741c' : '#e6b15a';
  map.addLayer({
    id: 'routes-heard',
    type: 'line',
    source: 'routes',
    filter: ['==', ['get', 'pub'], 0],
    layout: { 'line-cap': 'round', 'line-join': 'round' },
    paint: { 'line-color': gold, 'line-width': ['interpolate', ['linear'], ['get', 'w'], 0, 0.8, 1, 4.2], 'line-opacity': ['interpolate', ['linear'], ['get', 'w'], 0, 0.4, 1, 0.9] },
  });
  map.addLayer({
    id: 'routes-published',
    type: 'line',
    source: 'routes',
    filter: ['==', ['get', 'pub'], 1],
    paint: { 'line-color': gold, 'line-width': 1.4, 'line-dasharray': [2, 3], 'line-opacity': 0.7 },
  });
  map.addLayer({
    id: 'route-ends',
    type: 'circle',
    source: 'routeEnds',
    paint: { 'circle-radius': ['interpolate', ['linear'], ['get', 'w'], 0, 3, 1, 6], 'circle-color': gold, 'circle-stroke-width': 1.2, 'circle-stroke-color': halo },
  });
  map.addLayer({
    id: 'route-end-label',
    type: 'symbol',
    source: 'routeEnds',
    layout: { 'text-field': ['get', 'code'], 'text-font': ['Noto Sans Regular'], 'text-size': 11, 'text-letter-spacing': 0.06, 'text-offset': [0, 0.75], 'text-anchor': 'top', 'text-optional': true },
    paint: { 'text-color': light ? '#7a5210' : '#f0cf96', 'text-halo-color': halo, 'text-halo-width': 1.4 },
  });
  map.addLayer({
    id: 'airports-medium',
    type: 'circle',
    source: 'airports',
    minzoom: 5,
    filter: ['==', ['get', 'k'], 'M'],
    paint: {
      'circle-radius': ['interpolate', ['linear'], ['zoom'], 5, 1.8, 8, 3.2, 12, 5],
      'circle-color': light ? '#6c7a8c' : '#8ea0b5',
      'circle-stroke-width': 1,
      'circle-stroke-color': halo,
    },
  });
  map.addLayer({
    id: 'airports-large',
    type: 'circle',
    source: 'airports',
    filter: ['==', ['get', 'k'], 'L'],
    paint: {
      'circle-radius': ['interpolate', ['linear'], ['zoom'], 1.5, 1.6, 4, 3, 8, 5, 12, 6.5],
      'circle-color': light ? '#a8741c' : '#e6b15a',
      'circle-stroke-width': 1.2,
      'circle-stroke-color': halo,
    },
  });
  map.addLayer({
    id: 'airport-label',
    type: 'symbol',
    source: 'airports',
    minzoom: 5.5,
    filter: ['any', ['==', ['get', 'k'], 'L'], ['>=', ['zoom'], 8]],
    layout: {
      'text-field': ['get', 'code'],
      'text-font': ['Noto Sans Regular'],
      'text-size': 11,
      'text-letter-spacing': 0.06,
      'text-offset': [0, 0.75],
      'text-anchor': 'top',
      'text-optional': true,
    },
    paint: { 'text-color': light ? '#7a5210' : '#f0cf96', 'text-halo-color': halo, 'text-halo-width': 1.4 },
  });
  // How many aircraft are on an airport's ground, up and to the right of its dot. The number is the
  // backend's, counted over every aircraft it holds, and the busiest airport keeps its count where two
  // would overlap. Quieter than the airport's code: it is a count, not a name.
  map.addLayer({
    id: GROUND_LAYER,
    type: 'symbol',
    source: 'ground',
    minzoom: 4,
    layout: {
      'text-field': ['to-string', ['get', 'n']],
      'text-font': ['Noto Sans Regular'],
      'text-size': 10,
      'text-offset': [0.75, -0.75],
      'text-anchor': 'bottom-left',
      'symbol-sort-key': ['-', 0, ['get', 'n']],
      'text-padding': 1,
    },
    paint: { 'text-color': light ? '#4a5868' : '#b4ccbe', 'text-halo-color': halo, 'text-halo-width': 1.6 },
  });
  // Aircraft last seen landing at an airport and not heard on its ground: a hollow ring
  // around the airport's dot and "+n" below the measured count. Hollow because nothing measured them,
  // and one ring per airport because none of them has a position of its own.
  map.addLayer({
    id: INFERRED_LAYER,
    type: 'circle',
    source: 'inferred',
    minzoom: 4,
    paint: {
      'circle-radius': ['interpolate', ['linear'], ['zoom'], 4, 6, 8, 10, 12, 13],
      'circle-color': 'rgba(0,0,0,0)',
      'circle-stroke-width': 1.4,
      'circle-stroke-color': light ? '#4a5868' : '#b4ccbe',
      'circle-stroke-opacity': 0.85,
    },
  });
  map.addLayer({
    id: `${INFERRED_LAYER}-count`,
    type: 'symbol',
    source: 'inferred',
    minzoom: 4,
    layout: {
      'text-field': ['concat', '+', ['to-string', ['get', 'n']], '?'],
      'text-font': ['Noto Sans Regular'],
      'text-size': 10,
      'text-offset': [0.75, 0.75],
      'text-anchor': 'top-left',
      'symbol-sort-key': ['-', 0, ['get', 'n']],
      'text-padding': 1,
    },
    paint: { 'text-color': light ? '#4a5868' : '#b4ccbe', 'text-halo-color': halo, 'text-halo-width': 1.6 },
  });
  const round = { 'line-cap': 'round' as const, 'line-join': 'round' as const };
  for (const source of ['trail', 'tail']) {
    map.addLayer({
      id: `${source}-casing`,
      type: 'line',
      source,
      filter: ['==', ['get', 'gap'], 0],
      layout: round,
      paint: { 'line-color': light ? '#ffffff' : '#05070a', 'line-width': ['interpolate', ['linear'], ['zoom'], 2, 4.5, 8, 6.5, 13, 9], 'line-opacity': 0.85 },
    });
  }
  for (const source of ['trail', 'tail']) {
    map.addLayer({
      id: `${source}-core`,
      type: 'line',
      source,
      filter: ['==', ['get', 'gap'], 0],
      layout: round,
      paint: { 'line-color': ['get', 'c'], 'line-width': ['interpolate', ['linear'], ['zoom'], 2, 2.2, 8, 3.4, 13, 5] },
    });
  }
  // What nobody heard is dashed: a silence in the track, and the way from it to an estimated position.
  for (const source of ['trail', 'tail']) {
    map.addLayer({
      id: `${source}-gap`,
      type: 'line',
      source,
      filter: ['==', ['get', 'gap'], 1],
      paint: { 'line-color': ['get', 'c'], 'line-width': 2, 'line-dasharray': [1, 2.5], 'line-opacity': 0.8 },
    });
  }
  map.addLayer({
    id: 'probe',
    type: 'circle',
    source: 'probe',
    paint: { 'circle-radius': 6, 'circle-color': '#ffb020', 'circle-stroke-width': 2, 'circle-stroke-color': light ? '#ffffff' : '#07090c' },
  });
  map.addLayer(layer);
  map.addLayer({
    id: 'plane-label',
    type: 'symbol',
    source: 'labels',
    minzoom: 7.5,
    layout: {
      'text-field': ['get', 'n'],
      'text-font': ['Noto Sans Regular'],
      'text-size': 11,
      'text-offset': [0, 1.5],
      'text-anchor': 'top',
      'text-optional': true,
    },
    paint: { 'text-color': ink, 'text-halo-color': halo, 'text-halo-width': 1.4 },
  });
}

export function setData(map: MlMap | undefined, data: Sources, name: keyof Sources, value: Sources[keyof Sources]) {
  (data as Record<string, unknown>)[name] = value;
  try {
    const source = map?.getSource(name) as GeoJSONSource | undefined;
    source?.setData(value as never);
  } catch {
    // The style is between loads: installLayers adds this source with `data` when it is ready.
  }
}
