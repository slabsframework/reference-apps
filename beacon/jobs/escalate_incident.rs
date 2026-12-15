use serde::Deserialize;
use serde_json::{json, Value};
use slabs::prelude::*;
use std::time::Duration;

use crate::discovered_slabs::_organizations::webhook_scope_for_org;
use crate::discovered_slabs::incidents::_state::{
    apply, IncidentCommand, IncidentSideEffect, IncidentSnapshot, IncidentStatus,
    ESCALATION_IDEMPOTENCY_SCOPE,
};

pub fn job() -> JobDef {
    JobDef::new("escalate_incident", handle)
        .queue("alerts")
        .summary("Escalate an unacknowledged incident after the SLA window")
}

#[derive(Debug, Deserialize)]
pub struct EscalateIncidentPayload {
    pub incident_id: String,
}

#[derive(Debug, sqlx::FromRow)]
struct IncidentRow {
    id: String,
    organization_id: String,
    title: String,
    status: String,
    version: i64,
    acknowledged_at: Option<String>,
    resolved_at: Option<String>,
    created_by: String,
}

async fn handle(ctx: AppCtx, payload: Value) -> SlabResult<()> {
    let input: EscalateIncidentPayload = serde_json::from_value(payload)
        .map_err(|e| SlabError::bad_request(format!("invalid escalate_incident payload: {e}")))?;

    // Check incident state, claim at-most-once idempotency key, and enqueue escalation inside a
    // single BEGIN IMMEDIATE transaction so concurrent ack/resolve or job retries cannot race or
    // dispatch duplicate escalations.
    let mut tx = ctx.db.begin().await?;

    let row: Option<IncidentRow> = sqlx::query_as(
        "SELECT id, organization_id, title, status, version, acknowledged_at, resolved_at, created_by
         FROM status_incidents
         WHERE id = ?",
    )
    .bind(&input.incident_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(incident) = row else {
        return Ok(());
    };

    let current_status = IncidentStatus::parse(&incident.status)
        .ok_or_else(|| SlabError::internal("stored incident has invalid status"))?;
    let claimed = ctx
        .webhooks
        .claim_idempotency_in_tx(&mut tx, ESCALATION_IDEMPOTENCY_SCOPE, &incident.id)
        .await?;
    let snapshot = IncidentSnapshot {
        status: current_status,
        version: incident.version,
        acknowledged: incident.acknowledged_at.is_some(),
        resolved_at_set: incident.resolved_at.is_some(),
        escalated: !claimed,
    };
    let transition = apply(snapshot, IncidentCommand::Escalate)
        .map_err(|_| SlabError::internal("escalate transition failed unexpectedly"))?;

    if transition.side_effect != Some(IncidentSideEffect::DispatchEscalation) {
        return Ok(());
    }

    let creator_email: Option<(String,)> =
        sqlx::query_as("SELECT email FROM users WHERE id = ? AND email_verified_at IS NOT NULL")
            .bind(&incident.created_by)
            .fetch_optional(&mut *tx)
            .await?;

    let target_email = match creator_email {
        Some((email,)) => Some(email),
        None => {
            let admin_row: Option<(String,)> = sqlx::query_as(
                "SELECT u.email \
                 FROM organization_members m \
                 JOIN users u ON u.id = m.user_id \
                 WHERE m.organization_id = ? AND m.role = 'admin' AND u.email_verified_at IS NOT NULL \
                 LIMIT 1",
            )
            .bind(&incident.organization_id)
            .fetch_optional(&mut *tx)
            .await?;
            admin_row.map(|(email,)| email)
        }
    };

    ctx.webhooks
        .scoped(webhook_scope_for_org(&incident.organization_id))
        .dispatch_in_tx(
            &mut tx,
            "incident.escalated",
            &json!({
                "incident_id": incident.id,
                "title": incident.title,
                "status": incident.status,
            }),
        )
        .await?;

    if let Some(email) = target_email {
        let base_url = ctx.public_base_url(None);
        let view_url = ctx.public_url(None, &crate::routes::incidents::show_incident(&incident.id));
        let ack_url = ctx.auth.sign_absolute_url(
            &base_url,
            &crate::routes::incidents::acknowledge_incident(&incident.id),
            Duration::from_secs(24 * 3600),
        )?;
        ctx.jobs
            .enqueue_with_options_in_tx(
                &mut tx,
                "send_alert_email",
                "alerts",
                json!({
                    "organization_id": incident.organization_id,
                    "to": email,
                    "subject": format!("[ESCALATION] Unacknowledged incident: {}", incident.title),
                    "headline": format!("Escalation: {}", incident.title),
                    "body": format!("Incident {} is still unacknowledged.", incident.id),
                    "cta_label": "Acknowledge incident",
                    "cta_url": ack_url,
                    "footer_link_label": "View incident",
                    "footer_link_url": view_url,
                }),
                5,
                0,
            )
            .await?;
    }

    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use slabs::prelude::id;

    #[tokio::test]
    async fn unacknowledged_incident_triggers_escalation_email_and_webhook() {
        let app = crate::test_app().await;
        let user_id = id::new("usr");
        let incident_id = id::new("inc");
        let now = app.ctx.clock.now_rfc3339();

        sqlx::query(
            "INSERT INTO users (id, email, name, password_hash, role, email_verified_at, created_at)
             VALUES (?, 'oncall@example.com', 'On-Call Admin', 'hash', 'admin', ?, ?)",
        )
        .bind(&user_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.ctx
            .webhooks
            .register(
                "global",
                "Escalation Hook",
                "https://hooks.example.com/escalate",
                &["incident.escalated".to_string()],
            )
            .await
            .unwrap();

        sqlx::query(
            "INSERT INTO status_incidents
                (id, monitor_id, title, slug, severity, status, body_md, fingerprint,
                 version, acknowledged_by, acknowledged_at, resolved_at, created_by, created_at, updated_at)
             VALUES (?, NULL, 'Database latency spike', 'db-latency', 'critical', 'investigating',
                     'Elevated p99 latency.', 'fp_esc_1', 1, NULL, NULL, NULL, ?, ?, ?)",
        )
        .bind(&incident_id)
        .bind(&user_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.run_job_now("escalate_incident", json!({ "incident_id": incident_id }))
            .await;

        let drained = app.drain_jobs().await;
        assert!(drained >= 2);

        let emails = app.sent_emails().await;
        assert_eq!(emails.len(), 1);
        assert_eq!(emails[0].to_addr, "oncall@example.com");
        assert!(emails[0].subject.contains("ESCALATION"));
        let ack_line = emails[0]
            .text_body
            .lines()
            .find_map(|line| line.strip_prefix("Acknowledge incident: "))
            .expect("signed acknowledge URL in escalation email");
        assert!(ack_line.starts_with("http://") || ack_line.starts_with("https://"));
        assert!(ack_line.contains(&format!("/incidents/{incident_id}/ack?")));
        assert!(ack_line.contains("&sig="));
        assert!(emails[0].text_body.contains(&format!(
            "View incident: http://127.0.0.1:3000/incidents/{incident_id}"
        )));
        let html = emails[0].html_body.as_deref().expect("html_body");
        assert!(html.contains(&format!(
            "href=\"http://127.0.0.1:3000/incidents/{incident_id}/ack?"
        )));
        assert!(html.contains(&format!(
            "href=\"http://127.0.0.1:3000/incidents/{incident_id}\""
        )));

        // Opening the signed acknowledge URL renders a confirmation page without mutating;
        // submitting the POST form completes the acknowledgement.
        app.get(ack_line)
            .await
            .assert_ok()
            .assert_contains("Acknowledge incident");
        app.post_plain_form(ack_line, "")
            .await
            .assert_redirect(&format!("/incidents/{incident_id}"));

        let (deliveries,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM slabs_webhook_deliveries WHERE action = 'incident.escalated'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(deliveries, 1);
    }

    #[tokio::test]
    async fn acknowledged_incident_is_a_noop() {
        let app = crate::test_app().await;
        let user_id = id::new("usr");
        let incident_id = id::new("inc");
        let now = app.ctx.clock.now_rfc3339();

        sqlx::query(
            "INSERT INTO users (id, email, name, password_hash, role, created_at)
             VALUES (?, 'ack@example.com', 'Admin', 'hash', 'admin', ?)",
        )
        .bind(&user_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.ctx
            .webhooks
            .register(
                "global",
                "Escalation Hook",
                "https://hooks.example.com/escalate",
                &["incident.escalated".to_string()],
            )
            .await
            .unwrap();

        sqlx::query(
            "INSERT INTO status_incidents
                (id, monitor_id, title, slug, severity, status, body_md, fingerprint,
                 version, acknowledged_by, acknowledged_at, resolved_at, created_by, created_at, updated_at)
             VALUES (?, NULL, 'Handled incident', 'handled-inc', 'major', 'investigating',
                     'Already acknowledged.', 'fp_esc_2', 2, ?, ?, NULL, ?, ?, ?)",
        )
        .bind(&incident_id)
        .bind(&user_id)
        .bind(&now)
        .bind(&user_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.run_job_now("escalate_incident", json!({ "incident_id": incident_id }))
            .await;

        let drained = app.drain_jobs().await;
        assert_eq!(drained, 0);
        assert!(app.sent_emails().await.is_empty());

        let (deliveries,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM slabs_webhook_deliveries WHERE action = 'incident.escalated'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(deliveries, 0);
    }

    #[tokio::test]
    async fn duplicate_escalation_job_is_idempotent() {
        let app = crate::test_app().await;
        let user_id = id::new("usr");
        let incident_id = id::new("inc");
        let now = app.ctx.clock.now_rfc3339();

        sqlx::query(
            "INSERT INTO users (id, email, name, password_hash, role, email_verified_at, created_at)
             VALUES (?, 'retry@example.com', 'Retry Admin', 'hash', 'admin', ?, ?)",
        )
        .bind(&user_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.ctx
            .webhooks
            .register(
                "global",
                "Escalation Hook",
                "https://hooks.example.com/escalate",
                &["incident.escalated".to_string()],
            )
            .await
            .unwrap();

        sqlx::query(
            "INSERT INTO status_incidents
                (id, monitor_id, title, slug, severity, status, body_md, fingerprint,
                 version, acknowledged_by, acknowledged_at, resolved_at, created_by, created_at, updated_at)
             VALUES (?, NULL, 'Unacked retry test', 'unacked-retry', 'critical', 'investigating',
                     'Still investigating.', 'fp_esc_retry', 1, NULL, NULL, NULL, ?, ?, ?)",
        )
        .bind(&incident_id)
        .bind(&user_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        // Simulate at-least-once duplicate execution before the incident is acknowledged.
        app.run_job_now("escalate_incident", json!({ "incident_id": incident_id }))
            .await;
        app.run_job_now("escalate_incident", json!({ "incident_id": incident_id }))
            .await;

        let _drained = app.drain_jobs().await;
        assert_eq!(app.sent_emails().await.len(), 1);

        let (deliveries,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM slabs_webhook_deliveries WHERE action = 'incident.escalated'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(deliveries, 1);
    }
}
