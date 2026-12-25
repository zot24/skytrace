// Runs a bundled Worker in a local workerd, the way the self-hosted host does: one process,
// a generated Cap'n Proto config, Durable Objects in SQLite files on disk.
//
// Nothing here can reach a feed. The config has no cron trigger (workerd has none of its own,
// the production host fires them), and the Worker's outbound service allows no address.
import { spawn } from 'node:child_process';
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import net from 'node:net';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import workerd from 'workerd';

const workerdBin = workerd.default ?? workerd;

export const E2E_DIR = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
export const OUT_DIR = path.join(E2E_DIR, '.out');
export const bundleDir = (name) => path.join(OUT_DIR, name);

const q = (s) => JSON.stringify(String(s));

function freePort() {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address();
      server.close(() => resolve(port));
    });
  });
}

/** What `run.mjs` names the bundle of the deployed code. See `lib/deployed-driver.mjs`. */
export const DEPLOYED = 'deployed';
const DRIVER = path.join(E2E_DIR, 'lib', 'deployed-driver.mjs');

/**
 * The modules of a `wrangler deploy --dry-run --outdir` bundle: the entry first. With
 * `driver`, that module is the entry instead and imports the bundle's own as `./shim.js`.
 */
export function bundleModules(dir, driver) {
  const names = readdirSync(dir).filter((f) => /\.(js|mjs|wasm)$/.test(f));
  const entry = names.find((f) => /\.m?js$/.test(f));
  if (!entry || !names.some((f) => f.endsWith('.wasm'))) throw new Error(`${dir} holds no Worker bundle: run e2e/run.mjs`);
  if (driver && entry !== 'shim.js') throw new Error(`${dir}: the driver imports ./shim.js, the bundle's entry is ${entry}`);
  const modules = [entry, ...names.filter((f) => f !== entry)].map((name) => ({
    name,
    type: name.endsWith('.wasm') ? 'wasm' : 'esModule',
    file: path.join(dir, name),
  }));
  return driver ? [{ name: 'driver.mjs', type: 'esModule', file: driver }, ...modules] : modules;
}

function config({ modules, port, doDir, vars, configFile }) {
  // capnp reads an embedded file relative to the config.
  const rel = (file) => path.relative(path.dirname(configFile), file);
  const bindings = [
    '(name = "HUB", durableObjectNamespace = "Hub")',
    ...Object.entries(vars).map(([key, value]) => `(name = ${q(key)}, text = ${q(value)})`),
  ];
  return `using Workerd = import "/workerd/workerd.capnp";

const config :Workerd.Config = (
  services = [
    (name = "worker", worker = .worker),
    (name = "do", disk = (path = ${q(doDir)}, writable = true)),
    # No address is allowed, so a fetch from the Worker fails instead of reaching a feed.
    (name = "nowhere", network = (allow = [], deny = [])),
  ],
  sockets = [(name = "http", address = ${q(`127.0.0.1:${port}`)}, service = "worker", http = ())],
);

const worker :Workerd.Worker = (
  modules = [
${modules.map((m) => `    (name = ${q(m.name)}, ${m.type} = embed ${q(rel(m.file))}),`).join('\n')}
  ],
  compatibilityDate = "2026-10-01",
  bindings = [
${bindings.map((b) => `    ${b},`).join('\n')}
  ],
  durableObjectNamespaces = [(className = "Hub", uniqueKey = "skytrace-backend-Hub", enableSql = true)],
  durableObjectStorage = (localDisk = "do"),
  globalOutbound = "nowhere",
);
`;
}

/** One Worker on one storage folder. `start()` and `stop()` can alternate: the storage stays. */
export class Backend {
  /**
   * @param {object} o
   * @param {string} o.bundle  'prod', 'replay' or 'deployed', a folder of `.out/`
   * @param {string} o.dir     where the config and the Durable Object's database live
   * @param {Record<string, string>} [o.vars]
   */
  constructor({ bundle, dir, vars = {} }) {
    Object.assign(this, { bundle, dir, vars });
    // The deployed code has no replay route of its own: the driver module gives it one.
    this.driver = bundle === DEPLOYED ? DRIVER : null;
    this.tickRoute = this.driver ? '/v1/__replay/tick' : '/replay/tick';
    this.doDir = path.join(dir, 'do');
    this.child = null;
    this.log = [];
    this.base = '';
  }

  async start() {
    mkdirSync(this.doDir, { recursive: true });
    const port = await freePort();
    const configFile = path.join(this.dir, 'workerd.capnp');
    writeFileSync(configFile, config({ modules: bundleModules(bundleDir(this.bundle), this.driver), port, doDir: this.doDir, vars: this.vars, configFile }));
    this.base = `http://127.0.0.1:${port}`;
    const child = spawn(workerdBin, ['serve', configFile], { stdio: ['ignore', 'pipe', 'pipe'] });
    this.child = child;
    this.exited = new Promise((resolve) => child.once('exit', resolve));
    for (const stream of [child.stdout, child.stderr]) {
      stream.setEncoding('utf8');
      stream.on('data', (text) => this.log.push(text));
    }
    const deadline = Date.now() + 20_000;
    for (;;) {
      if (child.exitCode !== null) throw new Error(`workerd exited with ${child.exitCode}:\n${this.log.join('')}`);
      try {
        if ((await fetch(`${this.base}/health`)).ok) return this;
      } catch {}
      if (Date.now() > deadline) {
        await this.stop();
        throw new Error(`workerd did not answer /health in 20 s:\n${this.log.join('')}`);
      }
      await new Promise((r) => setTimeout(r, 50));
    }
  }

  /** Stops the process as an operator would: the storage folder is left as it is. */
  async stop() {
    if (!this.child) return;
    this.child.kill('SIGTERM');
    await this.exited;
    this.child = null;
  }

  /** Resident memory of the workerd process, in bytes. */
  rssBytes() {
    const status = readFileSync(`/proc/${this.child.pid}/status`, 'utf8');
    return Number(/VmRSS:\s+(\d+) kB/.exec(status)[1]) * 1024;
  }

  /** The Durable Object's database file. There is one object, so one file. */
  databaseFile() {
    const found = [];
    const walk = (dir) => {
      for (const entry of readdirSync(dir, { withFileTypes: true })) {
        const full = path.join(dir, entry.name);
        if (entry.isDirectory()) walk(full);
        else if (entry.name.endsWith('.sqlite') && entry.name !== 'metadata.sqlite') found.push(full);
      }
    };
    walk(this.doDir);
    if (found.length !== 1) throw new Error(`expected one database under ${this.doDir}, found ${found.length}`);
    return found[0];
  }

  fetch(route, init) {
    return fetch(this.base + route, init);
  }

  /** GET a route and parse its JSON. Throws unless the status is `status`. */
  async get(route, status = 200) {
    const res = await this.fetch(route);
    const text = await res.text();
    if (res.status !== status) throw new Error(`GET ${route}: ${res.status}, expected ${status}: ${text.slice(0, 300)}`);
    return JSON.parse(text);
  }

  /**
   * Runs one tick at `nowMs` with each feed's raw reply. The replay build has this route, and
   * the driver gives the deployed build one.
   * @param {number} nowMs
   * @param {Record<string, string>} feeds  a reply body by feed name
   */
  async tick(nowMs, feeds) {
    const res = await this.fetch(this.tickRoute, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ now_ms: nowMs, feeds }),
    });
    const text = await res.text();
    if (res.status !== 200) throw new Error(`tick at ${nowMs}: ${res.status}: ${text.slice(0, 300)}`);
    return JSON.parse(text);
  }
}
