/**
 * What a shared link carries in the URL hash: the map position, the moment of the past the map shows,
 * and the one thing that is open. `#9.50/41.3000/2.0800/at/2026-12-17T14:05Z/ac/3420cc`. The scheme is written out in README.md, and the Android app
 * builds the same links.
 */
export type Link = {
  zoom?: number;
  lat?: number;
  lon?: number;
  /** `at/{time}`: the moment the map is played back at. Without it the map is live. */
  at?: number;
  /** `ac/{hex}`: an aircraft by its 24-bit address. */
  aircraft?: string;
  /** `apt/{code}`: an airport by ICAO or IATA code. */
  airport?: string;
  /** `flight/{id}`: one flown leg, by the backend's id `{hex}-{first_seen_ms}`. */
  flight?: string;
  /** `cs/{callsign}`: the legs flown under a callsign or flight number. */
  callsign?: string;
  /** `stats` or `alerts`: the statistics view, or the aircraft declaring an emergency. */
  view?: 'stats' | 'alerts';
};

const HEX = /^~?[0-9a-f]{6}$/i;
/** UTC, so a link names the same moment wherever it is opened. */
const MOMENT = /^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2})(:\d{2})?Z$/;
const LEG = /^~?[0-9a-f]{6}-\d{1,15}$/i;

function parseMoment(value: string): number | null {
  const m = MOMENT.exec(value.toUpperCase());
  const t = m ? Date.parse(`${m[1]}${m[2] ?? ':00'}Z`) : NaN;
  // The 30th of February is read as the 2nd of March: that is no moment anyone meant.
  return m && Number.isFinite(t) && new Date(t).toISOString().startsWith(m[1]!) ? t : null;
}

const momentText = (t: number): string => new Date(Math.floor(t / 1000) * 1000).toISOString().replace(/(:00)?\.\d+Z$/, 'Z');

export function parseLink(hash: string): Link {
  const parts = hash.replace(/^#/, '').split('/').filter(Boolean);
  const link: Link = {};
  let i = 0;
  if (parts.length >= 3) {
    const zoom = Number(parts[0]);
    const lat = Number(parts[1]);
    const lon = Number(parts[2]);
    if ([zoom, lat, lon].every(Number.isFinite) && zoom >= 0 && zoom <= 22 && Math.abs(lat) <= 90 && Math.abs(lon) <= 180) {
      link.zoom = zoom;
      link.lat = lat;
      link.lon = lon;
      i = 3;
    }
  }
  const text = (part = '') => {
    try {
      return decodeURIComponent(part);
    } catch {
      return '';
    }
  };
  if (parts[i] === 'at') {
    const at = parseMoment(text(parts[i + 1]));
    // What follows was open at that moment, not now.
    if (at === null) return link;
    link.at = at;
    i += 2;
  }
  const key = parts[i];
  const value = text(parts[i + 1]);
  if (key === 'stats' || key === 'alerts') link.view = key;
  else if (key === 'ac' && HEX.test(value)) link.aircraft = value.toLowerCase();
  else if (key === 'apt' && /^[A-Z0-9-]{2,8}$/i.test(value)) link.airport = value.toUpperCase();
  else if (key === 'flight' && LEG.test(value)) link.flight = value.toLowerCase();
  else if (key === 'cs') {
    const callsign = value.toUpperCase().replace(/[^A-Z0-9]/g, '');
    if (callsign.length >= 2 && callsign.length <= 8) link.callsign = callsign;
  }
  return link;
}

/** One thing is open at a time. When a link names several, the first in this order is written. */
export function formatLink(link: Link): string {
  let out = '#';
  if (link.zoom !== undefined && link.lat !== undefined && link.lon !== undefined) {
    out += `${link.zoom.toFixed(2)}/${link.lat.toFixed(4)}/${link.lon.toFixed(4)}`;
  }
  if (link.at !== undefined) out += `/at/${momentText(link.at)}`;
  if (link.aircraft) out += `/ac/${link.aircraft}`;
  else if (link.flight) out += `/flight/${link.flight}`;
  else if (link.airport) out += `/apt/${link.airport}`;
  else if (link.callsign) out += `/cs/${link.callsign}`;
  else if (link.view) out += `/${link.view}`;
  return out;
}
