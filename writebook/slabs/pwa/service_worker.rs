use axum::{
    http::{header, HeaderName, HeaderValue, StatusCode},
    response::IntoResponse,
};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/sw.js", handle)
        .name("pwa.service_worker")
        .summary("Serve the Writebook Progressive Web App service worker")
        .public()
}

const SW_JS: &str = r#"const CACHE_NAME = "writebook-v1";

self.addEventListener("install", () => {
  self.skipWaiting();
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) =>
        Promise.all(keys.filter((k) => k !== CACHE_NAME).map((k) => caches.delete(k)))
      )
      .then(() => self.clients.claim())
  );
});

self.addEventListener("fetch", (event) => {
  const req = event.request;
  if (req.method !== "GET") return;
  const url = new URL(req.url);
  if (url.origin !== self.location.origin) return;

  if (url.pathname.startsWith("/assets/")) {
    event.respondWith(
      caches.open(CACHE_NAME).then((cache) =>
        cache.match(req).then((cached) =>
          cached ||
          fetch(req)
            .then((res) => {
              if (res.ok) cache.put(req, res.clone());
              return res;
            })
            .catch(() => new Response("", { status: 503 }))
        )
      )
    );
    return;
  }

  if (url.pathname.startsWith("/_slabs/vendor/")) {
    event.respondWith(
      caches.open(CACHE_NAME).then((cache) =>
        cache.match(req).then((cached) => {
          const network = fetch(req).then((res) => {
            if (res.ok) cache.put(req, res.clone());
            return res;
          });
          if (cached) {
            event.waitUntil(network.catch(() => {}));
            return cached;
          }
          return network.catch(() => new Response("", { status: 503 }));
        })
      )
    );
    return;
  }

  if (req.mode === "navigate") {
    event.respondWith(
      fetch(req).catch(() =>
        new Response(
          "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>Offline · Writebook</title><style>:root{color-scheme:light dark}body{margin:0;min-height:100dvh;display:grid;place-items:center;padding:2rem;font-family:system-ui,-apple-system,sans-serif;line-height:1.5}main{max-width:28rem;text-align:center}h1{margin:0 0 .5rem;font-size:1.5rem}p{margin:0;opacity:.75}</style></head><body><main><h1>You are offline</h1><p>Reconnect to continue reading on Writebook.</p></main></body></html>",
          {
            status: 503,
            headers: { "Content-Type": "text/html; charset=utf-8" },
          }
        )
      )
    );
  }
});

self.addEventListener("push", (event) => {
  let data = { title: "Writebook", body: "New chapter published", url: "/" };
  if (event.data) {
    try {
      const parsed = event.data.json();
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        data = { ...data, ...parsed };
      }
    } catch (_err) {
      data = { title: "Writebook", body: event.data.text() || "New chapter published", url: "/" };
    }
  }
  event.waitUntil(
    self.registration.showNotification(data.title || "Writebook", {
      body: data.body || "",
      data: { url: data.url || "/" },
    })
  );
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const rawTarget = (event.notification.data && event.notification.data.url) || "/";
  let safeTarget = "/";
  try {
    const resolved = new URL(rawTarget, self.location.origin);
    if (resolved.origin === self.location.origin) {
      safeTarget = resolved.pathname + resolved.search + resolved.hash;
    }
  } catch (_err) {
    safeTarget = "/";
  }
  event.waitUntil(clients.openWindow(safeTarget));
});
"#;

async fn handle() -> impl IntoResponse {
    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/javascript; charset=utf-8"),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
            (
                HeaderName::from_static("service-worker-allowed"),
                HeaderValue::from_static("/"),
            ),
        ],
        SW_JS,
    )
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    #[tokio::test]
    async fn serves_service_worker() {
        let app = crate::test_app().await;
        let res = app.get("/sw.js").await;
        assert_eq!(res.status, StatusCode::OK);
        let body = res.text();
        assert!(body.contains(".then(() => self.clients.claim())"));
        assert!(body.contains("url.origin !== self.location.origin"));
        assert!(body.contains("resolved.origin === self.location.origin"));
        assert!(body.contains("event.waitUntil(network.catch(() => {}))"));
        assert!(body.contains("return network.catch(() => new Response(\"\", { status: 503 }))"));
        assert!(body.contains("<!DOCTYPE html>"));
        assert!(body.contains("!Array.isArray(parsed)"));
    }
}
