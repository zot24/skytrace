/** Skytrace's altitude ramp: green near the ground, through cyan and blue, to violet at cruise. */
export const ALT_STOPS: [number, [number, number, number]][] = [
  [0, [0x7c, 0xf2, 0x9a]],
  [10_000, [0x35, 0xd6, 0xf0]],
  [25_000, [0x6f, 0xa8, 0xff]],
  [40_000, [0xd0, 0x8c, 0xff]],
];

export function altitudeRgb(altFt: number): [number, number, number] {
  const alt = Number.isFinite(altFt) ? altFt : 0;
  const first = ALT_STOPS[0]!;
  if (alt <= first[0]) return first[1];
  for (let i = 1; i < ALT_STOPS.length; i++) {
    const [hi, hiRgb] = ALT_STOPS[i]!;
    if (alt <= hi) {
      const [lo, loRgb] = ALT_STOPS[i - 1]!;
      const t = (alt - lo) / (hi - lo);
      return [0, 1, 2].map((c) => Math.round(loRgb[c]! + (hiRgb[c]! - loRgb[c]!) * t)) as [number, number, number];
    }
  }
  return ALT_STOPS[ALT_STOPS.length - 1]![1];
}

export function altitudeCss(altFt: number): string {
  const [r, g, b] = altitudeRgb(altFt);
  return `rgb(${r} ${g} ${b})`;
}

/** The bands a person filters by. `ground` is an aircraft reporting itself on the ground, parked or taxiing. */
export type Band = 'ground' | 'low' | 'mid' | 'high';

export const BANDS: { id: Band; label: string }[] = [
  { id: 'ground', label: 'On ground' },
  { id: 'low', label: 'Below 10,000 ft' },
  { id: 'mid', label: '10,000 to 30,000 ft' },
  { id: 'high', label: 'Above 30,000 ft' },
];

export function bandOf(onGround: boolean, altFt: number): Band {
  if (onGround) return 'ground';
  if (altFt < 10_000) return 'low';
  if (altFt < 30_000) return 'mid';
  return 'high';
}
