//! Shared incident-update write path used by `post_update` and `signed_update_post`.

use axum::http::HeaderMap;
use serde_json::json;
use slabs::prelude::*;
use std::time::Duration;

use crate::discovered_slabs::_incident_state::{
    apply, IncidentCommand, IncidentSideEffect, IncidentSnapshot, IncidentStatus, ResolvedAtOp,
};
use crate::discovered_slabs::_limits::{format_downtime_duration, STATUS_SUMMARY_CACHE_KEY};

#[derive(sqlx::FromRow)]
struct IncidentMetaRow {
    title: String,
    status: String,
    acknowledged_at: Option<String>,
    resolved_at: Option<String>,
    created_at: String,
}

pub async fn append_incident_update(
    ctx: &AppCtx,
    incident_id: &str,
    next_status: IncidentStatus,
    body_md: &str,
    author_name: &str,
    user_id: Option<&str>,
    headers: Option<&HeaderMap>,
) -> SlabResult<()> {
    let now = ctx.clock.now_rfc3339();
    let upd_id = id::new("upd");

    let mut tx = ctx.db.begin().await?;
    // slabs:allow-unscoped: single-tenant flat team where all teammates share access to incidents
    let row: Option<IncidentMetaRow> = sqlx::query_as(
        "SELECT title, status, acknowledged_at, resolved_at, created_at \
         FROM status_incidents \
         WHERE id = ?",
    )
    .bind(incident_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(IncidentMetaRow {
        title,
        status: current_status_raw,
        acknowledged_at: ack_at,
        resolved_at: res_at,
        created_at,
    }) = row
    else {
        return Err(SlabError::not_found("Incident not found."));
    };

    let current_status = IncidentStatus::parse(&current_status_raw).unwrap_or(IncidentStatus::Down);
    let transition = apply(
        IncidentSnapshot {
            status: current_status,
            acknowledged: ack_at.is_some(),
            resolved_at_set: res_at.is_some(),
        },
        IncidentCommand::PostUpdate { next_status },
    );

    let next_resolved_at = match transition.resolved_at_op {
        ResolvedAtOp::Keep => res_at,
        ResolvedAtOp::SetNow => Some(now.clone()),
        ResolvedAtOp::Clear => None,
    };

    sqlx::query(
        "UPDATE status_incidents \
         SET status = ?, body_md = ?, resolved_at = ?, updated_at = ? \
         WHERE id = ?",
    )
    .bind(transition.next.status.as_str())
    .bind(body_md)
    .bind(&next_resolved_at)
    .bind(&now)
    .bind(incident_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO incident_updates \
         (id, incident_id, status, body_md, author_name, created_by, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&upd_id)
    .bind(incident_id)
    .bind(transition.next.status.as_str())
    .bind(body_md)
    .bind(author_name)
    .bind(user_id)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    let webhook_event = match transition.side_effect {
        Some(IncidentSideEffect::DispatchResolvedWebhook) => Some("incident.resolved"),
        Some(IncidentSideEffect::DispatchUpdatedWebhook) => Some("incident.updated"),
        None => None,
    };
    if let Some(event) = webhook_event {
        ctx.webhooks
            .dispatch_in_tx(
                &mut tx,
                crate::discovered_slabs::_webhooks::WEBHOOK_SCOPE,
                event,
                &json!({
                    "incident_id": incident_id,
                    "title": title,
                    "status": transition.next.status.as_str(),
                    "update": body_md,
                }),
            )
            .await?;
    }

    if transition.side_effect == Some(IncidentSideEffect::DispatchResolvedWebhook) {
        let downtime = format_downtime_duration(&created_at, &now);
        let headline = match downtime.as_deref() {
            Some(dur) => format!("{title} resolved after {dur}"),
            None => format!("{title} resolved"),
        };
        let view_url = ctx.public_url(
            headers,
            &crate::routes::incidents::show_incident(incident_id),
        );
        let base_url = ctx.public_base_url(headers);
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
                        "subject": format!("[Resolved] {headline}"),
                        "headline": headline,
                        "body": body_md,
                        "cta_label": "View incident",
                        "cta_url": view_url,
                        "footer_link_label": "Unsubscribe",
                        "footer_link_url": unsub_url,
                    }),
                )
                .await?;
        }
    }

    ctx.audit
        .record_in_tx(
            &mut tx,
            user_id,
            "incident.updated",
            "incident",
            incident_id,
            &json!({ "status": transition.next.status.as_str(), "update_id": upd_id }),
        )
        .await?;
    tx.commit().await?;
    ctx.cache.delete(STATUS_SUMMARY_CACHE_KEY).await?;

    Ok(())
}
