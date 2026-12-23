//! Shared incident-update write path used by `post_update` and `signed_update_post`.

use axum::http::HeaderMap;
use serde_json::json;
use slabs::prelude::*;
use std::time::Duration;

use crate::discovered_slabs::_incident_state::{
    apply, IncidentCommand, IncidentSideEffect, IncidentSnapshot, IncidentStatus, ResolvedAtOp,
};
use crate::discovered_slabs::_limits::{format_downtime_duration, STATUS_SUMMARY_CACHE_KEY};

/// Choices for when the team promises the next public update, in minutes.
pub const NEXT_UPDATE_CHOICES: [(i64, &str); 3] = [
    (15, "In 15 minutes"),
    (30, "In 30 minutes"),
    (60, "In 1 hour"),
];

/// Parse the `next_update` form field. Anything outside the offered choices means no promise.
#[must_use]
pub fn parse_next_update_minutes(raw: &str) -> Option<i64> {
    let minutes: i64 = raw.trim().parse().ok()?;
    NEXT_UPDATE_CHOICES
        .iter()
        .any(|(choice, _)| *choice == minutes)
        .then_some(minutes)
}

/// The RFC 3339 time `minutes` from now, or `None` when no update was promised.
#[must_use]
pub fn next_update_at(ctx: &AppCtx, minutes: Option<i64>) -> Option<String> {
    minutes.map(|m| format_rfc3339(ctx.clock.now() + slabs::time::Duration::minutes(m)))
}

/// The promised update time while it is still ahead. A time that has passed is hidden
/// rather than shown as overdue. Stored times are UTC RFC 3339, so they compare as strings.
#[must_use]
pub fn upcoming_update<'a>(next_update_at: Option<&'a str>, ctx: &AppCtx) -> Option<&'a str> {
    let now = ctx.clock.now_rfc3339();
    next_update_at.filter(|next| *next > now.as_str())
}

/// The "Next update" select shared by every incident update form.
pub fn next_update_select(field_id: &str) -> Markup {
    maud! {
        div class="space-y-1.5" {
            label for=(field_id) class="label" { "Next update" }
            select id=(field_id) name="next_update" class="select w-full" {
                option value="" selected { "No time promised" }
                @for (minutes, label) in NEXT_UPDATE_CHOICES {
                    option value=(minutes) { (label) }
                }
            }
            p class="text-xs text-muted-foreground" { "The status page shows visitors when to expect your next update." }
        }
    }
}

#[derive(sqlx::FromRow)]
struct IncidentMetaRow {
    title: String,
    status: String,
    acknowledged_at: Option<String>,
    resolved_at: Option<String>,
    created_at: String,
}

/// One timeline update as a teammate wrote it.
pub struct NewIncidentUpdate<'a> {
    pub next_status: IncidentStatus,
    pub body_md: &'a str,
    pub author_name: &'a str,
    pub user_id: Option<&'a str>,
    /// Minutes until the promised next update, or `None` for no promise.
    pub next_update_minutes: Option<i64>,
}

pub async fn append_incident_update(
    ctx: &AppCtx,
    incident_id: &str,
    update: NewIncidentUpdate<'_>,
    headers: Option<&HeaderMap>,
) -> SlabResult<()> {
    let NewIncidentUpdate {
        next_status,
        body_md,
        author_name,
        user_id,
        next_update_minutes,
    } = update;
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

    // A resolved incident needs no further updates, so it drops any promised time.
    let promised_at = if transition.next.status == IncidentStatus::Resolved {
        None
    } else {
        next_update_at(ctx, next_update_minutes)
    };

    sqlx::query(
        "UPDATE status_incidents \
         SET status = ?, body_md = ?, resolved_at = ?, next_update_at = ?, updated_at = ? \
         WHERE id = ?",
    )
    .bind(transition.next.status.as_str())
    .bind(body_md)
    .bind(&next_resolved_at)
    .bind(&promised_at)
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

#[cfg(test)]
mod tests {
    use super::parse_next_update_minutes;

    #[test]
    fn accepts_only_the_offered_next_update_choices() {
        assert_eq!(parse_next_update_minutes("15"), Some(15));
        assert_eq!(parse_next_update_minutes(" 60 "), Some(60));
        assert_eq!(parse_next_update_minutes(""), None);
        assert_eq!(parse_next_update_minutes("45"), None);
        assert_eq!(parse_next_update_minutes("-15"), None);
    }
}
