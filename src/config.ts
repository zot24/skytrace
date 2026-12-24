/**
 * Where the Skytrace backend lives. The build-time value beats the default. `?api=` beats both, but
 * only for a backend on this machine, unless `anyHost` is set as it is under `npm run dev`.
 */
export const DEFAULT_API = 'https://skytrace.skylog.lat';

/** Only an http(s) URL is taken, without query or fragment. Anything else falls through. */
export function cleanBase(raw: string | null | undefined): string | null {
  if (!raw) return null;
  let url: URL;
  try {
    url = new URL(raw.trim());
  } catch {
    return null;
  }
  if (url.protocol !== 'https:' && url.protocol !== 'http:') return null;
  if (url.username || url.password) return null;
  return (url.origin + url.pathname).replace(/\/+$/, '');
}

/**
 * True for a URL that only this machine answers: localhost, a loopback address, or a name under
 * `.localhost` or `.test`, which never resolve on the internet.
 */
export function isLocal(base: string): boolean {
  const host = new URL(base).hostname.toLowerCase();
  return /^(localhost|127(\.\d{1,3}){3}|\[::1\])$/.test(host) || /\.(localhost|test)$/.test(host);
}

/**
 * The app sends the backend the map's centre every few seconds, and a link is passed on with its
 * query. So a link must not be able to name a backend somewhere else: `?api=` is taken only for a
 * local one.
 */
export function apiBase(search: string, buildValue: string | undefined, anyHost = false): string {
  const asked = cleanBase(new URLSearchParams(search).get('api'));
  const taken = asked && (anyHost || isLocal(asked)) ? asked : null;
  return taken ?? cleanBase(buildValue) ?? DEFAULT_API;
}
