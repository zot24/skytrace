import { h, s } from './dom.ts';
import { localClock, type TimedPoint } from './flight.ts';
import { altitudeStops, gapPath, linePath, nearest, niceAxis, sample } from './profile.ts';

const W = 340;
const PAD_L = 40;
const PAD_R = 8;
const int = (n: number) => Math.round(n).toLocaleString('en-US');

type Plot = { svg: SVGElement; cursor: SVGElement; dot: SVGElement; y: (p: TimedPoint) => number };

/** What a host shows now: the track drawn, and the time under the cursor while it is out. */
const drawn = new WeakMap<HTMLElement, { key: string; cursorT: number | null }>();
/** Each altitude chart has its own gradient: two charts in the page with one id would share the first, even when it is hidden. */
let ramps = 0;

/**
 * Altitude and ground speed over the flight, as two small charts on one time axis: two measures on
 * different scales never share a y axis. A pointer or the arrow keys move a cursor across both, and
 * the same numbers are in a table below.
 *
 * The track is drawn again every time it is refreshed, once a minute. A track that has not changed
 * is left as it is, and one that has keeps the keyboard focus, the cursor and the open table, so
 * reading it by keyboard or screen reader is not cut short.
 */
export function renderProfile(host: HTMLElement, points: TimedPoint[], onProbe: (p: TimedPoint | null) => void) {
  const t0 = points[0]?.t ?? 0;
  const t1 = points[points.length - 1]?.t ?? 0;
  const key = `${points.length}/${t0}/${t1}`;
  const before = drawn.get(host);
  if (before?.key === key && host.querySelector('.plots')) return;
  const focused = document.activeElement;
  const focusOn = !focused || !host.contains(focused) ? null : focused.matches('.plots') ? '.plots' : focused.matches('summary') ? 'summary' : null;
  const tableOpen = host.querySelector<HTMLDetailsElement>('details.tableview')?.open ?? false;
  const cursorT = before?.cursorT ?? null;
  const state = { key, cursorT: null as number | null };
  drawn.set(host, state);
  host.replaceChildren();
  if (points.length < 2) {
    host.append(h('p', { class: 'empty', text: 'No track recorded for this flight yet.' }));
    return;
  }
  const x = (t: number) => PAD_L + ((t - t0) / Math.max(1, t1 - t0)) * (W - PAD_L - PAD_R);
  const maxAlt = Math.max(...points.map((p) => p.alt));
  const maxGs = Math.max(...points.map((p) => p.gs));
  const readout = h('p', { class: 'readout', 'aria-live': 'off' });
  const say = (p: TimedPoint) => {
    readout.replaceChildren(
      h('span', { text: localClock(p.t) }),
      h('span', { text: p.alt === 0 ? 'On ground' : `${int(p.alt)} ft` }),
      h('span', { text: `${int(p.gs)} kt` }),
    );
  };

  const alt = plot('Altitude', 'ft', 92, maxAlt, points, x, (p) => p.alt, true);
  const gs = plot('Ground speed', 'kt', 64, maxGs, points, x, (p) => p.gs, false);
  const axis = h('div', { class: 'xaxis', 'aria-hidden': 'true' }, h('span', { text: localClock(t0) }), h('span', { text: localClock(t1) }));

  let at = points.length - 1;
  const show = (i: number, active: boolean) => {
    at = Math.max(0, Math.min(points.length - 1, i));
    const p = points[at]!;
    say(p);
    for (const pl of [alt, gs]) {
      const cx = x(p.t).toFixed(1);
      pl.cursor.setAttribute('x1', cx);
      pl.cursor.setAttribute('x2', cx);
      pl.dot.setAttribute('cx', cx);
      pl.dot.setAttribute('cy', pl.y(p).toFixed(1));
      pl.cursor.toggleAttribute('hidden', !active);
      pl.dot.toggleAttribute('hidden', !active);
    }
    state.cursorT = active ? p.t : null;
    onProbe(active ? p : null);
  };

  const wrap = h('div', {
    class: 'plots',
    tabindex: 0,
    role: 'group',
    'aria-label': `Altitude and ground speed from ${localClock(t0)} to ${localClock(t1)}. Highest ${int(maxAlt)} feet, fastest ${int(maxGs)} knots. Arrow keys move through the track; the table below lists it.`,
  }, alt.svg, gs.svg);
  const probe = (event: PointerEvent) => {
    const box = wrap.getBoundingClientRect();
    const vx = ((event.clientX - box.left) / box.width) * W;
    const t = t0 + ((vx - PAD_L) / (W - PAD_L - PAD_R)) * (t1 - t0);
    show(nearest(points, t), true);
  };
  wrap.addEventListener('pointermove', probe);
  wrap.addEventListener('pointerdown', probe);
  wrap.addEventListener('pointerleave', () => show(points.length - 1, false));
  wrap.addEventListener('blur', () => show(points.length - 1, false));
  wrap.addEventListener('keydown', (event) => {
    const step = event.key === 'ArrowLeft' ? -1 : event.key === 'ArrowRight' ? 1 : 0;
    if (event.key === 'Home') show(0, true);
    else if (event.key === 'End') show(points.length - 1, true);
    else if (step) show(at + step, true);
    else return;
    event.preventDefault();
    event.stopPropagation();
  });

  const table = h('table', null,
    h('thead', null, h('tr', null, h('th', { scope: 'col', text: 'Time' }), h('th', { scope: 'col', text: 'Altitude' }), h('th', { scope: 'col', text: 'Speed' }))),
    h('tbody', null, ...sample(points, 12).map((p) => h('tr', null,
      h('td', { text: localClock(p.t) }),
      h('td', { text: p.alt === 0 ? 'Ground' : `${int(p.alt)} ft` }),
      h('td', { text: `${int(p.gs)} kt` }),
    ))),
  );
  const details = h('details', { class: 'tableview' }, h('summary', { text: 'Show as table' }), table);
  details.open = tableOpen;
  host.append(readout, wrap, axis, details);
  // Focus first: a browser that fires `blur` for the removed chart has already done so.
  if (focusOn) host.querySelector<HTMLElement>(focusOn)?.focus({ preventScroll: true });
  if (cursorT !== null) show(nearest(points, cursorT), true);
  else show(points.length - 1, false);
}

function plot(
  title: string,
  unit: string,
  height: number,
  max: number,
  points: TimedPoint[],
  x: (t: number) => number,
  value: (p: TimedPoint) => number,
  ramp: boolean,
): Plot {
  const top = 16;
  const bottom = height - 4;
  const axis = niceAxis(max);
  const y = (p: TimedPoint) => bottom - (value(p) / axis.top) * (bottom - top);
  const svg = s('svg', { viewBox: `0 0 ${W} ${height}`, class: 'plot', 'aria-hidden': 'true' });
  svg.append(s('text', { x: PAD_L, y: 10, class: 'plot-title', text: `${title}, ${unit}` }));
  for (let v = 0; v <= axis.top + 1e-9; v += axis.step) {
    const gy = bottom - (v / axis.top) * (bottom - top);
    svg.append(s('line', { x1: PAD_L, x2: W - PAD_R, y1: gy, y2: gy, class: v === 0 ? 'base' : 'grid' }));
    svg.append(s('text', { x: PAD_L - 5, y: gy + 3, 'text-anchor': 'end', class: 'tick', text: v >= 10_000 ? `${v / 1000}k` : int(v) }));
  }
  const d = linePath(points, x, y);
  const gaps = gapPath(points, x, y);
  if (ramp) {
    // Userspace gradient over the plot's own height, so a colour means the same altitude as on the map.
    const id = `alt-ramp-${++ramps}`;
    const grad = s('linearGradient', { id, gradientUnits: 'userSpaceOnUse', x1: 0, x2: 0, y1: bottom, y2: top });
    for (const stop of altitudeStops(axis.top)) grad.append(s('stop', { offset: stop.offset, 'stop-color': `rgb(${stop.rgb.join(' ')})` }));
    svg.append(s('defs', null, grad));
    const first = points[0]!;
    const last = points[points.length - 1]!;
    svg.append(s('path', { d: `${linePath(points, x, y).replace(/M/g, (_, i: number) => (i ? 'L' : 'M'))}L${x(last.t).toFixed(1)} ${bottom}L${x(first.t).toFixed(1)} ${bottom}Z`, fill: `url(#${id})`, opacity: 0.16 }));
    svg.append(s('path', { d, class: 'series', stroke: `url(#${id})` }));
    if (gaps) svg.append(s('path', { d: gaps, class: 'series gap', stroke: `url(#${id})` }));
  } else {
    svg.append(s('path', { d, class: 'series speed' }));
    if (gaps) svg.append(s('path', { d: gaps, class: 'series speed gap' }));
  }
  const cursor = s('line', { y1: top - 4, y2: bottom, class: 'cursor', hidden: true });
  const dot = s('circle', { r: 4, class: 'probe', hidden: true });
  svg.append(cursor, dot);
  return { svg, cursor, dot, y };
}
