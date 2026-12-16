use slabs::SlabsApp;
use sqlx::migrate::Migrator;

slabs::discover_slabs!();

pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

#[cfg(test)]
tokio::task_local! {
    static TEST_SIGNUP_NOTIFY_EMAIL: Option<String>;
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

fn configured_signup_notify_email() -> Option<String> {
    #[cfg(test)]
    if let Ok(override_val) = TEST_SIGNUP_NOTIFY_EMAIL.try_with(Clone::clone) {
        return override_val;
    }
    std::env::var("BEACON_SIGNUP_NOTIFY_EMAIL").ok()
}

fn parse_notify_emails(raw: &str, env_var: &str) -> Vec<String> {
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
                env_var = %env_var,
                "ignoring invalid email address in notification env var"
            );
        }
    }
    recipients
}

/// Return validated notification recipient email addresses from `BEACON_SIGNUP_NOTIFY_EMAIL`.
pub fn signup_notify_emails() -> Vec<String> {
    let Some(raw) = configured_signup_notify_email() else {
        return Vec::new();
    };
    parse_notify_emails(&raw, "BEACON_SIGNUP_NOTIFY_EMAIL")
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
        body_md: &'static str,
        resolved_note: &'static str,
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
            body_md: "Requests for the search index returned HTTP 404 while GitHub Pages synced the new build.",
            resolved_note: "All documentation pages and search assets returned HTTP 200 at 12 ms median latency.",
            created_at: "2026-12-03T14:21:00.000000Z",
            acknowledged_at: "2026-12-03T14:24:00.000000Z",
            resolved_at: "2026-12-03T14:30:00.000000Z",
        },
        DemoIncident {
            id: "inc_01JBEACON00000000000000002",
            monitor_slug: "slabs-homepage",
            title: "Slow edge responses on Slabs Homepage",
            slug: "slow-edge-responses-on-slabs-homepage",
            body_md: "Requests to the homepage returned slow TLS handshakes and intermittent HTTP 502 responses after an edge routing change.",
            resolved_note: "Stale edge cache entries cleared and five consecutive HTTP 200 checks passed.",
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
             VALUES (?, ?, ?, ?, 'major', 'resolved', ?, ?, 2, 'ops@beacon.local', ?, ?, 'usr_seed', ?, ?)",
        )
        .bind(sample.id)
        .bind(monitor_id)
        .bind(sample.title)
        .bind(sample.slug)
        .bind(sample.body_md)
        .bind(&fp)
        .bind(sample.acknowledged_at)
        .bind(sample.resolved_at)
        .bind(sample.created_at)
        .bind(sample.resolved_at)
        .execute(ctx.db.writer())
        .await?;

        sqlx::query(
            "INSERT OR IGNORE INTO incident_updates \
             (id, incident_id, status, body_md, author_name, created_by, created_at) \
             VALUES (?, ?, 'degraded', ?, 'Beacon Probes', 'usr_seed', ?)",
        )
        .bind(format!("upd_open_{}", &sample.id[4..]))
        .bind(sample.id)
        .bind(sample.body_md)
        .bind(sample.created_at)
        .execute(ctx.db.writer())
        .await?;

        sqlx::query(
            "INSERT OR IGNORE INTO incident_updates \
             (id, incident_id, status, body_md, author_name, created_by, created_at) \
             VALUES (?, ?, 'resolved', ?, 'Beacon Probes', 'usr_seed', ?)",
        )
        .bind(format!("upd_res_{}", &sample.id[4..]))
        .bind(sample.id)
        .bind(sample.resolved_note)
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
    test_app_with_config(|config| config).await
}

#[cfg(test)]
pub async fn test_app_with_config(
    configure: impl FnOnce(slabs::AppConfig) -> slabs::AppConfig,
) -> slabs::test::TestApp {
    let app = slabs::test::TestApp::boot_with_config(
        "beacon",
        &MIGRATOR,
        collect_slabs(),
        collect_jobs(),
        configure,
    )
    .await;
    for (user_id, name) in [("usr_1", "Alex"), ("usr_2", "Sam")] {
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query("INSERT INTO users (id, email, name, created_at) VALUES (?, ?, ?, ?)")
            .bind(user_id)
            .bind(format!("{user_id}@example.test"))
            .bind(name)
            .bind(&now)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
    }
    app
}

#[cfg(test)]
pub async fn empty_test_app() -> slabs::test::TestApp {
    slabs::test::TestApp::boot_with_config(
        "beacon",
        &MIGRATOR,
        collect_slabs(),
        collect_jobs(),
        |config| config,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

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
