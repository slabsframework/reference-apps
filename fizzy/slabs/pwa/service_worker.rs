use axum::{
    http::{header, HeaderName, HeaderValue, StatusCode},
    response::IntoResponse,
};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/sw.js", handle)
        .name("pwa.service_worker")
        .summary("Serve the Fizzy Progressive Web App service worker")
        .public()
}

const SW_JS: &str = r#"const CACHE_NAME = "fizzy-v1";

self.addEventListener("install", (_event) => {
  self.skipWaiting();
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    caches.keys().then((keys) =>
      Promise.all(keys.filter((k) => k !== CACHE_NAME).map((k) => caches.delete(k)))
    )
  );
  self.clients.claim();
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
          fetch(req).then((res) => {
            if (res.ok) cache.put(req, res.clone());
            return res;
          })
        )
      )
    );
    return;
  }

  if (url.pathname.startsWith("/_slabs/vendor/")) {
    event.respondWith(
      caches.open(CACHE_NAME).then((cache) =>
        cache.match(req).then((cached) => {
          const revalidate = fetch(req).then((res) => {
            if (res.ok) cache.put(req, res.clone());
            return res;
          });
          if (cached) {
            event.waitUntil(revalidate.catch(() => {}));
            return cached;
          }
          return revalidate;
        })
      )
    );
    return;
  }

  if (req.mode === "navigate") {
    event.respondWith(
      fetch(req).catch(() =>
        new Response(
          "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>Offline · Fizzy</title><style>body{font-family:system-ui,sans-serif;max-width:32rem;margin:4rem auto;padding:0 1.25rem;line-height:1.5}</style></head><body><h1>Offline</h1><p>Reconnect to continue using Fizzy.</p></body></html>",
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
  let data = { title: "Fizzy", body: "Board update", url: "/" };
  if (event.data) {
    try {
      const parsed = event.data.json();
      if (parsed && typeof parsed === "object") {
        data = parsed;
      }
    } catch (_err) {
      data = { title: "Fizzy", body: event.data.text() || "Board update", url: "/" };
    }
  }
  event.waitUntil(
    self.registration.showNotification(data.title || "Fizzy", {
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
        assert!(body.contains("url.origin !== self.location.origin"));
        assert!(body.contains("resolved.origin === self.location.origin"));
    }
}
