import type { CustomLayerInterface, CustomRenderMethodInput, Map as MapLibreMap } from 'maplibre-gl';
import { altitudeRgb } from './altitude.ts';
import { cellFor, declutter, GROUND_FULL_ZOOM, groundScale, thinGround } from './declutter.ts';
import { mercY } from './geo.ts';
import { kindScale } from './kinds.ts';
import { SHAPES, shapeTriangles, type Shape } from './shapes.ts';
import { ESTIMATED_ALPHA, fade, keeps, positionAt, type Craft, type Filters, type Traffic } from './traffic.ts';

const VERT = `#version 300 es
uniform mat4 u_matrix;
uniform float u_mpp;
uniform float u_grow;
in vec2 a_local;
in vec2 a_merc;
in float a_heading;
in float a_scale;
in vec4 a_color;
out vec4 v_color;
void main() {
  float c = cos(a_heading);
  float s = sin(a_heading);
  vec2 p = a_local * a_scale * u_grow;
  vec2 r = vec2(p.x * c - p.y * s, p.x * s + p.y * c);
  gl_Position = u_matrix * vec4(a_merc + r * u_mpp, 0.0, 1.0);
  v_color = a_color;
}`;

const FRAG = `#version 300 es
precision highp float;
in vec4 v_color;
uniform vec3 u_ink;
uniform float u_outline;
uniform float u_shade;
out vec4 fragColor;
void main() {
  vec3 rgb = mix(v_color.rgb * u_shade, u_ink, u_outline);
  float a = v_color.a * mix(1.0, 0.9, u_outline);
  fragColor = vec4(rgb * a, a);
}`;

const DEG = Math.PI / 180;
const STRIDE = 8;
const GROUPS = 4; // parked and dots, live on the ground, in the air, selected: each drawn over the one before
/** Below this zoom an airport's aircraft sit on top of each other, so those on the ground are dots. */
const GROUND_ICONS_FROM = 9.5;
const DOT = SHAPES.indexOf('dot');
const RING = SHAPES.indexOf('ring');
const STAR = SHAPES.indexOf('star');
/** Where the star of a favourite sits: up and to the right of its aircraft, in units of the icon. */
const STAR_AT = 10;
const SHAPE_OF = Object.fromEntries(SHAPES.map((shape, i) => [shape, i])) as Record<Shape, number>;
const PARKED_RGB: [number, number, number] = [0x93, 0xa0, 0xb2];
const SELECTED_RGB: [number, number, number] = [0xff, 0xb0, 0x20];
const STAR_RGB: [number, number, number] = [0xff, 0xd2, 0x5a];

/** One visible aircraft of the last frame, for picking and labels. */
export type Drawn = { craft: Craft; lat: number; lon: number; icon: boolean };

/** Draws every aircraft as an instanced glyph, moved along its track each frame. */
export class PlaneLayer implements CustomLayerInterface {
  id = 'planes';
  type = 'custom' as const;
  renderingMode = '2d' as const;
  selected: string | null = null;
  /** The addresses of the favourites. Each keeps its icon, is drawn over the others and carries a star. */
  starred: ReadonlySet<string> = new Set();
  filters: Filters | null = null;
  /** False under prefers-reduced-motion: aircraft sit on their fix and the map repaints only on change. */
  animate = true;
  /** A light basemap needs darker fills. */
  shade = 1;
  onFrame: () => void = () => {};
  drawn: Drawn[] = [];

  private map!: MapLibreMap;
  private program: WebGLProgram | null = null;
  private mesh: WebGLBuffer | null = null;
  private instances: WebGLBuffer | null = null;
  private ranges: { first: number; count: number }[] = [];
  private data = new Float32Array(0);
  private scratch = new Float32Array(0);
  private bucket = new Uint16Array(0);
  private xy = new Float32Array(0);
  private flags = new Uint8Array(0);
  private order: number[] = [];
  private crowded = new Uint8Array(0);
  private capacity = 0;
  private matrix = new Float32Array(16);
  private locs: Record<string, WebGLUniformLocation | null> = {};
  private starts = new Int32Array(GROUPS * SHAPES.length + 1);
  private wake = 0;

  /** What is drawn: the live traffic, or a playback's. */
  traffic: Traffic;
  /** The time the fixes are measured against: a playback has its own. */
  clock: () => number = Date.now;

  constructor(traffic: Traffic) {
    this.traffic = traffic;
  }

  onAdd(map: MapLibreMap, gl: WebGL2RenderingContext) {
    this.map = map;
    const program = link(gl, VERT, FRAG);
    this.program = program;
    for (const name of ['u_matrix', 'u_mpp', 'u_grow', 'u_ink', 'u_outline', 'u_shade']) this.locs[name] = gl.getUniformLocation(program, name);
    const verts: number[] = [];
    this.ranges = SHAPES.map((shape: Shape) => {
      const tris = shapeTriangles(shape);
      const first = verts.length / 2;
      verts.push(...tris);
      return { first, count: tris.length / 2 };
    });
    this.mesh = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, this.mesh);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(verts), gl.STATIC_DRAW);
    this.instances = gl.createBuffer();
    this.capacity = 0;
    this.ensure(gl, 1024);
  }

  onRemove(_map: MapLibreMap, gl: WebGL2RenderingContext) {
    if (this.mesh) gl.deleteBuffer(this.mesh);
    if (this.instances) gl.deleteBuffer(this.instances);
    if (this.program) gl.deleteProgram(this.program);
    this.program = this.mesh = this.instances = null;
  }

  render(gl: WebGL2RenderingContext, options: CustomRenderMethodInput) {
    const count = this.program && this.mesh && this.instances ? this.upload(gl) : 0;
    if (this.program && this.mesh && this.instances && count > 0) {
      // mainMatrix takes 0–1 mercator into clip space. modelViewProjectionMatrix does not.
      const src = (options.defaultProjectionData?.mainMatrix ?? options.modelViewProjectionMatrix) as ArrayLike<number>;
      for (let i = 0; i < 16; i++) this.matrix[i] = src[i] ?? 0;
      const vao = gl.getParameter(gl.VERTEX_ARRAY_BINDING) as WebGLVertexArrayObject | null;
      const depthTest = gl.isEnabled(gl.DEPTH_TEST);
      const depthMask = gl.getParameter(gl.DEPTH_WRITEMASK) as boolean;
      const blend = gl.isEnabled(gl.BLEND);
      const cull = gl.isEnabled(gl.CULL_FACE);
      const blendSrcRgb = gl.getParameter(gl.BLEND_SRC_RGB) as number;
      const blendDstRgb = gl.getParameter(gl.BLEND_DST_RGB) as number;
      const blendSrcA = gl.getParameter(gl.BLEND_SRC_ALPHA) as number;
      const blendDstA = gl.getParameter(gl.BLEND_DST_ALPHA) as number;

      gl.bindVertexArray(null);
      gl.useProgram(this.program);
      gl.uniformMatrix4fv(this.locs.u_matrix!, false, this.matrix);
      gl.uniform1f(this.locs.u_mpp!, mercPerCssPixel(this.map));
      gl.uniform3f(this.locs.u_ink!, 0.03, 0.04, 0.06);
      gl.uniform1f(this.locs.u_shade!, this.shade);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.mesh);
      gl.enableVertexAttribArray(0);
      gl.vertexAttribDivisor(0, 0);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.instances);
      for (let a = 1; a <= 4; a++) {
        gl.enableVertexAttribArray(a);
        gl.vertexAttribDivisor(a, 1);
      }
      gl.disable(gl.DEPTH_TEST);
      gl.depthMask(false);
      gl.disable(gl.CULL_FACE);
      gl.enable(gl.BLEND);
      gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);

      const bytes = STRIDE * 4;
      for (let b = 0; b < GROUPS * SHAPES.length; b++) {
        const first = this.starts[b]!;
        const n = this.starts[b + 1]! - first;
        if (n <= 0) continue;
        const shape = b % SHAPES.length;
        const range = this.ranges[shape]!;
        gl.bindBuffer(gl.ARRAY_BUFFER, this.mesh);
        gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, range.first * 8);
        gl.bindBuffer(gl.ARRAY_BUFFER, this.instances);
        const at = first * bytes;
        gl.vertexAttribPointer(1, 2, gl.FLOAT, false, bytes, at);
        gl.vertexAttribPointer(2, 1, gl.FLOAT, false, bytes, at + 8);
        gl.vertexAttribPointer(3, 1, gl.FLOAT, false, bytes, at + 12);
        gl.vertexAttribPointer(4, 4, gl.FLOAT, false, bytes, at + 16);
        if (shape !== DOT && shape !== RING) {
          gl.uniform1f(this.locs.u_grow!, 1.3);
          gl.uniform1f(this.locs.u_outline!, 1);
          gl.drawArraysInstanced(gl.TRIANGLES, 0, range.count, n);
        }
        gl.uniform1f(this.locs.u_grow!, 1);
        gl.uniform1f(this.locs.u_outline!, 0);
        gl.drawArraysInstanced(gl.TRIANGLES, 0, range.count, n);
      }

      for (let a = 1; a <= 4; a++) {
        gl.vertexAttribDivisor(a, 0);
        gl.disableVertexAttribArray(a);
      }
      gl.depthMask(depthMask);
      if (depthTest) gl.enable(gl.DEPTH_TEST);
      if (cull) gl.enable(gl.CULL_FACE);
      if (blend) gl.enable(gl.BLEND);
      else gl.disable(gl.BLEND);
      gl.blendFuncSeparate(blendSrcRgb, blendDstRgb, blendSrcA, blendDstA);
      gl.bindVertexArray(vao);
    }
    if (this.animate) this.keepMoving();
    this.onFrame();
  }

  /**
   * Zoomed in, aircraft move every frame. Zoomed out they cross a pixel in seconds, so a few frames a
   * second look the same and leave the processor and the battery alone.
   */
  private keepMoving() {
    const zoom = this.map.getZoom();
    if (zoom >= 7.5) {
      this.map.triggerRepaint();
      return;
    }
    if (this.wake) return;
    this.wake = window.setTimeout(() => {
      this.wake = 0;
      this.map?.triggerRepaint();
    }, zoom >= 5.5 ? 66 : zoom >= 4 ? 200 : 500);
  }

  private ensure(gl: WebGL2RenderingContext, count: number) {
    if (count <= this.capacity) return;
    this.capacity = Math.max(count, Math.ceil(this.capacity * 1.5));
    this.data = new Float32Array(this.capacity * STRIDE);
    this.scratch = new Float32Array(this.capacity * STRIDE);
    this.bucket = new Uint16Array(this.capacity);
    this.xy = new Float32Array(this.capacity * 2);
    this.flags = new Uint8Array(this.capacity);
    this.crowded = new Uint8Array(this.capacity);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.instances);
    gl.bufferData(gl.ARRAY_BUFFER, this.capacity * STRIDE * 4, gl.DYNAMIC_DRAW);
  }

  /** Fills the instance buffer, grouped by draw order and shape. Returns how many instances it holds. */
  private upload(gl: WebGL2RenderingContext): number {
    const crafts = this.traffic.list;
    const drawn: Drawn[] = [];
    this.drawn = drawn;
    if (!crafts.length || !this.instances) return 0;
    this.ensure(gl, crafts.length + 1 + Math.min(crafts.length, this.starred.size));
    const zoom = this.map.getZoom();
    const bounds = this.map.getBounds();
    const pad = (40 * 360) / (512 * 2 ** zoom);
    const south = bounds.getSouth() - pad;
    const north = bounds.getNorth() + pad;
    let west = bounds.getWest() - pad;
    let east = bounds.getEast() + pad;
    const all = east - west >= 360;
    west = ((((west + 180) % 360) + 360) % 360) - 180;
    east = ((((east + 180) % 360) + 360) % 360) - 180;
    const now = this.clock();
    const wide = this.traffic.wide;
    const filters = this.filters;
    const world = 512 * 2 ** zoom;

    for (const craft of crafts) {
      // Nothing was measured where it stands: the ring at its airport is its mark.
      if (craft.inferred) continue;
      const picked = craft.hex === this.selected;
      if (filters && !picked && !keeps(craft, filters)) continue;
      const p = positionAt(craft, now, this.animate);
      if (!picked) {
        if (p.lat < south || p.lat > north) continue;
        if (!all && (west <= east ? p.lon < west || p.lon > east : p.lon < west && p.lon > east)) continue;
      }
      if (!picked && !craft.parked && fade(now - craft.fixAt, wide) === null) continue;
      drawn.push({ craft, lat: p.lat, lon: p.lon, icon: true });
    }

    const cell = cellFor(zoom, drawn.length);
    if (cell > 0) {
      for (let i = 0; i < drawn.length; i++) {
        const d = drawn[i]!;
        this.xy[i * 2] = ((d.lon + 180) / 360) * world;
        this.xy[i * 2 + 1] = mercY(d.lat) * world;
      }
      declutter(this.xy, drawn.length, cell, this.flags);
    }

    const base = Math.max(13, Math.min(28, 10 + zoom * 1.7)) / 24;
    // An apron in view: its aircraft are drawn smaller, and one that would lie on another is a dot. The
    // selected aircraft keeps its icon, then the favourites, then those taxiing, then those standing, then the parked; the
    // address settles the rest, so the same ones stay from frame to frame.
    const apron = zoom >= GROUND_ICONS_FROM && zoom < GROUND_FULL_ZOOM;
    const small = apron ? groundScale(zoom) : 1;
    if (apron) {
      const order = this.order;
      order.length = 0;
      for (let i = 0; i < drawn.length; i++) {
        const craft = drawn[i]!.craft;
        if (craft.parked || craft.ground) order.push(i);
      }
      const rank = (craft: Craft) => (craft.hex === this.selected ? 0 : this.starred.has(craft.hex) ? 0.5 : craft.parked ? 3 : craft.gs >= 3 ? 1 : 2);
      order.sort((a, b) => {
        const [x, y] = [drawn[a]!.craft, drawn[b]!.craft];
        return rank(x) - rank(y) || (x.hex < y.hex ? -1 : x.hex > y.hex ? 1 : 0);
      });
      for (let k = 0; k < order.length; k++) {
        const d = drawn[order[k]!]!;
        this.xy[k * 2] = ((d.lon + 180) / 360) * world;
        this.xy[k * 2 + 1] = mercY(d.lat) * world;
      }
      // A narrow-body's icon is 24 units across: kept icons stand a little further apart than that.
      thinGround(this.xy, order.length, 24 * base * small * 1.1, this.flags);
      for (let k = 0; k < order.length; k++) this.crowded[order[k]!] = this.flags[k] === 0 ? 1 : 0;
    }
    const tmp = this.scratch;
    const counts = this.starts;
    counts.fill(0);
    let n = 0;
    let ringAt: Drawn | null = null;
    const stars: Drawn[] = [];
    for (let i = 0; i < drawn.length; i++) {
      const d = drawn[i]!;
      const craft = d.craft;
      const picked = craft.hex === this.selected;
      const starred = this.starred.has(craft.hex);
      if (starred) stars.push(d);
      let alpha: number;
      let rgb: [number, number, number];
      let scale = base * kindScale(craft.kind);
      let shape = SHAPE_OF[craft.kind];
      const grounded = craft.parked || craft.ground;
      let group = grounded ? 1 : 2;
      if (grounded) scale *= small;
      if (craft.parked) {
        alpha = 0.78;
        rgb = PARKED_RGB;
        scale *= 0.8;
        group = 0;
      } else {
        alpha = fade(now - craft.fixAt, wide) ?? 0.3;
        if (craft.estimated) alpha = Math.min(alpha, ESTIMATED_ALPHA);
        rgb = altitudeRgb(craft.alt);
      }
      if (picked) {
        rgb = SELECTED_RGB;
        alpha = craft.estimated ? alpha : Math.max(alpha, 0.55);
        scale = base * kindScale(craft.kind) * 1.2;
        group = 3;
        ringAt = d;
      } else if (starred) {
        // At full size also on an apron, where the others are drawn smaller: the star is seen to be this one's.
        scale = base * kindScale(craft.kind);
        group = 3;
      } else if ((cell > 0 && this.flags[i] === 0) || (grounded && (zoom < GROUND_ICONS_FROM || (apron && this.crowded[i] === 1)))) {
        d.icon = false;
        shape = DOT;
        scale = base * (craft.parked ? 0.7 : 0.85);
        alpha *= 0.8;
        group = 0;
      }
      const b = group * SHAPES.length + shape;
      this.bucket[n] = b;
      counts[b + 1]!++;
      const j = n * STRIDE;
      tmp[j] = (d.lon + 180) / 360;
      tmp[j + 1] = mercY(d.lat);
      tmp[j + 2] = craft.track * DEG;
      tmp[j + 3] = scale;
      tmp[j + 4] = rgb[0] / 255;
      tmp[j + 5] = rgb[1] / 255;
      tmp[j + 6] = rgb[2] / 255;
      tmp[j + 7] = alpha;
      n++;
    }
    if (ringAt) {
      const b = 3 * SHAPES.length + RING;
      this.bucket[n] = b;
      counts[b + 1]!++;
      const j = n * STRIDE;
      tmp[j] = (ringAt.lon + 180) / 360;
      tmp[j + 1] = mercY(ringAt.lat);
      tmp[j + 2] = 0;
      tmp[j + 3] = base;
      tmp[j + 4] = SELECTED_RGB[0] / 255;
      tmp[j + 5] = SELECTED_RGB[1] / 255;
      tmp[j + 6] = SELECTED_RGB[2] / 255;
      tmp[j + 7] = 0.9;
      n++;
    }
    // A star keeps its size where the icons shrink: it is what a favourite is found by.
    const size = Math.max(0.95, base);
    const away = stars.length ? STAR_AT * size * mercPerCssPixel(this.map) : 0;
    for (const at of stars) {
      const b = 3 * SHAPES.length + STAR;
      this.bucket[n] = b;
      counts[b + 1]!++;
      const j = n * STRIDE;
      tmp[j] = (at.lon + 180) / 360 + away;
      tmp[j + 1] = mercY(at.lat) - away;
      tmp[j + 2] = 0;
      tmp[j + 3] = size;
      // As bright on a light map, where the fills of the aircraft are darkened.
      tmp[j + 4] = STAR_RGB[0] / 255 / this.shade;
      tmp[j + 5] = STAR_RGB[1] / 255 / this.shade;
      tmp[j + 6] = STAR_RGB[2] / 255 / this.shade;
      tmp[j + 7] = 1;
      n++;
    }
    if (!n) return 0;

    // Counting sort into draw order.
    for (let b = 0; b < GROUPS * SHAPES.length; b++) counts[b + 1]! += counts[b]!;
    const next = counts.slice();
    const data = this.data;
    for (let i = 0; i < n; i++) {
      const to = next[this.bucket[i]!]!++ * STRIDE;
      const from = i * STRIDE;
      for (let k = 0; k < STRIDE; k++) data[to + k] = tmp[from + k]!;
    }
    gl.bindBuffer(gl.ARRAY_BUFFER, this.instances);
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, data.subarray(0, n * STRIDE));
    return n;
  }
}

function mercPerCssPixel(map: MapLibreMap): number {
  const center = map.getCenter();
  const origin = map.project(center);
  const east = map.project([center.lng + 0.05, center.lat]);
  const dx = east.x - origin.x;
  if (Math.abs(dx) < 0.01) return 1 / (512 * 2 ** map.getZoom());
  return Math.abs(0.05 / 360 / dx);
}

function link(gl: WebGL2RenderingContext, vert: string, frag: string): WebGLProgram {
  const program = gl.createProgram();
  if (!program) throw new Error('plane program');
  const vs = shader(gl, gl.VERTEX_SHADER, vert);
  const fs = shader(gl, gl.FRAGMENT_SHADER, frag);
  gl.attachShader(program, vs);
  gl.attachShader(program, fs);
  ['a_local', 'a_merc', 'a_heading', 'a_scale', 'a_color'].forEach((name, i) => gl.bindAttribLocation(program, i, name));
  gl.linkProgram(program);
  gl.deleteShader(vs);
  gl.deleteShader(fs);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    throw new Error(gl.getProgramInfoLog(program) || 'plane shader link failed');
  }
  return program;
}

function shader(gl: WebGL2RenderingContext, type: number, source: string): WebGLShader {
  const sh = gl.createShader(type);
  if (!sh) throw new Error('plane shader');
  gl.shaderSource(sh, source);
  gl.compileShader(sh);
  if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) {
    const log = gl.getShaderInfoLog(sh) || 'plane shader compile failed';
    gl.deleteShader(sh);
    throw new Error(log);
  }
  return sh;
}
