use axum::http::{header, HeaderMap};
use slabs::SlabsApp;
use sqlx::migrate::Migrator;

slabs::discover_slabs!();

pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

#[cfg(test)]
tokio::task_local! {
    static TEST_PUBLIC_URL: Option<String>;
    static TEST_SIGNUP_NOTIFY_EMAIL: Option<String>;
}

#[cfg(test)]
pub async fn with_public_url<F, T>(url: Option<&str>, fut: F) -> T
where
    F: std::future::Future<Output = T>,
{
    TEST_PUBLIC_URL.scope(url.map(ToOwned::to_owned), fut).await
}

#[cfg(test)]
pub async fn with_signup_notify_email<F, T>(email: Option<&str>, fut: F) -> T
where
    F: std::future::Future<Output = T>,
{
    TEST_SIGNUP_NOTIFY_EMAIL
        .scope(email.map(ToOwned::to_owned), fut)
        .await
}

fn configured_public_url() -> Option<String> {
    #[cfg(test)]
    if let Ok(override_val) = TEST_PUBLIC_URL.try_with(Clone::clone) {
        return override_val;
    }
    std::env::var("BEACON_PUBLIC_URL").ok()
}

fn configured_signup_notify_email() -> Option<String> {
    #[cfg(test)]
    if let Ok(override_val) = TEST_SIGNUP_NOTIFY_EMAIL.try_with(Clone::clone) {
        return override_val;
    }
    std::env::var("BEACON_SIGNUP_NOTIFY_EMAIL").ok()
}

fn is_valid_host_header(host: &str) -> bool {
    !host.is_empty()
        && !host
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '/' | '\\' | '@'))
}

fn fallback_base_url_from_bind(ctx: &slabs::prelude::AppCtx) -> String {
    let bind = ctx.config.bind_addr.trim();
    let host = if bind == "0.0.0.0:0" || bind == "127.0.0.1:0" || bind == "0.0.0.0" {
        "127.0.0.1:3000".to_string()
    } else if bind == "[::]:0" || bind == "[::1]:0" || bind == "[::]" || bind == "::" {
        "[::1]:3000".to_string()
    } else if let Some(rest) = bind.strip_prefix("0.0.0.0:") {
        format!("127.0.0.1:{rest}")
    } else if let Some(rest) = bind.strip_prefix("[::]:") {
        format!("[::1]:{rest}")
    } else if is_valid_host_header(bind) {
        bind.to_string()
    } else {
        "127.0.0.1:3000".to_string()
    };

    let is_loopback =
        host.starts_with("127.0.0.1") || host.starts_with("localhost") || host.starts_with("[::1]");
    let proto = if ctx.config.cookie_secure && !is_loopback {
        "https"
    } else {
        "http"
    };
    format!("{proto}://{host}")
}

fn parse_configured_public_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))?;
    if rest.is_empty() || rest.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    Some(trimmed.to_string())
}

/// Resolve Beacon's absolute public origin (scheme + host, without trailing slash)
/// for clickable links in outbound emails.
///
/// Order of precedence:
/// 1. `BEACON_PUBLIC_URL` (must start with `https://` or `http://`)
/// 2. Incoming request `X-Forwarded-Host` (when `trust_proxy` is enabled) or `Host` header
/// 3. Fallback derived from `ctx.config.bind_addr` (normalizing `0.0.0.0` / `[::]` to loopback)
pub fn public_base_url(ctx: &slabs::prelude::AppCtx, headers: Option<&HeaderMap>) -> String {
    if let Some(raw) = configured_public_url() {
        if let Some(parsed) = parse_configured_public_url(&raw) {
            return parsed;
        }
    }

    if let Some(headers) = headers {
        let forwarded_host = if ctx.config.trust_proxy {
            headers
                .get("x-forwarded-host")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split(',').next())
                .map(str::trim)
                .filter(|h| is_valid_host_header(h))
        } else {
            None
        };
        let host = forwarded_host.or_else(|| {
            headers
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|h| is_valid_host_header(h))
        });

        if let Some(host) = host {
            let proto = if ctx.config.cookie_secure
                || headers
                    .get("x-forwarded-proto")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.split(',').next())
                    .is_some_and(|p| p.trim().eq_ignore_ascii_case("https"))
            {
                "https"
            } else {
                "http"
            };
            return format!("{proto}://{host}");
        }
    }

    fallback_base_url_from_bind(ctx)
}

/// Convert a relative path (or existing HTTP/HTTPS URL) into a full clickable URL.
pub fn public_url(
    ctx: &slabs::prelude::AppCtx,
    headers: Option<&HeaderMap>,
    path_or_url: &str,
) -> String {
    let trimmed = path_or_url.trim();
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        return trimmed.to_string();
    }
    let base = public_base_url(ctx, headers);
    if trimmed.starts_with('/') {
        format!("{base}{trimmed}")
    } else {
        format!("{base}/{trimmed}")
    }
}

/// Return validated notification recipient email address(es) from `BEACON_SIGNUP_NOTIFY_EMAIL`.
pub fn signup_notify_emails() -> Vec<String> {
    let Some(raw) = configured_signup_notify_email() else {
        return Vec::new();
    };
    let mut recipients = Vec::new();
    for part in raw.split([',', ';']) {
        let trimmed = part.trim().to_ascii_lowercase();
        if trimmed.is_empty() || recipients.contains(&trimmed) {
            continue;
        }
        let mut v = slabs::prelude::Validate::new();
        v.email("email", &trimmed);
        if v.is_empty() {
            recipients.push(trimmed);
        } else {
            tracing::warn!(
                recipient = %trimmed,
                "ignoring invalid email address in BEACON_SIGNUP_NOTIFY_EMAIL"
            );
        }
    }
    recipients
}

fn demo_incidents_enabled() -> bool {
    std::env::var("BEACON_SEED_DEMO_INCIDENTS")
        .ok()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

async fn seed_demo_incidents(ctx: &slabs::prelude::AppCtx) -> slabs::SlabResult<()> {
    struct DemoIncident {
        id: &'static str,
        monitor_slug: &'static str,
        title: &'static str,
        slug: &'static str,
        severity: &'static str,
        body_md: &'static str,
        created_at: &'static str,
        acknowledged_at: &'static str,
        resolved_at: &'static str,
    }

    const SAMPLES: &[DemoIncident] = &[
        DemoIncident {
            id: "inc_01JBEACON00000000000000001",
            monitor_slug: "slabs-docs",
            title: "Stale search asset on Slabs Docs after deploy",
            slug: "stale-search-asset-on-slabs-docs-after-deploy",
            severity: "minor",
            body_md: "### Summary\n\nAfter publishing the `v0.14.1` build to `https://slabsframework.github.io/slabs/docs/`, requests for the search index returned HTTP 404 for 9 minutes while GitHub Pages finished syncing the new artifact.\n\n### Timeline\n\n- **14:21 UTC:** The first check after the release workflow reported a degraded response.\n- **14:24 UTC:** HTML documentation pages stayed up with HTTP 200 while the search manifest finished propagating.\n- **14:30 UTC:** All docs routes and search assets returned HTTP 200 at 12 ms median latency. Incident marked resolved.\n\n### Follow-up\n\nValidate the generated search manifest in CI before uploading the Pages artifact.",
            created_at: "2026-12-03T14:21:00.000000Z",
            acknowledged_at: "2026-12-03T14:24:00.000000Z",
            resolved_at: "2026-12-03T14:30:00.000000Z",
        },
        DemoIncident {
            id: "inc_01JBEACON00000000000000002",
            monitor_slug: "slabs-homepage",
            title: "Elevated edge latency on Slabs Homepage",
            slug: "elevated-edge-latency-on-slabs-homepage",
            severity: "major",
            body_md: "### Summary\n\nRequests to `https://slabsframework.github.io/slabs/` returned slow TLS handshakes and intermittent HTTP 502 responses for 14 minutes after an edge routing change.\n\n### Timeline\n\n- **18:04 UTC:** Beacon Probes recorded two consecutive slow checks above 1,800 ms and opened this incident.\n- **18:07 UTC:** An operator acknowledged the alert and confirmed slow origin fetches from the `iad` edge node.\n- **18:13 UTC:** Stale edge cache entries expired and responses dropped below 40 ms.\n- **18:18 UTC:** Five consecutive HTTP 200 checks passed. Incident marked resolved.\n\n### Follow-up\n\nKeep the 60-second check interval and verify static cache headers after deploys.",
            created_at: "2026-12-04T18:04:00.000000Z",
            acknowledged_at: "2026-12-04T18:07:00.000000Z",
            resolved_at: "2026-12-04T18:18:00.000000Z",
        },
    ];

    for sample in SAMPLES {
        let monitor_id: Option<(String,)> =
            sqlx::query_as("SELECT id FROM monitors WHERE slug = ?")
                .bind(sample.monitor_slug)
                .fetch_optional(ctx.db.reader())
                .await?;
        let monitor_id = monitor_id.map(|(id,)| id);
        let fp = slabs::prelude::fingerprint(&["incident", "demo", sample.slug]);

        sqlx::query(
            "INSERT OR IGNORE INTO status_incidents \
             (id, monitor_id, title, slug, severity, status, body_md, fingerprint, version, \
              acknowledged_by, acknowledged_at, resolved_at, created_by, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, 'resolved', ?, ?, 2, 'ops@beacon.local', ?, ?, 'usr_seed', ?, ?)",
        )
        .bind(sample.id)
        .bind(monitor_id)
        .bind(sample.title)
        .bind(sample.slug)
        .bind(sample.severity)
        .bind(sample.body_md)
        .bind(&fp)
        .bind(sample.acknowledged_at)
        .bind(sample.resolved_at)
        .bind(sample.created_at)
        .bind(sample.resolved_at)
        .execute(ctx.db.writer())
        .await?;
    }

    Ok(())
}

pub async fn boot(config: slabs::AppConfig) -> slabs::SlabResult<SlabsApp> {
    let app = SlabsApp::boot(config, &MIGRATOR, collect_slabs(), collect_jobs()).await?;
    if demo_incidents_enabled() {
        seed_demo_incidents(&app.ctx).await?;
    }
    Ok(app.with_schedules(collect_schedules()))
}

#[cfg(test)]
pub async fn test_app() -> slabs::test::TestApp {
    let app =
        slabs::test::TestApp::boot("beacon", &MIGRATOR, collect_slabs(), collect_jobs()).await;
    for (user_id, role) in [
        ("usr_1", "member"),
        ("usr_member", "member"),
        ("usr_admin", "admin"),
    ] {
        sqlx::query(
            "INSERT INTO users (id, email, name, password_hash, role, created_at) VALUES (?, ?, ?, 'hash', ?, ?)",
        )
        .bind(user_id)
        .bind(format!("{user_id}@example.test"))
        .bind(user_id)
        .bind(role)
        .bind(app.ctx.clock.now_rfc3339())
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at) VALUES ('org_beacon', ?, ?, ?)",
        )
        .bind(user_id)
        .bind(role)
        .bind(app.ctx.clock.now_rfc3339())
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
    }
    app
}

#[cfg(test)]
mod branding_tests {
    const BRANDING_MIGRATION: &str =
        include_str!("../migrations/20261207032323_beacon_probes_branding.sql");

    #[tokio::test]
    async fn branding_migration_updates_defaults_and_preserves_custom_names() {
        let app = crate::test_app().await;
        let (site_name,): (String,) =
            sqlx::query_as("SELECT site_name FROM settings WHERE id = 'default'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        let (org_name,): (String,) =
            sqlx::query_as("SELECT name FROM organizations WHERE id = 'org_beacon'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(site_name, "Beacon Probes");
        assert_eq!(org_name, "Beacon Probes");

        for (site, org, expected_site, expected_org) in [
            ("Beacon Status", "Beacon", "Beacon Probes", "Beacon Probes"),
            ("Beacon", "Acme", "Beacon Probes", "Acme"),
            ("Acme Status", "Acme", "Acme Status", "Acme"),
        ] {
            sqlx::query("UPDATE settings SET site_name = ? WHERE id = 'default'")
                .bind(site)
                .execute(app.ctx.db.writer())
                .await
                .unwrap();
            sqlx::query("UPDATE organizations SET name = ? WHERE id = 'org_beacon'")
                .bind(org)
                .execute(app.ctx.db.writer())
                .await
                .unwrap();
            sqlx::raw_sql(BRANDING_MIGRATION)
                .execute(app.ctx.db.writer())
                .await
                .unwrap();
            let (site_name,): (String,) =
                sqlx::query_as("SELECT site_name FROM settings WHERE id = 'default'")
                    .fetch_one(app.ctx.db.reader())
                    .await
                    .unwrap();
            let (org_name,): (String,) =
                sqlx::query_as("SELECT name FROM organizations WHERE id = 'org_beacon'")
                    .fetch_one(app.ctx.db.reader())
                    .await
                    .unwrap();
            assert_eq!(site_name, expected_site);
            assert_eq!(org_name, expected_org);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[tokio::test]
    async fn public_url_prefers_configured_url_then_headers_then_bind_addr() {
        let app = test_app().await;

        // Without config or headers, falls back to bind_addr as a full http:// URL
        with_public_url(None, async {
            let url = public_url(&app.ctx, None, "/incidents/inc_1");
            assert_eq!(url, "http://127.0.0.1:3000/incidents/inc_1");

            // Request Host + X-Forwarded-Proto produces an https:// URL
            let mut headers = HeaderMap::new();
            headers.insert(header::HOST, HeaderValue::from_static("beaconprobes.com"));
            headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
            assert_eq!(
                public_url(&app.ctx, Some(&headers), "/invitations/tok"),
                "https://beaconprobes.com/invitations/tok"
            );
        })
        .await;

        // Configured BEACON_PUBLIC_URL wins over headers and trims trailing slash
        with_public_url(Some("https://beaconprobes.com/"), async {
            let mut headers = HeaderMap::new();
            headers.insert(header::HOST, HeaderValue::from_static("localhost:3000"));
            assert_eq!(
                public_url(&app.ctx, Some(&headers), "/subscribe/confirm?id=sub_1"),
                "https://beaconprobes.com/subscribe/confirm?id=sub_1"
            );
        })
        .await;

        // Already-absolute URLs pass through unchanged
        assert_eq!(
            public_url(&app.ctx, None, "https://status.example.com/dashboard"),
            "https://status.example.com/dashboard"
        );
    }

    #[tokio::test]
    async fn signup_notify_emails_parses_valid_addresses_and_skips_invalid_ones() {
        with_signup_notify_email(None, async {
            assert!(signup_notify_emails().is_empty());
        })
        .await;

        with_signup_notify_email(
            Some(" Founder@Example.com , not-an-email ; ops@example.com, founder@example.com "),
            async {
                assert_eq!(
                    signup_notify_emails(),
                    vec![
                        "founder@example.com".to_string(),
                        "ops@example.com".to_string()
                    ]
                );
            },
        )
        .await;
    }
}
