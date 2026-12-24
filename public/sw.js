// Skytrace service worker. It keeps the app shell (the page, its scripts and styles, the icons and the
// bundled airport list) so the app opens instantly and can be installed. It never stores aircraft data
// or map tiles: every request to another origin, and any API-shaped path here, goes straight to the network.
const CACHE = 'skytrace-shell-v1';
const SHELL = ['./', 'manifest.webmanifest', 'icon.svg', 'icon-192.png', 'icon-512.png'];
const API_PATH = /\/(v1|v2|api|health)(\/|$)/;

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
  const urls = data.urls.filter((url) => typeof url === 'string' && isShell(new URL(url, self.location.href)));
  event.waitUntil(caches.open(CACHE).then((cache) => Promise.all(urls.map((url) => cache.match(url).then((hit) => hit || cache.add(url).catch(() => undefined))))));
});

function isShell(url) {
  return url.origin === self.location.origin && !API_PATH.test(url.pathname);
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
  if (!isShell(url)) return;

  if (request.mode === 'navigate') {
    // The page itself: fresh when online, the kept copy when not.
    event.respondWith(fetch(request).then((res) => store('./', res)).catch(() => caches.match('./').then((hit) => hit || Response.error())));
    return;
  }
  if (url.pathname.includes('/assets/')) {
    // Hashed by the build, so a kept copy never goes stale.
    event.respondWith(caches.match(request).then((hit) => hit || fetch(request).then((res) => store(request, res))));
    return;
  }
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
