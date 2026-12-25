// RigWake service worker: keeps a copy of the app shell so the app opens offline
// and shows "No internet". Network first, so a new deploy shows on the next open,
// but a network that takes over 3 s loses to the kept copy.
// It never touches ntfy or any other site.
const CACHE = 'rigwake-shell';
const SLOW_MS = 3000;
// The local server's development pages and its stand-in for ntfy are left alone: the
// stand-in's stream never ends. The live site has no such paths.
const DEV_ROUTES = ['/dev-ntfy/', '/h264-check/'];
const SHELL = [
  './',
  'index.html',
  'app.css',
  'app.js',
  'ui.js',
  'logic.js',
  'view-link.js',
  'timer.js',
  'timer-link.js',
  'timer-ui.js',
  'screen.html',
  'screen.css',
  'screen.js',
  'screen-logic.js',
  'screen-view.js',
  'screen-ui.js',
  'screen-input.js',
  'manifest.webmanifest',
  'icons/icon-192.png',
  'icons/icon-512.png',
  'fonts/doto.woff2',
  'fonts/martian-mono.woff2',
];

self.addEventListener('install', (event) => {
  // One by one, so a missing file (say, a font) doesn't stop the rest from being kept.
  event.waitUntil(
    caches.open(CACHE)
      .then((cache) => Promise.all(SHELL.map((path) => cache.add(path).catch(() => {}))))
      .then(() => self.skipWaiting()),
  );
});

self.addEventListener('activate', (event) => {
  event.waitUntil(self.clients.claim());
});

self.addEventListener('fetch', (event) => {
  const request = event.request;
  const url = new URL(request.url);
  if (request.method !== 'GET' || url.origin !== self.location.origin) return;
  if (DEV_ROUTES.some((prefix) => url.pathname.startsWith(prefix))) return;
  const kept = () => caches.match(request, { ignoreSearch: true });
  let saved = Promise.resolve();
  const network = fetch(request).then((response) => {
    if (response.ok) {
      const copy = response.clone();
      saved = caches.open(CACHE).then((cache) => cache.put(request, copy));
    }
    return response;
  });
  // Keeps the worker alive until the fresh copy is saved, even if the kept copy answered first.
  event.waitUntil(network.then(() => saved, () => {}).catch(() => {}));
  const slow = new Promise((resolve) => setTimeout(resolve, SLOW_MS, null));
  event.respondWith((async () => {
    try {
      const fast = await Promise.race([network, slow]);
      if (fast) return fast;
      return (await kept()) ?? (await network); // Slow, and nothing kept: keep waiting.
    } catch {
      return (await kept()) ?? Response.error();
    }
  })());
});
