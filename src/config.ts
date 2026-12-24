/** Where the Skytrace backend lives. `?api=` beats the build-time value, which beats the default. */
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

export function apiBase(search: string, buildValue: string | undefined): string {
  return cleanBase(new URLSearchParams(search).get('api')) ?? cleanBase(buildValue) ?? DEFAULT_API;
}
