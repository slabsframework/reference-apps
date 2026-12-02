use axum::{
    http::{header, HeaderName, HeaderValue, StatusCode},
    response::IntoResponse,
};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/service-worker.js", handle)
        .name("pwa.service_worker")
        .summary("Serve the Writebook Progressive Web App service worker")
}

const SW_JS: &str = r#"const CACHE_NAME = "writebook-v1";

self.addEventListener("install", (event) => {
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

  if (url.pathname.startsWith("/assets/") || url.pathname.startsWith("/_slabs/vendor/")) {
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

  if (req.mode === "navigate") {
    event.respondWith(
      fetch(req).catch(() =>
        new Response("<h1>Offline</h1><p>Reconnect to continue reading on Writebook.</p>", {
          status: 503,
          headers: { "Content-Type": "text/html; charset=utf-8" },
        })
      )
    );
  }
});

self.addEventListener("push", (event) => {
  const data = event.data ? event.data.json() : { title: "Writebook", body: "New chapter published" };
  event.waitUntil(
    self.registration.showNotification(data.title || "Writebook", {
      body: data.body || "",
      data: { url: data.url || "/" },
    })
  );
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const target = (event.notification.data && event.notification.data.url) || "/";
  event.waitUntil(clients.openWindow(target));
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
        let res = app.get("/service-worker.js").await;
        assert_eq!(res.status, StatusCode::OK);
        assert!(res.text().contains("addEventListener"));
    }
}
