use axum::{
    extract::State,
    http::HeaderMap,
    response::{IntoResponse, Response},
    Json,
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use super::_helpers::{load_or_build_snapshot, summarize_snapshot};
use crate::discovered_slabs::_layout::{
    render_marketing_bento, render_marketing_hero, resolve_theme, shell_themed, Brand, ShellNav,
};
use crate::discovered_slabs::_organizations::{
    load_optional_organization, DEFAULT_ORGANIZATION_ID,
};

pub fn slab() -> SlabDef {
    SlabDef::get("/", handle)
        .name("status.show_home")
        .summary("Render the Beacon Probes landing page or JSON status snapshot")
        .public()
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
) -> SlabResult<Response> {
    if wants_json(&headers) {
        let snapshot = load_or_build_snapshot(&ctx, DEFAULT_ORGANIZATION_ID).await?;
        return Ok((jar, Json(snapshot)).into_response());
    }

    let session = ctx.auth.optional_session(&jar).await?;
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let theme = resolve_theme(&ctx, &jar);
    let snapshot = load_or_build_snapshot(&ctx, DEFAULT_ORGANIZATION_ID).await?;
    let stats = summarize_snapshot(&snapshot);
    let brand = Brand::app_default();
    let current_org = load_optional_organization(&ctx, &jar, session.as_ref()).await;

    let page = shell_themed(
        &ctx,
        &brand,
        &ShellNav::new(
            session.as_ref(),
            current_org.as_ref(),
            crate::routes::status::show_home(),
        ),
        theme,
        "",
        flash.as_ref(),
        maud! {
            (render_marketing_hero(
                &snapshot.overall_status,
                &snapshot.overall_label,
                stats.up_count,
                stats.total_count,
                stats.avg_latency,
                session.is_some(),
            ))
            (render_marketing_bento())
        },
    );

    Ok((jar, page).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovered_slabs::status::_helpers::StatusSnapshot;
    use axum::{
        body::Body,
        http::{header, Method, Request},
    };

    async fn seed_monitor(app: &slabs::test::TestApp, status: &str) -> String {
        let mon_id = id::new("mon");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, position, status, last_status_code, last_latency_ms, last_checked_at, enabled, created_by, created_at, updated_at)
             VALUES (?, 'Core API', 'core-api', 'https://api.example.com/health', 100.0, ?, 200, 42, ?, 1, 'usr_seed', ?, ?)",
        )
        .bind(&mon_id)
        .bind(status)
        .bind(&now)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        mon_id
    }

    #[tokio::test]
    async fn root_renders_marketing_landing_and_hides_login_when_signed_in() {
        let app = crate::test_app().await;
        let _mon_id = seed_monitor(&app, "up").await;

        let html_res = app.get("/").await;
        html_res
            .assert_ok()
            .assert_contains("data-theme=\"system\"")
            .assert_contains("All systems operational")
            .assert_contains("Check your URLs")
            .assert_contains("on a live page")
            .assert_contains("How Beacon Probes runs")
            .assert_contains("<title>Beacon Probes</title>")
            .assert_contains("https://github.com/slabsframework/reference-apps/tree/main/beacon")
            .assert_contains("href=\"/dashboard\"")
            .assert_contains("View the dashboard")
            .assert_contains("Create an account")
            .assert_contains("Sign in");

        let anon_html = html_res.text();
        assert!(anon_html.contains("JSON API"));
        assert!(anon_html.contains("signed webhooks"));
        assert!(!anon_html.contains("href=\"/docs\""));
        assert!(!anon_html.contains("Subscribe to alerts"));
        assert!(!anon_html.contains("#subscribe"));
        assert!(!anon_html.contains("id=\"live-status\""));
        assert!(!anon_html.contains("id=\"probe-terminal\""));
        assert!(!anon_html.contains("id=\"subscriber-email\""));
        assert!(!anon_html.to_ascii_lowercase().contains("sqlite"));

        // Logged-in users can still view / with login/create-account buttons hidden
        let authed_cookie = app.acting_as("usr_member", "member").await;
        let authed_res = app.get_with_cookie("/", &authed_cookie).await;
        authed_res
            .assert_ok()
            .assert_contains("Check your URLs")
            .assert_contains("on a live page")
            .assert_contains("How Beacon Probes runs")
            .assert_contains("<title>Beacon Probes</title>")
            .assert_contains("Open dashboard");
        let authed_html = authed_res.text();
        assert!(authed_html.contains("href=\"/docs\""));
        assert!(!authed_html.contains(">Sign in<"));
        assert!(!authed_html.contains("Create an account"));
        assert!(!authed_html.contains("href=\"/login\""));
        assert!(!authed_html.contains("id=\"live-status\""));

        // JSON clients requesting / still receive the live status snapshot
        let json_req = Request::builder()
            .method(Method::GET)
            .uri("/")
            .header(header::ACCEPT, "application/json")
            .body(Body::empty())
            .unwrap();
        let json_res = app.request(json_req).await;
        json_res.assert_ok();
        let snapshot: StatusSnapshot = json_res.json();
        assert_eq!(snapshot.overall_status, "operational");
        assert_eq!(snapshot.monitors.len(), 1);
    }

    #[tokio::test]
    async fn homepage_branding_stays_hardcoded_when_accounts_edit_settings_or_logo() {
        let app = crate::test_app().await;

        let default_admin = app.acting_as("usr_admin", "admin").await;
        app.post_plain_form_with_cookie(
            "/settings",
            &default_admin,
            "site_name=Renamed+Probes&tagline=Edited+default+tagline",
        )
        .await
        .assert_redirect("/organization");

        sqlx::query("UPDATE settings SET logo_blob_id = 'blb_custom_default' WHERE id = 'default'")
            .execute(app.ctx.db.writer())
            .await
            .unwrap();

        let acme_signup = app
            .post_form(
                "/signup",
                "name=Acme+Admin&email=acme-home@example.com&password=strong-password-1",
            )
            .await;
        let acme_cookie = acme_signup.session_cookie().expect("acme session");
        app.post_plain_form_with_cookie(
            "/settings",
            &acme_cookie,
            "site_name=Acme+Custom&tagline=Acme+private+tagline",
        )
        .await
        .assert_redirect("/organization");

        for html in [
            app.get("/").await.assert_ok().text(),
            app.get_with_cookie("/", &default_admin)
                .await
                .assert_ok()
                .text(),
            app.get_with_cookie("/", &acme_cookie)
                .await
                .assert_ok()
                .text(),
        ] {
            assert!(html.contains("<title>Beacon Probes</title>"));
            assert!(html.contains("Live endpoint checks and incident updates."));
            assert!(!html.contains("Renamed Probes"));
            assert!(!html.contains("Edited default tagline"));
            assert!(!html.contains("Acme Custom"));
            assert!(!html.contains("Acme private tagline"));
            assert!(!html.contains("/brand/logo/"));
        }
    }
}
