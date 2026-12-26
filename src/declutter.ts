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

/** From here in, an aircraft on the ground is drawn full size and never thinned: stands are further apart than an icon is wide. */
export const GROUND_FULL_ZOOM = 14;

/**
 * How much smaller an aircraft on the ground is drawn than one in the air. At zoom 11 a big airport is some
 * 90 px across and holds dozens of aircraft, so full-size icons there are one blob; they grow back as the
 * apron does, to full size at `GROUND_FULL_ZOOM`.
 */
export function groundScale(zoom: number): number {
  return 0.6 + 0.4 * Math.min(1, Math.max(0, (zoom - 11) / (GROUND_FULL_ZOOM - 11)));
}

/**
 * Thins an apron: a point keeps its icon when no point before it that kept one is closer than `gapPx`,
 * and becomes a dot otherwise. Callers pass points in priority order, taxiing aircraft before parked ones.
 * `xy` is x0, y0, x1, y1, … in pixels. Writes 1 for an icon and 0 for a dot, and returns how many icons.
 */
export function thinGround(xy: ArrayLike<number>, count: number, gapPx: number, out: Uint8Array): number {
  const cells = new Map<number, number[]>();
  let icons = 0;
  for (let i = 0; i < count; i++) {
    const x = xy[i * 2]!;
    const y = xy[i * 2 + 1]!;
    const cx = Math.floor(x / gapPx);
    const cy = Math.floor(y / gapPx);
    let crowded = false;
    for (let dx = -1; dx <= 1 && !crowded; dx++) {
      for (let dy = -1; dy <= 1 && !crowded; dy++) {
        const near = cells.get((cx + dx) * 65_536 + cy + dy);
        if (near) crowded = near.some((j) => Math.hypot(xy[j * 2]! - x, xy[j * 2 + 1]! - y) < gapPx);
      }
    }
    out[i] = crowded ? 0 : 1;
    if (crowded) continue;
    icons++;
    const key = cx * 65_536 + cy;
    const cell = cells.get(key);
    if (cell) cell.push(i);
    else cells.set(key, [i]);
  }
  return icons;
}
