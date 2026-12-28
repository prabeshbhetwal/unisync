// Network first, so a new deployment is used at once; the cache only serves offline.
const CACHE = "unisync-web-v1";
self.addEventListener("fetch", (event) => {
  const { request } = event;
  if (request.method !== "GET" || new URL(request.url).origin !== location.origin) return;
  if (!/\/(assets\/[^/]+|index\.html|theme\.js|icon\.svg|manifest\.webmanifest)?$/.test(new URL(request.url).pathname)) return;
  event.respondWith(
    fetch(request)
      .then((response) => {
        if (response.ok) {
          const copy = response.clone();
          event.waitUntil(caches.open(CACHE).then((cache) => cache.put(request, copy)));
        }
        return response;
      })
      .catch(async () => (await caches.match(request)) || Response.error()),
  );
});
self.addEventListener("activate", (event) => event.waitUntil(clients.claim()));
