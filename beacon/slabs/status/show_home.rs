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
    render_marketing_bento, render_marketing_hero, resolve_theme, shell_themed_with_seo, Brand,
    ShellNav,
};
use crate::discovered_slabs::_organizations::{
    load_optional_organization, DEFAULT_ORGANIZATION_ID,
};
use crate::discovered_slabs::_seo::{
    absolute_url, homepage_json_ld, og_image_url, public_alternates, PageSeo, OG_IMAGE_ALT,
};

const HOME_TITLE: &str = "Beacon Probes · Uptime monitor and live status page";
const HOME_DESCRIPTION: &str = "Beacon Probes checks HTTP endpoints every 60 seconds, publishes a live status page, and sends email or signed webhook alerts. Use the hosted instance or self-host it.";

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

    let canonical_url = absolute_url(&ctx, Some(&headers), crate::routes::status::show_home());
    let seo = PageSeo {
        full_title: HOME_TITLE.to_string(),
        description: HOME_DESCRIPTION.to_string(),
        canonical_url: Some(canonical_url.clone()),
        robots: Robots::Index,
        og_type: "website",
        og_site_name: brand.site_name.clone(),
        og_image_url: Some(og_image_url(&ctx, Some(&headers))),
        og_image_alt: OG_IMAGE_ALT.to_string(),
        article_published_time: None,
        article_modified_time: None,
        alternates: public_alternates(&ctx, Some(&headers), Some(&canonical_url)),
        json_ld: vec![homepage_json_ld(&ctx, Some(&headers), HOME_DESCRIPTION)],
    };

    let page = shell_themed_with_seo(
        &ctx,
        &brand,
        &ShellNav::new(
            session.as_ref(),
            current_org.as_ref(),
            crate::routes::status::show_home(),
        ),
        theme,
        &seo,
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
    async fn root_renders_marketing_landing_with_seo_aeo_and_hides_login_when_signed_in() {
        let app =
            crate::test_app_with_config(|c| c.with_public_url("https://beaconprobes.com")).await;
        let _mon_id = seed_monitor(&app, "up").await;

        let html_res = app.get("/").await;
        html_res
            .assert_ok()
            .assert_contains("data-theme=\"system\"")
            .assert_contains("All systems operational")
            .assert_contains("Uptime monitoring")
            .assert_contains("on a live status page")
            .assert_contains("How Beacon Probes monitors endpoints")
            .assert_contains("Technical specifications")
            .assert_contains("Frequently asked questions")
            .assert_contains("<title>Beacon Probes · Uptime monitor and live status page</title>")
            .assert_contains("rel=\"canonical\" href=\"https://beaconprobes.com/\"")
            .assert_contains("property=\"og:title\" content=\"Beacon Probes · Uptime monitor and live status page\"")
            .assert_contains("name=\"twitter:card\" content=\"summary_large_image\"")
            .assert_contains("rel=\"alternate\" type=\"text/markdown\" href=\"https://beaconprobes.com/llms.txt\"")
            .assert_contains("rel=\"sitemap\" type=\"application/xml\" href=\"/sitemap.xml\"")
            .assert_contains("rel=\"manifest\" href=\"/manifest.webmanifest\"")
            .assert_contains("type=\"application/ld+json\"")
            .assert_contains("\"@type\":\"SoftwareApplication\"")
            .assert_contains("\"@type\":\"FAQPage\"")
            .assert_contains("\"@type\":\"Organization\"")
            .assert_contains("\"@type\":\"WebSite\"")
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

        // Verify the OG image asset referenced by og:image is served cleanly
        let og_url = app.ctx.assets.url("og-image.png");
        assert!(anon_html.contains(&format!("https://beaconprobes.com{og_url}")));
        app.get(&og_url)
            .await
            .assert_ok()
            .assert_header("content-type", "image/png");

        // Logged-in users can still view / with login/create-account buttons hidden
        let authed_cookie = app.acting_as("usr_member", "member").await;
        let authed_res = app.get_with_cookie("/", &authed_cookie).await;
        authed_res
            .assert_ok()
            .assert_contains("Uptime monitoring")
            .assert_contains("on a live status page")
            .assert_contains("How Beacon Probes monitors endpoints")
            .assert_contains("<title>Beacon Probes · Uptime monitor and live status page</title>")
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
            assert!(
                html.contains("<title>Beacon Probes · Uptime monitor and live status page</title>")
            );
            assert!(html.contains("Live endpoint checks and incident updates."));
            assert!(!html.contains("Renamed Probes"));
            assert!(!html.contains("Edited default tagline"));
            assert!(!html.contains("Acme Custom"));
            assert!(!html.contains("Acme private tagline"));
            assert!(!html.contains("/brand/logo/"));
        }
    }

    #[tokio::test]
    async fn header_brand_links_to_dashboard_when_signed_in_to_an_organization() {
        let app = crate::test_app().await;

        let anon_html = app.get("/dashboard").await.assert_ok().text();
        let anon_header = anon_html.split("</header>").next().expect("header markup");
        assert!(
            anon_header.contains(
                r#"<a class="flex items-center gap-2.5 font-semibold tracking-tight text-foreground shrink-0" href="/">"#
            ) || anon_header.contains(
                r#"<a href="/" class="flex items-center gap-2.5 font-semibold tracking-tight text-foreground shrink-0">"#
            ),
            "signed-out header brand should link to /: {anon_header}"
        );

        let admin = app.acting_as("usr_admin", "admin").await;
        let org_html = app
            .get_with_cookie("/organization", &admin)
            .await
            .assert_ok()
            .text();
        let org_header = org_html.split("</header>").next().expect("header markup");
        assert!(
            org_header.contains(
                r#"<a class="flex items-center gap-2.5 font-semibold tracking-tight text-foreground shrink-0" href="/dashboard">"#
            ) || org_header.contains(
                r#"<a href="/dashboard" class="flex items-center gap-2.5 font-semibold tracking-tight text-foreground shrink-0">"#
            ),
            "signed-in organization header brand should link to /dashboard: {org_header}"
        );
        assert!(
            !org_header.contains(r#"href="/""#),
            "signed-in organization header should not send users back to /: {org_header}"
        );

        let anon_footer = anon_html
            .split(r#"aria-label="Footer""#)
            .nth(1)
            .expect("anon footer nav");
        assert!(
            anon_footer.contains(">Home</a>"),
            "signed-out footer should include Home link: {anon_footer}"
        );
        assert!(
            !anon_footer.contains("Slabs v"),
            "signed-out footer should not show a hardcoded Slabs version: {anon_footer}"
        );

        let org_footer = org_html
            .split(r#"aria-label="Footer""#)
            .nth(1)
            .expect("signed-in footer nav");
        assert!(
            !org_footer.contains(">Home</a>"),
            "signed-in footer should omit Home link: {org_footer}"
        );
        assert!(
            !org_footer.contains("Slabs v"),
            "signed-in footer should not show a hardcoded Slabs version: {org_footer}"
        );
    }
}
