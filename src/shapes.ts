import type { Kind } from './kinds.ts';

/** A closed outline as x0, y0, x1, y1, … in a box about 24 units across, nose towards negative y. */
export type Outline = number[];

/** The right half of a symmetric outline, nose to tail, mirrored into a whole one. */
function mirrored(half: number[]): Outline {
  const out = half.slice();
  for (let i = half.length - 2; i >= 0; i -= 2) {
    if (half[i] === 0) continue;
    out.push(-half[i]!, half[i + 1]!);
  }
  return out;
}

function disc(cx: number, cy: number, r: number, sides: number): Outline {
  const out: number[] = [];
  for (let i = 0; i < sides; i++) {
    const a = (i / sides) * Math.PI * 2;
    out.push(cx + Math.sin(a) * r, cy - Math.cos(a) * r);
  }
  return out;
}

function blade(cx: number, cy: number, angle: number, length: number, width: number): Outline {
  const dx = Math.sin(angle);
  const dy = -Math.cos(angle);
  const px = -dy * width;
  const py = dx * width;
  return [
    cx + dx * length + px, cy + dy * length + py,
    cx + dx * length - px, cy + dy * length - py,
    cx - dx * length - px, cy - dy * length - py,
    cx - dx * length + px, cy - dy * length + py,
  ];
}

/** Five points, one up: the mark of a favourite. */
function star(r: number, inner: number): Outline {
  const out: number[] = [];
  for (let i = 0; i < 10; i++) {
    const a = (i / 10) * Math.PI * 2;
    const d = i % 2 ? inner : r;
    out.push(Math.sin(a) * d, -Math.cos(a) * d);
  }
  return out;
}

export type Shape = Kind | 'dot' | 'ring' | 'star';

/** Skytrace's own aircraft glyphs, drawn for this app. Each is one or more simple outlines. */
export const OUTLINES: Record<Exclude<Shape, 'ring'>, Outline[]> = {
  narrow: [mirrored([0, -12, 1.3, -10, 1.5, -3.5, 11, 2.5, 11, 4.5, 1.5, 2.2, 1.3, 7.5, 4.8, 10.5, 4.8, 12, 0, 10.8])],
  wide: [mirrored([0, -12.5, 1.9, -10, 2.1, -3, 12.5, 3, 12.5, 5.2, 2.1, 3, 1.8, 7.5, 5.6, 10.8, 5.6, 12.4, 0, 11])],
  regional: [mirrored([0, -12, 1.1, -10, 1.2, -1, 9, 4, 9, 5.6, 1.2, 3.4, 1.1, 8, 4, 10, 4, 11.4, 0, 10.6])],
  bizjet: [mirrored([0, -11, 1.2, -8.5, 1.3, 0, 8.5, 5, 8.5, 6.6, 1.3, 4.2, 2.7, 5.2, 2.7, 8, 1.2, 8.2, 3.8, 10.3, 3.8, 11.5, 0, 10.4])],
  turboprop: [mirrored([0, -11, 1.3, -9, 1.4, -3, 11, -2.4, 11, 0, 1.4, 0.6, 1.2, 8, 4.6, 9.2, 4.6, 10.8, 0, 10.6])],
  light: [mirrored([0, -9, 1.2, -7.5, 1.3, -3.5, 10.5, -3.2, 10.5, -0.6, 1.3, -0.2, 0.9, 6.5, 3.8, 7.4, 3.8, 9, 0, 8.8])],
  glider: [mirrored([0, -8, 0.9, -6, 0.9, -2, 13, -1.4, 13, -0.2, 0.9, 0.2, 0.6, 7, 3, 7.6, 3, 8.8, 0, 8.6])],
  heli: [
    mirrored([0, -7, 2.6, -5, 3, -1, 2, 2.5, 0.7, 3.5, 0.7, 9, 2.6, 9.4, 2.6, 10.8, 0, 10.8]),
    blade(0, -1.5, Math.PI / 4, 11, 0.65),
    blade(0, -1.5, -Math.PI / 4, 11, 0.65),
  ],
  balloon: [disc(0, -2.5, 7.5, 14), [-1.8, 7, 1.8, 7, 1.8, 10.5, -1.8, 10.5]],
  vehicle: [[-4.5, -6, 4.5, -6, 4.5, 6, -4.5, 6]],
  unknown: [mirrored([0, -11, 7.5, 9, 0, 5])],
  dot: [disc(0, 0, 3.2, 10)],
  star: [star(7, 3)],
};

function area2(o: Outline): number {
  let sum = 0;
  for (let i = 0; i < o.length; i += 2) {
    const j = (i + 2) % o.length;
    sum += o[i]! * o[j + 1]! - o[j]! * o[i + 1]!;
  }
  return sum;
}

export function outlineArea(o: Outline): number {
  return Math.abs(area2(o)) / 2;
}

/** Ear clipping for a simple polygon. Returns triangle vertices as x, y, … */
export function triangulate(outline: Outline): number[] {
  const n = outline.length / 2;
  const idx: number[] = [];
  for (let i = 0; i < n; i++) idx.push(i);
  if (area2(outline) < 0) idx.reverse();
  const X = (i: number) => outline[i * 2]!;
  const Y = (i: number) => outline[i * 2 + 1]!;
  const cross = (a: number, b: number, c: number) => (X(b) - X(a)) * (Y(c) - Y(a)) - (Y(b) - Y(a)) * (X(c) - X(a));
  const inside = (p: number, a: number, b: number, c: number) => cross(a, b, p) >= 0 && cross(b, c, p) >= 0 && cross(c, a, p) >= 0;
  const out: number[] = [];
  let guard = n * n;
  while (idx.length > 3 && guard-- > 0) {
    let clipped = false;
    for (let i = 0; i < idx.length; i++) {
      const a = idx[(i + idx.length - 1) % idx.length]!;
      const b = idx[i]!;
      const c = idx[(i + 1) % idx.length]!;
      if (cross(a, b, c) <= 1e-9) continue;
      let ear = true;
      for (const p of idx) {
        if (p === a || p === b || p === c) continue;
        if (inside(p, a, b, c)) {
          ear = false;
          break;
        }
      }
      if (!ear) continue;
      out.push(X(a), Y(a), X(b), Y(b), X(c), Y(c));
      idx.splice(i, 1);
      clipped = true;
      break;
    }
    if (!clipped) idx.splice(0, 1); // a degenerate corner: drop it and go on
  }
  if (idx.length === 3) out.push(X(idx[0]!), Y(idx[0]!), X(idx[1]!), Y(idx[1]!), X(idx[2]!), Y(idx[2]!));
  return out;
}

function ring(inner: number, outer: number, sides: number): number[] {
  const out: number[] = [];
  for (let i = 0; i < sides; i++) {
    const a = (i / sides) * Math.PI * 2;
    const b = ((i + 1) / sides) * Math.PI * 2;
    const [sa, ca, sb, cb] = [Math.sin(a), Math.cos(a), Math.sin(b), Math.cos(b)];
    out.push(sa * inner, ca * inner, sa * outer, ca * outer, sb * outer, cb * outer);
    out.push(sa * inner, ca * inner, sb * outer, cb * outer, sb * inner, cb * inner);
  }
  return out;
}

export const SHAPES: Shape[] = ['narrow', 'wide', 'regional', 'bizjet', 'turboprop', 'light', 'glider', 'heli', 'balloon', 'vehicle', 'unknown', 'dot', 'ring', 'star'];

/** Triangles of one shape. */
export function shapeTriangles(shape: Shape): number[] {
  if (shape === 'ring') return ring(15.5, 17.5, 40);
  return OUTLINES[shape].flatMap(triangulate);
}

/** An SVG path of a shape, for the legend. */
export function shapePath(shape: Exclude<Shape, 'ring'>): string {
  return OUTLINES[shape]
    .map((o) => {
      let d = '';
      for (let i = 0; i < o.length; i += 2) d += `${i ? 'L' : 'M'}${o[i]!.toFixed(1)} ${o[i + 1]!.toFixed(1)}`;
      return d + 'Z';
    })
    .join('');
}
