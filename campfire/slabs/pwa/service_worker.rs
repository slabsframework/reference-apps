use axum::{
    http::{header, HeaderName, HeaderValue, StatusCode},
    response::IntoResponse,
};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/sw.js", handle)
        .name("pwa.service_worker")
        .summary("Serve the Campfire Progressive Web App service worker")
        .public()
}

const SW_JS: &str = r#"const CACHE_NAME = "campfire-v2";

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
          "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"color-scheme\" content=\"light dark\"><title>Offline · Campfire</title></head><body style=\"font-family:system-ui,sans-serif;max-width:34rem;margin:4rem auto;padding:0 1.25rem;line-height:1.5\"><h1>You are offline</h1><p>Reconnect to continue using Campfire.</p></body></html>",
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
  let data = { title: "Campfire", body: "New message", url: "/" };
  if (event.data) {
    try {
      const parsed = event.data.json();
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        data = {
          title: typeof parsed.title === "string" && parsed.title ? parsed.title : "Campfire",
          body: typeof parsed.body === "string" ? parsed.body : "",
          url: typeof parsed.url === "string" ? parsed.url : "/",
        };
      }
    } catch (_) {
      data.body = event.data.text() || "New message";
    }
  }
  event.waitUntil(
    self.registration.showNotification(data.title, {
      body: data.body,
      data: { url: data.url },
    })
  );
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const rawTarget = (event.notification.data && event.notification.data.url) || "/";
  let safeTarget = "/";
  try {
    const parsed = new URL(rawTarget, self.location.origin);
    if (parsed.origin === self.location.origin) {
      safeTarget = parsed.pathname + parsed.search + parsed.hash;
    }
  } catch (_) {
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
    async fn serves_hardened_service_worker_at_sw_js() {
        let app = crate::test_app().await;
        let res = app.get("/sw.js").await;
        assert_eq!(res.status, StatusCode::OK);
        let body = res.text();
        assert!(body.contains("url.origin !== self.location.origin"));
        assert!(body.contains("parsed.origin === self.location.origin"));
        assert!(body.contains("/_slabs/vendor/"));
        assert!(body.contains("event.waitUntil(network.catch(() => {}))"));
        assert!(body.contains("color-scheme"));
        assert!(body.contains("!Array.isArray(parsed)"));
        assert!(body.contains(".then(() => self.clients.claim())"));
    }
}
