// The deployed build (backend/wrangler.toml, bundled as a deployment bundles it): one origin
// serves the web app and the API, and has no replay route.
import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { Backend, E2E_DIR, bundleDir } from '../lib/workerd.mjs';

const HTML = { accept: 'text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8' };
const dist = path.join(E2E_DIR, '..', 'dist');
const dir = mkdtempSync(path.join(tmpdir(), 'skytrace-e2e-site-'));
// The replay variable is bound on purpose: the deployed build must ignore it.
const backend = new Backend({ bundle: 'prod', dir, vars: { SKYTRACE_REPLAY: '1' } });

const head = (res) => ({ status: res.status, type: res.headers.get('content-type'), cache: res.headers.get('cache-control') });
const notFound = { status: 404, type: 'application/json', cache: 'no-store' };

describe('the deployed build serves the site and the API from one origin', () => {
  before(() => backend.start());
  after(async () => {
    await backend.stop();
    rmSync(dir, { recursive: true, force: true });
  });

  it('serves the app at /, to be revalidated on every load', async () => {
    const res = await backend.fetch('/', { headers: HTML });
    assert.deepEqual(head(res), { status: 200, type: 'text/html; charset=utf-8', cache: 'no-cache' });
    assert.equal(res.headers.get('x-content-type-options'), 'nosniff');
    assert.equal(await res.text(), readFileSync(path.join(dist, 'index.html'), 'utf8'), 'the page vite built');

    const etag = res.headers.get('etag');
    const again = await backend.fetch('/', { headers: { ...HTML, 'if-none-match': etag } });
    assert.equal(again.status, 304);
    assert.equal(await again.text(), '');
    const stale = await backend.fetch('/', { headers: { ...HTML, 'if-none-match': '"0000000000000000"' } });
    assert.equal(stale.status, 200);
  });

  it('serves every file of the build, byte for byte, the hashed ones for good', async () => {
    const files = readdirSync(dist, { recursive: true, withFileTypes: true }).filter((e) => e.isFile()).map((e) => path.relative(dist, path.join(e.parentPath, e.name)).split(path.sep).join('/'));
    assert.ok(files.length >= 10 && files.some((f) => f.startsWith('assets/') && f.endsWith('.js')), `the build has its files: ${files.length}`);
    const index = readFileSync(path.join(dist, 'index.html'), 'utf8');
    const linked = [...index.matchAll(/(?:src|href)="\.\/(assets\/[^"]+)"/g)].map((m) => m[1]);
    assert.ok(linked.length >= 2, 'the page links its script and style');
    for (const name of linked) assert.ok(files.includes(name), `${name} is in the build`);

    let bytes = 0;
    for (const name of files) {
      const res = await backend.fetch(`/${name}`);
      const body = Buffer.from(await res.arrayBuffer());
      assert.equal(res.status, 200, name);
      assert.ok(body.equals(readFileSync(path.join(dist, name))), `${name} is served as built`);
      const cache = name.startsWith('assets/') ? 'public, max-age=31536000, immutable' : name === 'index.html' || name === 'sw.js' ? 'no-cache' : 'public, max-age=3600';
      assert.equal(res.headers.get('cache-control'), cache, name);
      bytes += body.length;
    }
    const type = async (name) => (await backend.fetch(`/${name}`, { method: 'HEAD' })).headers.get('content-type');
    assert.equal(await type('sw.js'), 'text/javascript; charset=utf-8');
    assert.equal(await type('manifest.webmanifest'), 'application/manifest+json; charset=utf-8');
    assert.equal(await type('icon-192.png'), 'image/png');
    assert.equal(await type(files.find((f) => f.endsWith('.css'))), 'text/css; charset=utf-8');
    assert.equal(await type(files.find((f) => f.endsWith('.mjs'))), 'text/javascript; charset=utf-8');
    const wasm = readdirSync(bundleDir('prod')).find((f) => f.endsWith('.wasm'));
    console.log(`site: ${files.length} files, ${bytes} bytes, in a Worker of ${readFileSync(path.join(bundleDir('prod'), wasm)).length} bytes of wasm`);
  });

  it('answers HEAD without a body', async () => {
    const res = await backend.fetch('/sw.js', { method: 'HEAD' });
    assert.equal(res.status, 200);
    assert.equal(res.headers.get('content-length'), String(readFileSync(path.join(dist, 'sw.js')).length));
    assert.equal(await res.text(), '');
  });

  it('still answers the API as JSON', async () => {
    const health = await backend.fetch('/health');
    assert.deepEqual(head(health), { status: 200, type: 'application/json', cache: 'no-store' });
    assert.equal((await health.json()).ok, true);
    for (const route of ['/v1/stats', '/v1/aircraft?bbox=-1,51,1,52', '/v1/emergencies', '/v1/airports/LHR/board', '/v2/point/51.5/-0.1/50']) {
      const res = await backend.fetch(route, { headers: HTML });
      assert.deepEqual(head(res), { status: 200, type: 'application/json', cache: 'no-store' }, route);
      assert.equal(res.headers.get('access-control-allow-origin'), '*', route);
      const body = await res.json();
      assert.equal(typeof (body.now_ms ?? body.now), 'number', route);
    }
    const bad = await backend.fetch('/v1/aircraft?bbox=nonsense');
    assert.equal(bad.status, 400);
    assert.equal(typeof (await bad.json()).error, 'string');
  });

  it('gives an unknown API path the JSON 404, even to a browser', async () => {
    for (const route of ['/v1/x', '/v1', '/v1/', '/v2/nope', '/v1/aircraft/zz/flights/more', '/health/x']) {
      const res = await backend.fetch(route, { headers: HTML });
      assert.deepEqual(head(res), notFound, route);
      assert.equal(typeof (await res.json()).error, 'string', route);
    }
  });

  it('opens the app for a link to an unknown page, with every file the page links, but not for a missing file', async () => {
    const index = readFileSync(path.join(dist, 'index.html'), 'utf8');
    const linked = [...index.matchAll(/(?:src|href)="(\.\/[^"]+)"/g)].map((m) => m[1]);
    assert.ok(linked.length >= 3, 'the page links its files relatively');
    for (const route of ['/flight/4ca6fb', '/about/', '/about', '/index.html/x']) {
      // The page is not served under the path, where its links would miss: the browser is sent to /.
      const first = await backend.fetch(route, { headers: HTML, redirect: 'manual' });
      assert.equal(first.status, 302, route);
      assert.equal(first.headers.get('location'), '/', route);
      assert.equal(first.headers.get('cache-control'), 'no-store', route);
      const page = await backend.fetch(route, { headers: HTML });
      assert.deepEqual(head(page), { status: 200, type: 'text/html; charset=utf-8', cache: 'no-cache' }, route);
      assert.equal(await page.text(), index, route);
      for (const link of linked) {
        const file = await backend.fetch(new URL(link, page.url).pathname);
        assert.equal(file.status, 200, `${link} of the page that ${route} opens`);
        await file.arrayBuffer();
      }
    }
    for (const [route, headers] of [['/assets/index-gone.js', HTML], ['/flight/assets/index-gone.js', HTML], ['/favicon.ico', HTML], ['/flight/4ca6fb', { accept: 'application/json' }]]) {
      assert.deepEqual(head(await backend.fetch(route, { headers })), notFound, route);
    }
    assert.deepEqual(head(await backend.fetch('/', { method: 'POST', headers: HTML })), notFound, 'POST /');
  });

  it('has no replay route and no way to run a tick from outside', async () => {
    const tick = { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ now_ms: Date.now(), feeds: {} }) };
    assert.deepEqual(head(await backend.fetch('/replay/tick', tick)), notFound);
    assert.deepEqual(head(await backend.fetch('/replay/stats')), notFound);
    assert.deepEqual(head(await backend.fetch('/tick', { method: 'POST' })), notFound);
    assert.equal((await backend.get('/health')).last_tick, null, 'no tick ran');

    // The replay code is not in the deployed binary at all: none of its strings are there.
    const wasm = (name) => readFileSync(path.join(bundleDir(name), readdirSync(bundleDir(name)).find((f) => f.endsWith('.wasm')))).toString('latin1');
    for (const mark of ['replay_clock', 'SKYTRACE_REPLAY', 'replay_unused', 'no replayed body']) {
      assert.ok(wasm('replay').includes(mark), `the replay build has "${mark}"`);
      assert.ok(!wasm('prod').includes(mark), `the deployed build has no "${mark}"`);
    }
  });
});

describe('the replay build without its variable', () => {
  const plainDir = mkdtempSync(path.join(tmpdir(), 'skytrace-e2e-plain-'));
  const plain = new Backend({ bundle: 'replay', dir: plainDir });
  before(() => plain.start());
  after(async () => {
    await plain.stop();
    rmSync(plainDir, { recursive: true, force: true });
  });

  it('refuses the replay routes', async () => {
    const tick = { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ now_ms: Date.now(), feeds: {} }) };
    assert.deepEqual(head(await plain.fetch('/replay/tick', tick)), notFound);
    assert.deepEqual(head(await plain.fetch('/replay/stats')), notFound);
  });
});
