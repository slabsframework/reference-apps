use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;
use std::collections::BTreeMap;

use super::_helpers::parse_monitor_auth_header;
use crate::discovered_slabs::_layout::{
    flash_redirect_for, load_brand_for_org, resolve_theme, set_one_time_heartbeat_secret,
    shell_themed, Brand, ShellNav,
};
use crate::discovered_slabs::_limits::max_monitors_global;
use crate::discovered_slabs::_organizations::{
    load_principal_organization, CurrentOrganization, MAX_MONITORS, STATUS_SUMMARY_CACHE_KEY,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/monitors", handle)
        .name("monitors.create")
        .summary("Create a new HTTP monitor with SSRF validation and encrypted secrets")
}

#[derive(Debug, Deserialize)]
struct CreateMonitorInput {
    name: String,
    url: String,
    method: Option<String>,
    expected_status: Option<i64>,
    interval_secs: Option<i64>,
    auth_header: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct CreatedMonitor {
    id: String,
    name: String,
    slug: String,
    url: String,
    method: String,
    expected_status: i64,
    interval_secs: i64,
    position: f64,
    status: String,
    heartbeat_secret: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    SlabForm(input): SlabForm<CreateMonitorInput>,
) -> SlabResult<Response> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;
    let org = load_principal_organization(&ctx, &jar, &headers, &principal).await?;
    if org.role != "admin" {
        return Err(SlabError::forbidden(
            "Only an organization admin can add a monitor.",
        ));
    }
    ctx.rate_limit
        .check_in("monitor_create", &org.id, 15, 600)?;

    let name = input.name.trim().to_string();
    let url_raw = input.url.trim().to_string();
    let method = input
        .method
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| "GET".to_string(), str::to_ascii_uppercase);
    let expected_status = input.expected_status.unwrap_or(200);
    let interval_secs = input.interval_secs.unwrap_or(60);
    let auth_header = input
        .auth_header
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut v = Validate::new();
    v.required("name", &name)
        .min_len("name", &name, 2)
        .max_len("name", &name, 100);
    v.required("url", &url_raw).max_len("url", &url_raw, 2048);
    v.one_of("method", &method, &["GET", "HEAD"]);
    v.check(
        "expected_status",
        (100..=599).contains(&expected_status),
        "must be between 100 and 599",
    );
    v.check(
        "interval_secs",
        (60..=86_400).contains(&interval_secs),
        "must be between 60 and 86400 seconds",
    );
    if let Some(raw_auth) = auth_header {
        if let Err(err) = parse_monitor_auth_header(raw_auth) {
            v.push("auth_header", err.to_string());
        }
    }

    let safe_url = match ctx.webhooks.validate_url(&url_raw) {
        Ok(canonical) => canonical,
        Err(err) => {
            v.push("url", err.to_string());
            String::new()
        }
    };

    if v.is_empty() {
        let (monitor_count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM monitors WHERE organization_id = ?")
                .bind(&org.id)
                .fetch_one(ctx.db.reader())
                .await?;
        if monitor_count >= MAX_MONITORS {
            v.push("name", "This organization already has 10 monitors.");
        } else {
            let (global_enabled,): (i64,) =
                sqlx::query_as("SELECT COUNT(*) FROM monitors WHERE enabled = 1")
                    .fetch_one(ctx.db.reader())
                    .await?;
            if global_enabled >= max_monitors_global() {
                v.push(
                    "name",
                    "Beacon Probes has reached its active monitor limit right now. Try again later.",
                );
            }
        }
    }

    if !v.is_empty() {
        if principal.auth_kind == "bearer" || wants_json(&headers) {
            return Err(SlabError::ValidationErrors(v.errors().clone()));
        }
        let session = ctx.auth.optional_session(&jar).await?;
        let theme = resolve_theme(&ctx, &jar);
        let brand = load_brand_for_org(&ctx, &org).await;
        let partial = render_error_partial(v.errors());
        let full_page = render_error_page(
            &ctx,
            &brand,
            session.as_ref(),
            Some(&org),
            theme,
            v.errors(),
            &SubmittedFields {
                name: &name,
                url: &url_raw,
                method: &method,
                expected_status,
                interval_secs,
            },
        );
        return Ok(htmx::form_error_retarget(
            &headers,
            "#monitor-form-errors",
            partial,
            full_page,
        ));
    }

    let auth_header_enc = match auth_header {
        Some(val) => Some(ctx.auth.encrypt_str("monitor_auth", val)?),
        None => None,
    };
    let hb_secret = format!("hbsec_{}", id::new("hb"));
    let heartbeat_secret_enc = ctx.auth.encrypt_str("heartbeat_secret", &hb_secret)?;

    let (max_pos,): (Option<f64>,) =
        sqlx::query_as("SELECT MAX(position) FROM monitors WHERE organization_id = ?")
            .bind(&org.id)
            .fetch_one(ctx.db.reader())
            .await?;
    let pos = position::between(max_pos, None);

    let monitor_id = id::new("mon");
    let base_slug = slug::slugify(&name);
    let slug_taken: Option<(i64,)> = sqlx::query_as("SELECT 1 FROM monitors WHERE slug = ?")
        .bind(&base_slug)
        .fetch_optional(ctx.db.reader())
        .await?;
    let final_slug = if slug_taken.is_some() || base_slug == "-" {
        let suffix: String = monitor_id.chars().rev().take(6).collect();
        format!("{base_slug}-{suffix}")
    } else {
        base_slug
    };

    let now = ctx.clock.now_rfc3339();
    let mut tx = ctx.db.begin().await?;
    let (monitor_count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM monitors WHERE organization_id = ?")
            .bind(&org.id)
            .fetch_one(&mut *tx)
            .await?;
    if monitor_count >= MAX_MONITORS {
        return Err(SlabError::conflict(
            "This organization already has 10 monitors.",
        ));
    }
    let (global_enabled,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM monitors WHERE enabled = 1")
            .fetch_one(&mut *tx)
            .await?;
    if global_enabled >= max_monitors_global() {
        return Err(SlabError::too_many_requests(
            300,
            "Beacon Probes has reached its active monitor limit right now. Try again later.",
        ));
    }
    sqlx::query(
        "INSERT INTO monitors (id, name, slug, url, method, expected_status, interval_secs, \
         auth_header_enc, heartbeat_secret_enc, position, status, consecutive_failures, enabled, \
         organization_id, created_by, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending', 0, 1, ?, ?, ?, ?)",
    )
    .bind(&monitor_id)
    .bind(&name)
    .bind(&final_slug)
    .bind(&safe_url)
    .bind(&method)
    .bind(expected_status)
    .bind(interval_secs)
    .bind(&auth_header_enc)
    .bind(&heartbeat_secret_enc)
    .bind(pos)
    .bind(&org.id)
    .bind(&principal.user_id)
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&principal.user_id),
            "monitor.created",
            "monitor",
            &monitor_id,
            &serde_json::json!({ "name": name, "url": safe_url }),
        )
        .await?;

    ctx.jobs
        .enqueue_with_options_in_tx(
            &mut tx,
            "check_monitors",
            "checks",
            serde_json::json!({ "monitor_id": monitor_id }),
            3,
            0,
        )
        .await?;

    tx.commit().await?;
    ctx.scoped(&org.id)
        .cache
        .delete(STATUS_SUMMARY_CACHE_KEY)
        .await?;

    if principal.auth_kind == "bearer" || wants_json(&headers) {
        let created = CreatedMonitor {
            id: monitor_id,
            name,
            slug: final_slug,
            url: safe_url,
            method,
            expected_status,
            interval_secs,
            position: pos,
            status: "pending".to_string(),
            heartbeat_secret: hb_secret,
        };
        return Ok((StatusCode::CREATED, Json(created)).into_response());
    }

    let jar = set_one_time_heartbeat_secret(&ctx, jar, &monitor_id, &hb_secret);
    Ok(flash_redirect_for(
        &ctx,
        &headers,
        jar,
        &crate::routes::monitors::show_monitor(&monitor_id),
        &Flash::success("Monitor created."),
    ))
}

fn render_error_partial(errors: &BTreeMap<String, Vec<String>>) -> Markup {
    maud! {
        div class="space-y-2" {
            (error_summary(errors))
            (field_error(errors, "name"))
            (field_error(errors, "url"))
            (field_error(errors, "method"))
            (field_error(errors, "expected_status"))
            (field_error(errors, "interval_secs"))
            (field_error(errors, "auth_header"))
        }
    }
}

struct SubmittedFields<'a> {
    name: &'a str,
    url: &'a str,
    method: &'a str,
    expected_status: i64,
    interval_secs: i64,
}

fn render_error_page(
    ctx: &AppCtx,
    brand: &Brand,
    session: Option<&Session>,
    org: Option<&CurrentOrganization>,
    theme: Theme,
    errors: &BTreeMap<String, Vec<String>>,
    fields: &SubmittedFields<'_>,
) -> Markup {
    let body = maud! {
        section class="card max-w-2xl" {
            header {
                h1 class="text-xl font-semibold tracking-[-0.025em]" { "Add monitor" }
                p { "Fix the highlighted fields and try again." }
            }
            section class="space-y-4" {
                div id="monitor-form-errors" {
                    (error_summary(errors))
                }
                form method="post" action=(crate::routes::monitors::create_monitor()) class="space-y-4" {
                    div class="space-y-1.5" {
                        label for="name" class="label" { "Name" }
                        input id="name" name="name" type="text" required value=(fields.name) class="input w-full";
                        (field_error(errors, "name"))
                    }
                    div class="space-y-1.5" {
                        label for="url" class="label" { "URL" }
                        input id="url" name="url" type="url" spellcheck="false" required value=(fields.url) class="input w-full";
                        (field_error(errors, "url"))
                    }
                    div class="grid grid-cols-1 sm:grid-cols-3 gap-4" {
                        div class="space-y-1.5" {
                            label for="method" class="label" { "Method" }
                            select id="method" name="method" class="select w-full" {
                                option value="GET" selected[fields.method == "GET"] { "GET" }
                                option value="HEAD" selected[fields.method == "HEAD"] { "HEAD" }
                            }
                            (field_error(errors, "method"))
                        }
                        div class="space-y-1.5" {
                            label for="expected_status" class="label" { "Expected HTTP status" }
                            input id="expected_status" name="expected_status" type="number" inputmode="numeric" value=(fields.expected_status) class="input w-full";
                            (field_error(errors, "expected_status"))
                        }
                        div class="space-y-1.5" {
                            label for="interval_secs" class="label" { "Check interval in seconds" }
                            input id="interval_secs" name="interval_secs" type="number" inputmode="numeric" value=(fields.interval_secs) class="input w-full";
                            (field_error(errors, "interval_secs"))
                        }
                    }
                    div class="flex items-center justify-between pt-2" {
                        a href=(crate::routes::monitors::list_monitors()) class="btn-outline btn-sm" { "Back to monitors" }
                        button type="submit" class="btn" { "Create monitor" }
                    }
                }
            }
        }
    };

    shell_themed(
        ctx,
        brand,
        &ShellNav::new(session, org, crate::routes::monitors::list_monitors()),
        theme,
        "Add monitor",
        None,
        body,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        http::{header, Method, Request},
    };

    #[tokio::test]
    async fn read_only_bearer_token_is_forbidden() {
        let app = crate::test_app().await;
        let read_token = crate::org_bearer(&app, "usr_1", "org_beacon", "read").await;
        let req = Request::builder()
            .method(Method::POST)
            .uri("/monitors")
            .header(header::AUTHORIZATION, format!("Bearer {read_token}"))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from("name=API&url=https://example.com/health"))
            .unwrap();
        app.request(req).await.assert_forbidden();
    }

    #[tokio::test]
    async fn write_bearer_creates_monitor_encrypts_secret_enqueues_job_and_audits() {
        let app = crate::test_app().await;
        let write_token = crate::org_bearer(&app, "usr_admin", "org_beacon", "write").await;
        let plaintext_auth = "Bearer super-secret-upstream-token";

        let req = Request::builder()
            .method(Method::POST)
            .uri("/monitors")
            .header(header::AUTHORIZATION, format!("Bearer {write_token}"))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(
                "name=Public+API&url=https%3A%2F%2Fexample.com%2Fhealth&method=HEAD&auth_header=Bearer+super-secret-upstream-token",
            ))
            .unwrap();
        let resp = app.request(req).await;
        resp.assert_created();
        let created: CreatedMonitor = resp.json();
        assert_eq!(created.name, "Public API");
        assert_eq!(created.method, "HEAD");
        assert!(created.heartbeat_secret.starts_with("hbsec_"));

        let (auth_enc, hb_enc): (Option<String>, Option<String>) = sqlx::query_as(
            "SELECT auth_header_enc, heartbeat_secret_enc FROM monitors WHERE id = ?",
        )
        .bind(&created.id)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();

        let enc_auth = auth_enc.expect("auth_header_enc should be stored");
        assert!(enc_auth.starts_with("v1."));
        assert!(!enc_auth.contains(plaintext_auth));
        assert_eq!(
            app.ctx.auth.decrypt_str("monitor_auth", &enc_auth).unwrap(),
            plaintext_auth
        );

        let enc_hb = hb_enc.expect("heartbeat_secret_enc should be stored");
        assert!(enc_hb.starts_with("v1."));
        assert!(!enc_hb.contains(&created.heartbeat_secret));

        let jobs = app.enqueued_jobs().await;
        assert!(jobs
            .iter()
            .any(|j| j.job_name == "check_monitors" && j.queue == "checks"));

        let audits = app.audit_entries(10).await;
        assert!(audits
            .iter()
            .any(|a| a.action == "monitor.created" && a.target_id == created.id));
    }

    #[tokio::test]
    async fn private_url_returns_422_with_htmx_retarget_and_plain_full_page() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_admin", "admin").await;

        let htmx_resp = app
            .post_form_with_cookie(
                "/monitors",
                &cookie,
                "name=Internal&url=http%3A%2F%2F127.0.0.1%3A8080%2Fsecret",
            )
            .await;
        htmx_resp
            .assert_unprocessable()
            .assert_header("hx-retarget", "#monitor-form-errors")
            .assert_contains("data-form-errors");

        let plain_resp = app
            .post_plain_form_with_cookie(
                "/monitors",
                &cookie,
                "name=Internal&url=http%3A%2F%2F127.0.0.1%3A8080%2Fsecret",
            )
            .await;
        plain_resp
            .assert_unprocessable()
            .assert_contains("<!DOCTYPE html>")
            .assert_contains("data-form-errors");
    }

    #[tokio::test]
    async fn browser_create_sets_persistent_one_time_heartbeat_secret_cookie_cleared_on_view() {
        let app = crate::test_app().await;
        let session_cookie = app.acting_as("usr_admin", "admin").await;
        let (cookie_name, cookie_value) =
            session_cookie.split_once('=').expect("session cookie pair");
        let mut client = app.client().with_cookie(cookie_name, cookie_value);

        let resp = client
            .post_plain_form(
                "/monitors",
                "name=Heartbeat+Svc&url=https%3A%2F%2Fexample.com%2Fhb",
            )
            .await;
        assert_eq!(resp.status, StatusCode::SEE_OTHER);
        let location = resp
            .headers
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .expect("redirect location")
            .to_string();
        assert!(location.starts_with("/monitors/mon_"));
        assert!(client.cookie("beacon_hb_secret").is_some());

        let first_view = client.get(&location).await;
        first_view
            .assert_ok()
            .assert_contains("one-time-heartbeat-secret")
            .assert_contains("hbsec_")
            .assert_contains("data-copy-text=");
        assert!(
            client.cookie("beacon_hb_secret").is_none(),
            "viewing the monitor should clear the one-time heartbeat secret cookie"
        );

        // Visiting again with the same stateful client must not expose any secret.
        let second_view = client.get(&location).await;
        second_view.assert_ok();
        assert!(!second_view.text().contains("one-time-heartbeat-secret"));
    }

    #[tokio::test]
    async fn member_cannot_create_a_monitor_and_the_tenth_is_the_limit() {
        let app = crate::test_app().await;
        let member = app.acting_as("usr_1", "member").await;
        app.post_form_with_cookie(
            "/monitors",
            &member,
            "name=API&url=https%3A%2F%2Fexample.com%2Fhealth",
        )
        .await
        .assert_forbidden();

        let now = app.ctx.clock.now_rfc3339();
        for n in 0..10 {
            let id = id::new("mon");
            sqlx::query(
                "INSERT INTO monitors (id, name, slug, url, method, expected_status, interval_secs, \
                 position, status, consecutive_failures, enabled, created_by, created_at, updated_at) \
                 VALUES (?, ?, ?, 'https://example.com', 'GET', 200, 60, ?, 'up', 0, 1, 'usr_1', ?, ?)",
            )
            .bind(&id)
            .bind(format!("Monitor {n}"))
            .bind(format!("monitor-{n}"))
            .bind(n as f64)
            .bind(&now)
            .bind(&now)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        }

        let admin = app.acting_as("usr_admin", "admin").await;
        app.post_form_with_cookie(
            "/monitors",
            &admin,
            "name=Eleventh&url=https%3A%2F%2Fexample.com%2Fhealth",
        )
        .await
        .assert_unprocessable()
        .assert_contains("This organization already has 10 monitors.");
    }

    #[tokio::test]
    async fn rejects_sub_minute_interval_and_disallowed_auth_header_names() {
        let app = crate::test_app().await;
        let write_token = crate::org_bearer(&app, "usr_admin", "org_beacon", "write").await;

        let short_interval = Request::builder()
            .method(Method::POST)
            .uri("/monitors")
            .header(header::AUTHORIZATION, format!("Bearer {write_token}"))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(
                "name=Fast+API&url=https%3A%2F%2Fexample.com%2Fhealth&interval_secs=15",
            ))
            .unwrap();
        app.request(short_interval).await.assert_unprocessable();

        let bad_header = Request::builder()
            .method(Method::POST)
            .uri("/monitors")
            .header(header::AUTHORIZATION, format!("Bearer {write_token}"))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(
                "name=Spoof+API&url=https%3A%2F%2Fexample.com%2Fhealth&auth_header=Host%3A+evil.example",
            ))
            .unwrap();
        app.request(bad_header).await.assert_unprocessable();
    }
}
