/** What a shared link carries: the map position and what is open. `#9.50/41.3000/2.0800/ac/3420cc` */
export type Link = {
  zoom?: number;
  lat?: number;
  lon?: number;
  aircraft?: string;
  airport?: string;
};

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
  for (; i + 1 < parts.length; i += 2) {
    const value = parts[i + 1]!;
    if (parts[i] === 'ac' && /^~?[0-9a-f]{6}$/i.test(value)) link.aircraft = value.toLowerCase();
    else if (parts[i] === 'apt' && /^[A-Z0-9-]{2,8}$/i.test(value)) link.airport = value.toUpperCase();
  }
  return link;
}

export function formatLink(link: Link): string {
  let out = '#';
  if (link.zoom !== undefined && link.lat !== undefined && link.lon !== undefined) {
    out += `${link.zoom.toFixed(2)}/${link.lat.toFixed(4)}/${link.lon.toFixed(4)}`;
  }
  if (link.aircraft) out += `/ac/${link.aircraft}`;
  else if (link.airport) out += `/apt/${link.airport}`;
  return out;
}
