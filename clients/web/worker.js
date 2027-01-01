// Lets the app start without the internet: the server at home is enough. What the site has now
// goes first, so that a new version comes at once.
'use strict';

const KEPT = 'app';

self.addEventListener('install', () => self.skipWaiting());
self.addEventListener('activate', (event) => event.waitUntil(self.clients.claim()));
self.addEventListener('fetch', (event) => {
  const { request } = event;
  // The calls to the server at home are none of its business
  if (request.method !== 'GET' || !request.url.startsWith(self.registration.scope)) return;
  const answer = async () => {
    const kept = await caches.open(KEPT);
    try {
      const fresh = await fetch(request);
      if (fresh.ok) await kept.put(request, fresh.clone());
      return fresh;
    } catch (problem) {
      const old = await kept.match(request, { ignoreSearch: true });
      if (old) return old;
      throw problem;
    }
  };
  event.respondWith(answer());
});
