import { angleBetween, bearing, distanceNm } from './geo.ts';
import type { Craft } from './traffic.ts';

export type BoardRow = { craft: Craft; distNm: number; etaMin: number | null };
export type Board = { ground: BoardRow[]; arriving: BoardRow[]; departing: BoardRow[] };

export const GROUND_NM = 4;
export const ARRIVE_NM = 40;
export const DEPART_NM = 25;

/**
 * Sorts the aircraft near an airport into on the ground, heading in and heading out. The backend has
 * no schedules or destinations, so this is read from each aircraft's position, height and track:
 * low and pointed at the field within 40 nm is arriving, low and pointed away within 25 nm is
 * departing. An aircraft passing through low can be listed wrongly, so the panel says "likely".
 */
export function airportBoard(lat: number, lon: number, crafts: Iterable<Craft>): Board {
  const board: Board = { ground: [], arriving: [], departing: [] };
  for (const craft of crafts) {
    // An estimated position is no evidence of an arrival or a departure.
    if (craft.estimated) continue;
    const distNm = distanceNm(lat, lon, craft.lat, craft.lon);
    if (distNm > ARRIVE_NM) continue;
    if (craft.parked || craft.ground) {
      if (distNm <= GROUND_NM && craft.kind !== 'vehicle') board.ground.push({ craft, distNm, etaMin: null });
      continue;
    }
    if (distNm < 0.3 || craft.gs < 40) continue;
    const toField = bearing(craft.lat, craft.lon, lat, lon);
    const off = angleBetween(craft.track, toField);
    // Close in, an aircraft on a base leg points well off the field, so the cone widens.
    const cone = distNm < 10 ? 60 : 35;
    if (craft.alt < 12_000 && off <= cone) {
      board.arriving.push({ craft, distNm, etaMin: Math.max(1, Math.round((distNm / craft.gs) * 60)) });
    } else if (distNm <= DEPART_NM && craft.alt < 15_000 && off >= 130) {
      board.departing.push({ craft, distNm, etaMin: null });
    }
  }
  board.arriving.sort((a, b) => a.distNm - b.distNm);
  board.departing.sort((a, b) => a.distNm - b.distNm);
  board.ground.sort((a, b) => Number(a.craft.parked) - Number(b.craft.parked) || a.distNm - b.distNm);
  return board;
}
