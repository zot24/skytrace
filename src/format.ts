import type { Craft } from './traffic.ts';

const int = (n: number) => Math.round(n).toLocaleString('en-US');

export const title = (c: Craft) => c.callsign || c.reg || c.hex.toUpperCase();
export const altText = (c: Craft) => (c.parked || c.ground ? 'On ground' : `${int(c.alt)} ft`);
export const speedText = (c: Craft) => (c.parked ? '—' : `${int(c.gs)} kt`);
export const headingText = (c: Craft) => (c.parked && !c.track ? '—' : `${String(Math.round(c.track) % 360).padStart(3, '0')}° ${compass(c.track)}`);

export function compass(deg: number): string {
  return ['N', 'NE', 'E', 'SE', 'S', 'SW', 'W', 'NW'][Math.round((((deg % 360) + 360) % 360) / 45) % 8]!;
}

export function rateText(fpm: number): string {
  if (Math.abs(fpm) < 100) return 'Level';
  return `${fpm > 0 ? '↑' : '↓'} ${int(Math.abs(fpm))} ft/min`;
}

export function ageText(ms: number): string {
  const s = Math.max(0, Math.round(ms / 1000));
  if (s < 90) return `${s} s ago`;
  if (s < 5400) return `${Math.round(s / 60)} min ago`;
  if (s < 172_800) return `${Math.round(s / 3600)} h ago`;
  return `${Math.round(s / 86_400)} d ago`;
}
