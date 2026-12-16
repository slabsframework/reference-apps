// Retire the status app's previous root-domain worker on its next update.
self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", event => {
  event.waitUntil(Promise.all([
    caches.delete("beacon-v1"),
    self.registration.unregister()
  ]));
});
