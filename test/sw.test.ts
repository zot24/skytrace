import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';

// The service worker is a plain script, so it runs here against a pretend browser: caches that are
// maps, and a network that answers every URL with a body naming it.
const source = readFileSync(new URL('../public/sw.js', import.meta.url), 'utf8');

type Res = { ok: boolean; type: string; body: string; clone(): Res };
type Handler = (event: Record<string, unknown>) => void;

function worker(scriptUrl: string, stored: Record<string, string[]> = {}) {
  const boxes = new Map<string, Map<string, Res>>(Object.entries(stored).map(([name, urls]) => [name, new Map(urls.map((u) => [u, reply(u)]))]));
  const handlers: Record<string, Handler> = {};
  const fetched: string[] = [];
  const tabs: string[] = [];
  const did: string[] = [];
  const href = (r: string | { url: string }) => new URL(typeof r === 'string' ? r : r.url, scriptUrl).href;
  function reply(url: string): Res {
    const res: Res = { ok: true, type: 'basic', body: url, clone: () => res };
    return res;
  }
  const open = (name: string) => {
    if (!boxes.has(name)) boxes.set(name, new Map());
    const box = boxes.get(name)!;
    return {
      put: async (r: string | { url: string }, res: Res) => void box.set(href(r), res),
      match: async (r: string | { url: string }) => box.get(href(r)),
      add: async (r: string) => void box.set(href(r), reply(href(r))),
      addAll: async (list: string[]) => list.forEach((r) => box.set(href(r), reply(href(r)))),
    };
  };
  const caches = {
    open: async (name: string) => open(name),
    keys: async () => [...boxes.keys()],
    delete: async (name: string) => boxes.delete(name),
    match: async (r: string | { url: string }) => [...boxes.values()].map((box) => box.get(href(r))).find(Boolean),
  };
  const self = {
    location: { href: scriptUrl },
    addEventListener: (type: string, fn: Handler) => (handlers[type] = fn),
    skipWaiting: async () => undefined,
    clients: {
      claim: async () => undefined,
      matchAll: async () => tabs.map((url) => ({ url, focus: async () => void did.push(`focus ${url}`), postMessage: (m: { type: string; hex: string }) => void did.push(`${m.type} ${m.hex}`) })),
      openWindow: async (url: string) => void did.push(`new ${url}`),
    },
  };
  const fetch = async (r: { url: string }) => {
    fetched.push(r.url);
    return reply(r.url);
  };
  vm.runInNewContext(source, { self, caches, fetch, URL, Response, Promise });

  /** Sends one event, and gives what the worker answered with: `undefined` when it left it to the network. */
  async function send(type: string, event: Record<string, unknown> = {}): Promise<Res | undefined> {
    const waits: Promise<unknown>[] = [];
    let answer: Promise<Res> | undefined;
    handlers[type]!({ ...event, waitUntil: (p: Promise<unknown>) => waits.push(p), respondWith: (p: Promise<Res>) => (answer = p) });
    const res = await answer;
    await Promise.all(waits);
    return res;
  }
  const get = (url: string, mode = 'no-cors') => send('fetch', { request: { method: 'GET', url, mode } });
  const kept = (name: string) => [...(boxes.get(name)?.keys() ?? [])].sort();
  return { send, get, kept, names: () => [...boxes.keys()].sort(), fetched, tabs, did };
}

const SITE = 'https://site.example/sky/';

test('service worker: only the app page is kept as the page', async () => {
  const sw = worker(`${SITE}sw.js?v=b2`);
  await sw.send('install');
  assert.equal((await sw.get(`${SITE}?api=http://localhost:1#9/41/2`, 'navigate'))?.body, `${SITE}?api=http://localhost:1#9/41/2`);
  const page = (await sw.get(`${SITE}`, 'navigate'))!.body;
  // One of the app's own files opened in a tab, and another page of the same origin, are left alone.
  for (const other of [`${SITE}airports.json`, `${SITE}icon.svg`, 'https://site.example/blog/post', 'https://site.example/']) {
    assert.equal(await sw.get(other, 'navigate'), undefined, other);
  }
  assert.equal(page, SITE);
  assert.deepEqual(sw.kept('skytrace-shell-b2'), [SITE, `${SITE}icon-192.png`, `${SITE}icon-512.png`, `${SITE}icon.svg`, `${SITE}manifest.webmanifest`]);
});

test('service worker: keeps its own hashed files and named files, and nothing else of the origin', async () => {
  const sw = worker(`${SITE}sw.js?v=b2`);
  assert.equal((await sw.get(`${SITE}assets/index-abc.js`))?.body, `${SITE}assets/index-abc.js`);
  assert.equal((await sw.get(`${SITE}airports.json`))?.body, `${SITE}airports.json`);
  for (const other of ['https://site.example/blog/main.css', 'https://site.example/assets/blog.js', `${SITE}v2/point/41/2/15`, `${SITE}notes.txt`, 'https://tiles.example/1/2/3.pbf']) {
    assert.equal(await sw.get(other), undefined, other);
  }
  await sw.send('message', { data: { type: 'shell', urls: [`${SITE}assets/maplibre-def.js`, 'https://site.example/blog/main.css'] } });
  assert.deepEqual(sw.kept('skytrace-shell-b2'), [`${SITE}airports.json`, `${SITE}assets/index-abc.js`, `${SITE}assets/maplibre-def.js`]);
  // A hashed file is answered from the cache without the network.
  const before = sw.fetched.length;
  await sw.get(`${SITE}assets/index-abc.js`);
  assert.equal(sw.fetched.length, before);
});

test('service worker: a new build drops the files of the one before', async () => {
  const old = { 'skytrace-shell-v1': [`${SITE}assets/index-old.js`], 'skytrace-shell-b1': [`${SITE}assets/maplibre-old.js`], 'other-app': ['https://site.example/x'] };
  const sw = worker(`${SITE}sw.js?v=b2`, old);
  await sw.send('install');
  await sw.send('activate');
  assert.deepEqual(sw.names(), ['other-app', 'skytrace-shell-b2']);
  // A build id that is not one falls back to a fixed name.
  const odd = worker(`${SITE}sw.js?v=../x`);
  await odd.send('install');
  assert.deepEqual(odd.names(), ['skytrace-shell-v1']);
});

test('service worker: a click on an alert opens its aircraft, in the tab that is there or a new one', async () => {
  const sw = worker(`${SITE}sw.js?v=b2`);
  let closed = 0;
  const notification = { data: { hex: '3420cc' }, close: () => closed++ };
  await sw.send('notificationclick', { notification });
  assert.deepEqual(sw.did, [`new ${SITE}#/ac/3420cc`]);
  sw.tabs.push('https://site.example/blog/', `${SITE}#11.00/41.3000/2.0800`);
  await sw.send('notificationclick', { notification });
  assert.deepEqual(sw.did.slice(1), [`focus ${SITE}#11.00/41.3000/2.0800`, 'open-aircraft 3420cc']);
  assert.equal(closed, 2);
  // A notification that is not one of ours opens nothing.
  await sw.send('notificationclick', { notification: { data: null, close: () => closed++ } });
  assert.equal(sw.did.length, 3);
});
