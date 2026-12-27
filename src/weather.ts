/**
 * An airport's latest weather report, from the backend's `/v1/airports/{code}/weather`. The backend fetches the
 * METAR from the NOAA Aviation Weather Center, keeps it for every client and decodes it. The page never asks the
 * weather service itself: a browser cannot read it, and the backend is where such calls are made and cached.
 */

type Json = Record<string, unknown>;
const num = (v: unknown): number | null => (typeof v === 'number' && Number.isFinite(v) ? v : null);
const str = (v: unknown): string => (typeof v === 'string' ? v.trim() : '');
const obj = (v: unknown): Json | null => (v && typeof v === 'object' && !Array.isArray(v) ? (v as Json) : null);

export type Wind = { dirDeg: number | null; variable: boolean; speed: number; gust: number | null; unit: string };
export type Pressure = { value: number; unit: string };

export type Weather = {
  /** The report as the station filed it. */
  raw: string;
  /** When it was observed, on this device's clock. Null when the backend did not say. */
  observedAt: number | null;
  conditions: string;
  tempC: number | null;
  dewpointC: number | null;
  humidityPct: number | null;
  wind: Wind | null;
  pressure: Pressure | null;
  /** Who to credit, and where. */
  source: string;
  sourceUrl: string;
};

export const weatherPath = (code: string) => `/v1/airports/${encodeURIComponent(code.toUpperCase())}/weather`;

/**
 * The reply of `/v1/airports/{code}/weather`. The report's time is in the server's clock and is read as a time
 * before its `now_ms`, so its age is right on a device whose clock is off. Null when the body is not such a reply.
 */
export function parseWeather(body: unknown, receivedAt = Date.now()): Weather | null {
  const b = obj(body);
  const raw = str(b?.raw);
  if (!b || !raw) return null;
  const w = obj(b.wind);
  const speed = num(w?.speed);
  const p = obj(b.pressure);
  const value = num(p?.value);
  const serverNow = num(b.now_ms);
  const observed = num(b.observed_ms);
  const url = str(b.source_url);
  return {
    raw,
    observedAt: serverNow !== null && observed !== null ? receivedAt - Math.max(0, serverNow - observed) : null,
    conditions: str(b.conditions),
    tempC: num(b.temp_c),
    dewpointC: num(b.dewpoint_c),
    humidityPct: num(b.humidity_pct),
    wind: w && speed !== null ? { dirDeg: num(w.dir_deg), variable: w.variable === true, speed, gust: num(w.gust), unit: str(w.unit) || 'kt' } : null,
    pressure: p && value !== null ? { value, unit: str(p.unit) || 'hPa' } : null,
    source: str(b.source) || 'NOAA Aviation Weather Center',
    // Only a web address is ever made a link.
    sourceUrl: /^https:\/\//.test(url) ? url : 'https://aviationweather.gov/',
  };
}

/** `250° 13 kt`, `050° 12 kt, gusts 25`, `Variable 3 kt`, `Calm`. */
export function windText(wind: Wind | null): string {
  if (!wind) return '—';
  const gust = wind.gust !== null ? `, gusts ${wind.gust}` : '';
  if (wind.speed === 0) return `Calm${gust}`;
  if (wind.variable || wind.dirDeg === null) return `Variable ${wind.speed} ${wind.unit}${gust}`;
  return `${String(Math.round(wind.dirDeg)).padStart(3, '0')}° ${wind.speed} ${wind.unit}${gust}`;
}

/** `1019 hPa` or `29.92 inHg`, in the unit the station reports. */
export function pressureText(pressure: Pressure | null): string {
  if (!pressure) return '';
  return pressure.unit === 'inHg' ? `${pressure.value.toFixed(2)} inHg` : `${Math.round(pressure.value)} ${pressure.unit}`;
}

/** `7°C · 76% humidity`. Empty without a dew point. */
export function dewpointText(weather: Weather): string {
  if (weather.dewpointC === null) return '';
  return `${weather.dewpointC}°C${weather.humidityPct !== null ? ` · ${weather.humidityPct}% humidity` : ''}`;
}

/** How old the report is, as the Android app says it: `just now`, `20 min ago`, `2 h ago`. Empty when unknown. */
export function reportAge(weather: Weather, now = Date.now()): string {
  if (weather.observedAt === null) return '';
  const min = Math.max(0, Math.floor((now - weather.observedAt) / 60_000));
  return min < 1 ? 'just now' : min < 90 ? `${min} min ago` : `${Math.floor(min / 60)} h ago`;
}
