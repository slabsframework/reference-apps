use axum::{extract::State, http::HeaderMap, response::Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;
use std::time::Duration;

use crate::discovered_slabs::_incident_state::IncidentStatus;
use crate::discovered_slabs::_limits::{signed_incident_respond_url, STATUS_SUMMARY_CACHE_KEY};

pub fn slab() -> SlabDef {
    SlabDef::post("/incidents", handle)
        .name("incidents.create")
        .summary("Post a new incident with its opening timeline update")
}

#[derive(Debug, Deserialize)]
struct CreateIncidentInput {
    #[serde(default)]
    title: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    monitor_id: String,
    #[serde(default)]
    body_md: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<CreateIncidentInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    ctx.rate_limit
        .check_in("incident_create", &session.user_id, 15, 300)?;

    let title = input.title.trim();
    let body_md = input.body_md.trim();
    let status = match IncidentStatus::parse(input.status.trim()) {
        Some(IncidentStatus::Degraded) => IncidentStatus::Degraded,
        _ => IncidentStatus::Down,
    };

    let mut v = Validate::new();
    v.min_len("title", title, 2)
        .max_len("title", title, 160)
        .min_len("body_md", body_md, 2)
        .max_len("body_md", body_md, 4_000);
    if let Err(err) = v.finish() {
        if htmx::wants_html(&headers) {
            return Ok(htmx::flash_redirect(
                &ctx.auth,
                &headers,
                jar,
                crate::routes::incidents::list_incidents(),
                &Flash::error("Enter a title and update message for the incident."),
            ));
        }
        return Err(err);
    }

    let monitor_id = {
        let trimmed = input.monitor_id.trim();
        if trimmed.is_empty() {
            None
        } else {
            let found: Option<(String,)> = sqlx::query_as("SELECT id FROM monitors WHERE id = ?")
                .bind(trimmed)
                .fetch_optional(ctx.db.reader())
                .await?;
            found.map(|(id,)| id)
        }
    };

    let author_name: String = sqlx::query_as::<_, (String,)>("SELECT name FROM users WHERE id = ?")
        .bind(&session.user_id)
        .fetch_optional(ctx.db.reader())
        .await?
        .map_or_else(|| "Team".to_string(), |(n,)| n);

    let inc_id = id::new("inc");
    let upd_id = id::new("upd");
    let slug = format!(
        "{}-{}",
        crate::discovered_slabs::_limits::slugify(title),
        &inc_id[4..10]
    );
    let now = ctx.clock.now_rfc3339();
    let fp = fingerprint(&["incident", &inc_id]);
    let severity = if status == IncidentStatus::Degraded {
        "minor"
    } else {
        "major"
    };

    let mut tx = ctx.db.begin().await?;
    sqlx::query(
        "INSERT INTO status_incidents \
         (id, monitor_id, title, slug, severity, status, body_md, fingerprint, version, created_by, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?, ?)",
    )
    .bind(&inc_id)
    .bind(&monitor_id)
    .bind(title)
    .bind(&slug)
    .bind(severity)
    .bind(status.as_str())
    .bind(body_md)
    .bind(&fp)
    .bind(&session.user_id)
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO incident_updates \
         (id, incident_id, status, body_md, author_name, created_by, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&upd_id)
    .bind(&inc_id)
    .bind(status.as_str())
    .bind(body_md)
    .bind(&author_name)
    .bind(&session.user_id)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    ctx.webhooks
        .dispatch_in_tx(
            &mut tx,
            crate::discovered_slabs::_webhooks::WEBHOOK_SCOPE,
            "incident.created",
            &json!({
                "incident_id": inc_id,
                "monitor_id": monitor_id,
                "title": title,
                "status": status.as_str(),
            }),
        )
        .await?;

    let view_url = ctx.public_url(
        Some(&headers),
        &crate::routes::incidents::show_incident(&inc_id),
    );
    let respond_url = signed_incident_respond_url(&ctx, &inc_id)?;
    let base_url = ctx.public_base_url(Some(&headers));

    let subscribers: Vec<(String, String)> =
        sqlx::query_as("SELECT id, email FROM subscribers WHERE confirmed = 1")
            .fetch_all(&mut *tx)
            .await?;
    for (sub_id, email) in subscribers {
        let unsub_url = ctx.auth.sign_absolute_url(
            &base_url,
            &format!(
                "{}?id={}",
                crate::routes::subscribers::unsubscribe(),
                sub_id
            ),
            Duration::from_secs(30 * 24 * 3600),
        )?;
        ctx.jobs
            .enqueue_in_tx(
                &mut tx,
                "send_alert_email",
                json!({
                    "to": email,
                    "subject": format!("[{}] {title}", status.label()),
                    "headline": title,
                    "body": body_md,
                    "cta_label": "View incident",
                    "cta_url": view_url,
                    "footer_link_label": "Unsubscribe",
                    "footer_link_url": unsub_url,
                }),
            )
            .await?;
    }

    // slabs:allow-scan: single-tenant team table holds only a handful of teammates
    let other_teammates: Vec<(String,)> = sqlx::query_as("SELECT email FROM users WHERE id != ?")
        .bind(&session.user_id)
        .fetch_all(&mut *tx)
        .await?;
    for (email,) in other_teammates {
        ctx.jobs
            .enqueue_in_tx(
                &mut tx,
                "send_alert_email",
                json!({
                    "to": email,
                    "subject": format!("[{}] {title}", status.label()),
                    "headline": title,
                    "body": format!("{author_name} posted: {body_md}"),
                    "cta_label": "Post status update",
                    "cta_url": respond_url,
                    "footer_link_label": "View incident",
                    "footer_link_url": view_url,
                }),
            )
            .await?;
    }

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "incident.created",
            "incident",
            &inc_id,
            &json!({ "title": title, "status": status.as_str() }),
        )
        .await?;
    tx.commit().await?;
    ctx.cache.delete(STATUS_SUMMARY_CACHE_KEY).await?;

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        &crate::routes::incidents::show_incident(&inc_id),
        &Flash::success("Incident posted."),
    ))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn creates_incident_and_initial_timeline_entry() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;

        let res = app
            .post_plain_form_with_cookie(
                "/incidents",
                &cookie,
                "title=Checkout+timeouts&status=degraded&body_md=Investigating+slow+database+queries.",
            )
            .await;
        assert_eq!(res.status, axum::http::StatusCode::SEE_OTHER);

        let (status,): (String,) =
            sqlx::query_as("SELECT status FROM status_incidents WHERE title = 'Checkout timeouts'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(status, "degraded");

        let (update_count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM incident_updates")
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(update_count, 1);
    }
}
