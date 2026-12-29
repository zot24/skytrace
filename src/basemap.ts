import type { StyleSpecification } from 'maplibre-gl';
import { styleFor, type StyleId } from './mapview.ts';

// The basemap's style is one file on somebody else's server, and MapLibre draws nothing, Skytrace's
// aircraft included, until it has a style. So the file is fetched here, and the map opens on a plain
// style when it is late.

/** How long the map waits for the basemap's style before it opens on the plain one. */
export const GRACE_MS = 1_000;
const TIMEOUT_MS = 10_000;
/** The waits between attempts. The last one repeats. */
const RETRY_MS = [2_000, 5_000, 15_000, 30_000, 60_000];

/** A bare background, in the colour of the basemap it stands in for. */
export function plainStyle(id: StyleId): StyleSpecification {
  return {
    version: 8,
    glyphs: 'https://tiles.openfreemap.org/fonts/{fontstack}/{range}.pbf',
    sources: {},
    layers: [{ id: 'background', type: 'background', paint: { 'background-color': id === 'light' ? '#f2f3f0' : '#0c0c0c' } }],
  };
}

export const wait = (ms: number) => new Promise<null>((done) => setTimeout(done, ms, null));

async function fetchStyle(url: string, get: typeof fetch): Promise<StyleSpecification> {
  const res = await get(url, { signal: AbortSignal.timeout(TIMEOUT_MS) });
  if (!res.ok) throw new Error(`${url} answered ${res.status}`);
  const style = (await res.json()) as StyleSpecification;
  // A sign-in page of a hotel network can answer in the server's place.
  if (style?.version !== 8 || !Array.isArray(style.layers)) throw new Error(`${url} is no style`);
  return style;
}

/**
 * The style of basemap `id`, asked for until it arrives. Null once `wanted` says that somebody chose
 * another one. `onFailure` is called after the first attempt that fails, and not again.
 */
export async function loadStyle(id: StyleId, wanted: () => boolean, onFailure: () => void, get: typeof fetch = fetch, pause: (ms: number) => Promise<unknown> = wait): Promise<StyleSpecification | null> {
  const style = styleFor(id);
  if (typeof style !== 'string') return style;
  for (let attempt = 0; ; attempt++) {
    try {
      const loaded = await fetchStyle(style, get);
      return wanted() ? loaded : null;
    } catch {
      if (!wanted()) return null;
      if (attempt === 0) onFailure();
      await pause(RETRY_MS[Math.min(attempt, RETRY_MS.length - 1)]!);
      if (!wanted()) return null;
    }
  }
}
