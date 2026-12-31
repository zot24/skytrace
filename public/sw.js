// Skytrace service worker. It keeps the app shell (the page, its scripts and styles, the icons and the
// bundled airport list) so the app opens instantly and can be installed. It never stores aircraft data
// or map tiles, and nothing of any other page served from the same origin: every other request goes
// straight to the network.

// The page registers `sw.js?v=<build>`. Each build has its own cache, and the one before is deleted
// when this worker takes over, so the hashed files of old builds do not pile up.
const BUILD = new URL(self.location.href).searchParams.get('v') || '';
const CACHE = `skytrace-shell-${/^[a-z0-9]{1,16}$/.test(BUILD) ? BUILD : 'v1'}`;
// This file sits beside the page, so its folder is the app's.
const ROOT = new URL('./', self.location.href);
const FILES = ['manifest.webmanifest', 'icon.svg', 'icon-192.png', 'icon-512.png', 'icon-maskable-512.png', 'airports.json'];
const SHELL = ['./', 'manifest.webmanifest', 'icon.svg', 'icon-192.png', 'icon-512.png'];

self.addEventListener('install', (event) => {
  event.waitUntil(caches.open(CACHE).then((cache) => cache.addAll(SHELL)).then(() => self.skipWaiting()));
});

self.addEventListener('activate', (event) => {
  event.waitUntil(
    caches.keys()
      .then((keys) => Promise.all(keys.filter((key) => key.startsWith('skytrace-') && key !== CACHE).map((key) => caches.delete(key))))
      .then(() => self.clients.claim()),
  );
});

// The page lists the hashed files it loaded before this worker took control.
self.addEventListener('message', (event) => {
  const data = event.data;
  if (!data || data.type !== 'shell' || !Array.isArray(data.urls)) return;
  const urls = data.urls.filter((url) => typeof url === 'string' && isAsset(new URL(url, self.location.href)));
  event.waitUntil(caches.open(CACHE).then((cache) => Promise.all(urls.map((url) => cache.match(url).then((hit) => hit || cache.add(url).catch(() => undefined))))));
});

// An alert about a starred aircraft, shown by the page where the browser lets only a worker show one, as on
// Android. A click brings the page forward, or opens it, at that aircraft.
self.addEventListener('notificationclick', (event) => {
  event.notification.close();
  const hex = event.notification.data && event.notification.data.hex;
  if (typeof hex !== 'string' || !/^[0-9a-f]{6}$/.test(hex)) return;
  event.waitUntil(
    self.clients.matchAll({ type: 'window', includeUncontrolled: true }).then((tabs) => {
      const tab = tabs.find((t) => isPage(new URL(t.url)));
      if (!tab) return self.clients.openWindow(`${ROOT.href}#/ac/${hex}`);
      return tab.focus().then(() => tab.postMessage({ type: 'open-aircraft', hex }));
    }),
  );
});

function inApp(url) {
  return url.origin === ROOT.origin && url.pathname.startsWith(ROOT.pathname);
}

/** The page itself, however it was linked to: its query and fragment are the app's own. */
function isPage(url) {
  const rest = inApp(url) ? url.pathname.slice(ROOT.pathname.length) : null;
  return rest === '' || rest === 'index.html';
}

/** A file the build hashed into `assets/`. */
function isAsset(url) {
  return inApp(url) && url.pathname.slice(ROOT.pathname.length).startsWith('assets/');
}

/** An icon, the manifest or the airport list. */
function isFile(url) {
  return inApp(url) && FILES.includes(url.pathname.slice(ROOT.pathname.length));
}

async function store(request, response) {
  if (response.ok && response.type === 'basic') {
    const cache = await caches.open(CACHE);
    await cache.put(request, response.clone());
  }
  return response;
}

self.addEventListener('fetch', (event) => {
  const request = event.request;
  if (request.method !== 'GET') return;
  const url = new URL(request.url);

  if (request.mode === 'navigate') {
    // Opening one of the app's files in a tab, or another page of this origin, is not the app.
    if (!isPage(url)) return;
    // The page itself: fresh when online, the kept copy when not.
    event.respondWith(fetch(request).then((res) => store('./', res)).catch(() => caches.match('./').then((hit) => hit || Response.error())));
    return;
  }
  if (isAsset(url)) {
    // Hashed by the build, so a kept copy never goes stale.
    event.respondWith(caches.match(request).then((hit) => hit || fetch(request).then((res) => store(request, res))));
    return;
  }
  if (!isFile(url)) return;
  // Icons, the manifest and the airport list: answer from the kept copy and refresh it behind.
  event.respondWith(
    caches.match(request).then((hit) => {
      const fresh = fetch(request).then((res) => store(request, res));
      if (!hit) return fresh;
      event.waitUntil(fresh.catch(() => undefined));
      return hit;
    }),
  );
});
