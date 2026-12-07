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

/// Return validated notification recipient email address(es) from `BEACON_SIGNUP_NOTIFY_EMAIL`.
pub fn signup_notify_emails() -> Vec<String> {
    let Some(raw) = configured_signup_notify_email() else {
        return Vec::new();
    };
    parse_notify_emails(&raw, "BEACON_SIGNUP_NOTIFY_EMAIL")
}

/// Send Slabs incident emails (bug reports, 5xx errors, panics, dead jobs) to
/// `BEACON_SIGNUP_NOTIFY_EMAIL` when `SLABS_INCIDENT_NOTIFY_EMAIL` is unset, so
/// deployments that only configured signup alerts still hear about bug reports.
pub fn with_incident_notify_fallback(config: slabs::AppConfig) -> slabs::AppConfig {
    if !config.incident_notify_emails.is_empty() {
        return config;
    }
    let fallback = signup_notify_emails();
    if fallback.is_empty() {
        config
    } else {
        config.with_incident_notify_emails(fallback)
    }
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
    let config = with_incident_notify_fallback(config);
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
    for (user_id, role) in [
        ("usr_1", "member"),
        ("usr_member", "member"),
        ("usr_admin", "admin"),
    ] {
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO users (id, email, name, password_hash, role, email_verified_at, created_at) VALUES (?, ?, ?, 'hash', ?, ?, ?)",
        )
        .bind(user_id)
        .bind(format!("{user_id}@example.test"))
        .bind(user_id)
        .bind(role)
        .bind(&now)
        .bind(&now)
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

/// Issue a named Bearer token for `user_id` bound to `organization_id`, the way
/// `POST /api/tokens` binds it to the organization the user is signed in to.
/// Returns the token ID and the plaintext token.
#[cfg(test)]
pub async fn org_token(
    app: &slabs::test::TestApp,
    user_id: &str,
    organization_id: &str,
    description: &str,
    permission: &str,
) -> (String, String) {
    let issued = app
        .ctx
        .auth
        .issue_access_token(user_id, "member", description, permission)
        .await
        .expect("issue test bearer token");
    sqlx::query("INSERT INTO organization_access_tokens (token_id, organization_id) VALUES (?, ?)")
        .bind(&issued.id)
        .bind(organization_id)
        .execute(app.ctx.db.writer())
        .await
        .expect("bind test bearer token to organization");
    (issued.id, issued.token)
}

/// Plaintext Bearer token for `user_id` bound to `organization_id`.
#[cfg(test)]
pub async fn org_bearer(
    app: &slabs::test::TestApp,
    user_id: &str,
    organization_id: &str,
    permission: &str,
) -> String {
    org_token(app, user_id, organization_id, "test", permission)
        .await
        .1
}

/// Append a signed organization cookie to a session cookie header.
#[cfg(test)]
pub fn with_org_cookie(
    app: &slabs::test::TestApp,
    session_cookie: &str,
    organization_id: &str,
) -> String {
    let org_cookie =
        crate::discovered_slabs::_organizations::sign_org_cookie(&app.ctx, organization_id)
            .expect("sign organization cookie");
    format!(
        "{session_cookie}; {}={}",
        org_cookie.name(),
        org_cookie.value()
    )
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

    #[tokio::test]
    async fn incident_notify_fallback_uses_signup_recipients_only_when_slabs_var_is_unset() {
        let base = || slabs::AppConfig::for_test("beacon", std::env::temp_dir());

        with_signup_notify_email(None, async {
            assert!(with_incident_notify_fallback(base())
                .incident_notify_emails
                .is_empty());
        })
        .await;

        with_signup_notify_email(Some("Owner@Example.com, not-an-email"), async {
            assert_eq!(
                with_incident_notify_fallback(base()).incident_notify_emails,
                vec!["owner@example.com".to_string()]
            );

            let explicit = base().with_incident_notify_email("bugs@example.com, qa@example.com");
            assert_eq!(
                with_incident_notify_fallback(explicit).incident_notify_emails,
                vec!["bugs@example.com".to_string(), "qa@example.com".to_string()]
            );
        })
        .await;
    }
}

#[cfg(test)]
mod email_verification_migration_tests {
    const MIGRATION: &str =
        include_str!("../migrations/20261207184619_user_email_verification.sql");

    #[tokio::test]
    async fn backfill_verifies_only_accounts_with_an_accepted_invitation() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        for (id, email) in [
            ("usr_invited", "invited@example.com"),
            ("usr_pending", "pending@example.com"),
            ("usr_plain", "plain@example.com"),
        ] {
            sqlx::query(
                "INSERT INTO users (id, email, name, password_hash, role, created_at) \
                 VALUES (?, ?, 'Person', 'hash', 'member', ?)",
            )
            .bind(id)
            .bind(email)
            .bind(&now)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        }
        for (id, email, accepted_at) in [
            ("inv_accepted", "Invited@Example.com", Some(now.as_str())),
            ("inv_pending", "pending@example.com", None),
        ] {
            sqlx::query(
                "INSERT INTO organization_invitations \
                 (id, organization_id, email, invited_by, created_at, accepted_at) \
                 VALUES (?, 'org_beacon', ?, 'usr_admin', ?, ?)",
            )
            .bind(id)
            .bind(email)
            .bind(&now)
            .bind(accepted_at)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        }

        let backfill = MIGRATION
            .split(';')
            .find(|statement| statement.trim_start().contains("UPDATE users"))
            .expect("backfill statement");
        sqlx::raw_sql(backfill)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();

        for (id, expected) in [
            ("usr_invited", true),
            ("usr_pending", false),
            ("usr_plain", false),
        ] {
            let (verified_at,): (Option<String>,) =
                sqlx::query_as("SELECT email_verified_at FROM users WHERE id = ?")
                    .bind(id)
                    .fetch_one(app.ctx.db.reader())
                    .await
                    .unwrap();
            assert_eq!(verified_at.is_some(), expected, "{id}");
        }
    }
}
