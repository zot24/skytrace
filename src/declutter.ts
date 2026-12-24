/**
 * Thins a crowded view: the screen is cut into square cells and the first point in each keeps its
 * full icon, the rest become dots. Callers pass points in priority order.
 * `xy` is x0, y0, x1, y1, … in pixels. Returns 1 for an icon and 0 for a dot, per point.
 */
export function declutter(xy: ArrayLike<number>, count: number, cellPx: number, out: Uint8Array): number {
  const taken = new Set<number>();
  let icons = 0;
  for (let i = 0; i < count; i++) {
    const cx = Math.floor(xy[i * 2]! / cellPx);
    const cy = Math.floor(xy[i * 2 + 1]! / cellPx);
    const key = cx * 65_536 + cy;
    if (taken.has(key)) out[i] = 0;
    else {
      taken.add(key);
      out[i] = 1;
      icons++;
    }
  }
  return icons;
}

/** Cell size by zoom: thin hard when the whole world is in view, not at all once a region fills the screen. */
export function cellFor(zoom: number, count: number): number {
  if (zoom >= 6.5 || count < 250) return 0;
  if (zoom < 3) return 22;
  if (zoom < 5) return 18;
  return 14;
}
