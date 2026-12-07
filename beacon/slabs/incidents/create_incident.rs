use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;
use std::collections::BTreeMap;

use crate::discovered_slabs::_layout::{
    load_brand_for_org, resolve_theme, shell_themed, Brand, ShellNav,
};
use crate::discovered_slabs::_limits::{
    INCIDENT_LIMIT_WINDOW_DAYS, MAX_INCIDENTS_PER_ORG, MAX_OPEN_INCIDENTS_PER_ORG,
};
use crate::discovered_slabs::_organizations::{
    load_principal_organization, webhook_scope_for_org, CurrentOrganization, STATUS_REALTIME_TOPIC,
    STATUS_SUMMARY_CACHE_KEY,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/incidents", handle)
        .name("incidents.create")
        .summary("Declare a new status incident, dispatch webhooks, and schedule escalation")
}

#[derive(Debug, Deserialize)]
struct CreateIncidentInput {
    title: String,
    severity: String,
    body_md: String,
    monitor_id: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct CreatedIncident {
    id: String,
    monitor_id: Option<String>,
    title: String,
    slug: String,
    severity: String,
    status: String,
    version: i64,
    created_at: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    SlabForm(input): SlabForm<CreateIncidentInput>,
) -> SlabResult<Response> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;
    let org = load_principal_organization(&ctx, &jar, &headers, &principal).await?;
    ctx.rate_limit
        .check_in("incident_create", &org.id, 10, 600)?;

    let title = input.title.trim().to_string();
    let severity = input.severity.trim().to_ascii_lowercase();
    let body_md = input.body_md.trim().to_string();
    let monitor_id = input
        .monitor_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let mut v = Validate::new();
    v.required("title", &title)
        .min_len("title", &title, 3)
        .max_len("title", &title, 200);
    v.one_of("severity", &severity, &["minor", "major", "critical"]);
    v.required("body_md", &body_md)
        .min_len("body_md", &body_md, 3)
        .max_len("body_md", &body_md, 10_000);

    if let Some(ref mid) = monitor_id {
        let exists: Option<(i64,)> =
            sqlx::query_as("SELECT 1 FROM monitors WHERE id = ? AND organization_id = ?")
                .bind(mid)
                .bind(&org.id)
                .fetch_optional(ctx.db.reader())
                .await?;
        if exists.is_none() {
            v.push("monitor_id", "selected monitor does not exist");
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
            &SubmittedIncidentFields {
                title: &title,
                severity: &severity,
                body_md: &body_md,
            },
        );
        return Ok(htmx::form_error_response(&headers, partial, full_page));
    }

    let inc_id = id::new("inc");
    let slug_val = slug::slugify(&title);
    let fp = fingerprint(&[
        "incident",
        monitor_id.as_deref().unwrap_or("global"),
        &slug_val,
    ]);
    let now = ctx.clock.now_rfc3339();

    let mut tx = ctx.db.begin().await?;
    let (open_count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM status_incidents WHERE organization_id = ? AND status != 'resolved'",
    )
    .bind(&org.id)
    .fetch_one(&mut *tx)
    .await?;
    if open_count >= MAX_OPEN_INCIDENTS_PER_ORG {
        return Err(SlabError::conflict(format!(
            "This organization already has {MAX_OPEN_INCIDENTS_PER_ORG} open incidents. Resolve an incident before declaring another."
        )));
    }
    let window_start = (ctx.clock.now() - chrono::Duration::days(INCIDENT_LIMIT_WINDOW_DAYS))
        .to_rfc3339_opts(chrono::SecondsFormat::Micros, true);
    let (recent_count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM status_incidents WHERE organization_id = ? AND created_at >= ?",
    )
    .bind(&org.id)
    .bind(&window_start)
    .fetch_one(&mut *tx)
    .await?;
    if recent_count >= MAX_INCIDENTS_PER_ORG {
        return Err(SlabError::conflict(format!(
            "This organization opened {MAX_INCIDENTS_PER_ORG} incidents in the last \
             {INCIDENT_LIMIT_WINDOW_DAYS} days, the most Beacon allows. Incidents stop counting \
             toward this limit {INCIDENT_LIMIT_WINDOW_DAYS} days after they open."
        )));
    }
    sqlx::query(
        "INSERT INTO status_incidents (id, monitor_id, organization_id, title, slug, severity, status, body_md, \
         fingerprint, version, created_by, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, 'investigating', ?, ?, 1, ?, ?, ?)",
    )
    .bind(&inc_id)
    .bind(&monitor_id)
    .bind(&org.id)
    .bind(&title)
    .bind(&slug_val)
    .bind(&severity)
    .bind(&body_md)
    .bind(&fp)
    .bind(&principal.user_id)
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&principal.user_id),
            "incident.created",
            "incident",
            &inc_id,
            &serde_json::json!({
                "title": title,
                "severity": severity,
                "monitor_id": monitor_id,
                "organization_id": org.id,
            }),
        )
        .await?;

    let _deliveries = ctx
        .webhooks
        .dispatch_in_tx(
            &mut tx,
            webhook_scope_for_org(&org.id),
            "incident.created",
            &serde_json::json!({
                "id": inc_id,
                "title": title,
                "severity": severity,
            }),
        )
        .await?;

    let _job_id = ctx
        .jobs
        .enqueue_with_options_in_tx(
            &mut tx,
            "escalate_incident",
            "alerts",
            serde_json::json!({ "incident_id": inc_id }),
            3,
            900,
        )
        .await?;

    tx.commit().await?;

    let scoped = ctx.scoped(&org.id);
    if let Err(err) = scoped.cache.delete(STATUS_SUMMARY_CACHE_KEY).await {
        tracing::warn!(
            error = %err,
            incident_id = %inc_id,
            "failed to invalidate status summary cache"
        );
    }

    let event_payload = serde_json::json!({
        "kind": "incident",
        "incident_id": inc_id,
        "title": title,
        "severity": severity,
        "status": "investigating",
        "checked_at": now,
    })
    .to_string();
    let _subscribers =
        scoped
            .realtime
            .publish_text(STATUS_REALTIME_TOPIC, "status_update", event_payload);

    if principal.auth_kind == "bearer" || wants_json(&headers) {
        let created = CreatedIncident {
            id: inc_id,
            monitor_id,
            title,
            slug: slug_val,
            severity,
            status: "investigating".to_string(),
            version: 1,
            created_at: now,
        };
        return Ok((StatusCode::CREATED, Json(created)).into_response());
    }

    Ok(htmx::flash_redirect(
        &ctx.auth,
        jar,
        &crate::routes::incidents::show_incident(&inc_id),
        &Flash::success("Incident declared."),
    ))
}

fn render_error_partial(errors: &BTreeMap<String, Vec<String>>) -> Markup {
    maud! {
        div class="space-y-2" {
            (error_summary(errors))
            (field_error(errors, "title"))
            (field_error(errors, "severity"))
            (field_error(errors, "body_md"))
            (field_error(errors, "monitor_id"))
        }
    }
}

struct SubmittedIncidentFields<'a> {
    title: &'a str,
    severity: &'a str,
    body_md: &'a str,
}

fn render_error_page(
    ctx: &AppCtx,
    brand: &Brand,
    session: Option<&Session>,
    org: Option<&CurrentOrganization>,
    theme: Theme,
    errors: &BTreeMap<String, Vec<String>>,
    fields: &SubmittedIncidentFields<'_>,
) -> Markup {
    let body = maud! {
        section class="card max-w-2xl" {
            header {
                h1 class="text-xl font-semibold tracking-[-0.025em]" { "Declare incident" }
                p { "Fix the highlighted fields and resubmit." }
            }
            section class="space-y-4" {
                (error_summary(errors))
                form method="post" action=(crate::routes::incidents::create_incident()) class="space-y-4" {
                    div class="space-y-1.5" {
                        label for="title" class="label" { "Title" }
                        input id="title" name="title" type="text" required value=(fields.title) class="input w-full";
                        (field_error(errors, "title"))
                    }
                    div class="space-y-1.5" {
                        label for="severity" class="label" { "Severity" }
                        select id="severity" name="severity" class="select w-full" {
                            option value="minor" selected[fields.severity == "minor"] { "Minor" }
                            option value="major" selected[fields.severity == "major"] { "Major" }
                            option value="critical" selected[fields.severity == "critical"] { "Critical" }
                        }
                        (field_error(errors, "severity"))
                    }
                    div class="space-y-1.5" {
                        label for="body_md" class="label" { "Initial update in Markdown" }
                        textarea id="body_md" name="body_md" rows="4" required class="textarea w-full" { (fields.body_md) }
                        (field_error(errors, "body_md"))
                    }
                    div class="flex items-center justify-between pt-2" {
                        a href=(crate::routes::incidents::list_incidents()) class="btn-outline btn-sm" { "Back to incidents" }
                        button type="submit" class="btn" { "Declare incident" }
                    }
                }
            }
        }
    };

    shell_themed(
        ctx,
        brand,
        &ShellNav::new(session, org, crate::routes::incidents::list_incidents()),
        theme,
        "Declare incident",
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
    async fn creates_incident_dispatches_webhook_and_enqueues_delayed_escalation() {
        let app = crate::test_app().await;
        let write_token = crate::org_bearer(&app, "usr_1", "org_beacon", "write").await;

        app.ctx
            .webhooks
            .register(
                "global",
                "Pager Webhook",
                "https://hooks.example.com/beacon",
                &["incident.created".to_string()],
            )
            .await
            .unwrap();

        let req = Request::builder()
            .method(Method::POST)
            .uri("/incidents")
            .header(header::AUTHORIZATION, format!("Bearer {write_token}"))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(
                "title=Database+Failover&severity=critical&body_md=Investigating+primary+failover",
            ))
            .unwrap();
        let resp = app.request(req).await;
        resp.assert_created();
        let created: CreatedIncident = resp.json();
        assert_eq!(created.severity, "critical");
        assert_eq!(created.status, "investigating");
        assert_eq!(created.version, 1);

        let (delivery_count,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM slabs_webhook_deliveries WHERE action = 'incident.created'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(delivery_count, 1);

        let jobs = app.enqueued_jobs().await;
        assert!(jobs
            .iter()
            .any(|j| j.job_name == "escalate_incident" && j.queue == "alerts"));

        let audits = app.audit_entries(10).await;
        assert!(audits
            .iter()
            .any(|a| a.action == "incident.created" && a.target_id == created.id));
    }

    #[tokio::test]
    async fn invalid_severity_returns_422_and_read_only_bearer_returns_403() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;

        app.post_form_with_cookie(
            "/incidents",
            &cookie,
            "title=Bad+Severity&severity=catastrophic&body_md=Something+broke",
        )
        .await
        .assert_unprocessable()
        .assert_contains("data-form-errors");

        let read_token = crate::org_bearer(&app, "usr_1", "org_beacon", "read").await;
        let req = Request::builder()
            .method(Method::POST)
            .uri("/incidents")
            .header(header::AUTHORIZATION, format!("Bearer {read_token}"))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(
                "title=Valid+Title&severity=minor&body_md=Valid+body+text",
            ))
            .unwrap();
        app.request(req).await.assert_forbidden();
    }

    #[tokio::test]
    async fn enforces_open_incident_cap_per_organization() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        for idx in 0..MAX_OPEN_INCIDENTS_PER_ORG {
            let inc_id = id::new("inc");
            sqlx::query(
                "INSERT INTO status_incidents (id, organization_id, title, slug, severity, status, \
                 body_md, fingerprint, version, created_by, created_at, updated_at) \
                 VALUES (?, 'org_beacon', ?, ?, 'minor', 'investigating', 'Body', ?, 1, 'usr_1', ?, ?)",
            )
            .bind(&inc_id)
            .bind(format!("Open {idx}"))
            .bind(format!("open-{idx}"))
            .bind(format!("fp_open_{idx}"))
            .bind(&now)
            .bind(&now)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        }

        let cookie = app.acting_as("usr_1", "member").await;
        let res = app
            .post_form_with_cookie(
                "/incidents",
                &cookie,
                "title=One+Too+Many&severity=minor&body_md=Exceeds+open+incident+cap",
            )
            .await;
        res.assert_status(StatusCode::CONFLICT);
    }

    async fn insert_resolved_incidents(app: &slabs::test::TestApp, count: i64, created_at: &str) {
        let mut tx = app.ctx.db.begin().await.unwrap();
        for idx in 0..count {
            sqlx::query(
                "INSERT INTO status_incidents (id, organization_id, title, slug, severity, status, \
                 body_md, fingerprint, version, created_by, created_at, updated_at) \
                 VALUES (?, 'org_beacon', ?, ?, 'minor', 'resolved', 'Body', ?, 1, 'usr_1', ?, ?)",
            )
            .bind(id::new("inc"))
            .bind(format!("Past {idx}"))
            .bind(format!("past-{idx}"))
            .bind(id::new("fp"))
            .bind(created_at)
            .bind(created_at)
            .execute(&mut *tx)
            .await
            .unwrap();
        }
        tx.commit().await.unwrap();
    }

    #[tokio::test]
    async fn incident_limit_counts_only_the_last_thirty_days() {
        let app = crate::test_app().await;
        let old = (app.ctx.clock.now() - chrono::Duration::days(INCIDENT_LIMIT_WINDOW_DAYS + 1))
            .to_rfc3339_opts(chrono::SecondsFormat::Micros, true);
        insert_resolved_incidents(&app, MAX_INCIDENTS_PER_ORG, &old).await;

        let cookie = app.acting_as("usr_1", "member").await;
        app.post_plain_form_with_cookie(
            "/incidents",
            &cookie,
            "title=After+A+Busy+Month&severity=minor&body_md=Old+incidents+no+longer+count",
        )
        .await
        .assert_status(StatusCode::SEE_OTHER);

        let now = app.ctx.clock.now_rfc3339();
        insert_resolved_incidents(&app, MAX_INCIDENTS_PER_ORG - 1, &now).await;
        app.post_plain_form_with_cookie(
            "/incidents",
            &cookie,
            "title=One+Past+The+Limit&severity=minor&body_md=Too+many+recent+incidents",
        )
        .await
        .assert_status(StatusCode::CONFLICT)
        .assert_contains("in the last 30 days");
    }
}
