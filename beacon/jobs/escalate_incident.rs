use serde::Deserialize;
use serde_json::{json, Value};
use slabs::prelude::*;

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
    title: String,
    status: String,
    acknowledged_at: Option<String>,
    created_by: String,
}

async fn handle(ctx: AppCtx, payload: Value) -> SlabResult<()> {
    let input: EscalateIncidentPayload = serde_json::from_value(payload)
        .map_err(|e| SlabError::bad_request(format!("invalid escalate_incident payload: {e}")))?;

    // Check incident state and enqueue escalation inside a single BEGIN IMMEDIATE transaction
    // so a concurrent acknowledgement or resolution cannot race between read and dispatch.
    let mut tx = ctx.db.begin().await?;

    let row: Option<IncidentRow> = sqlx::query_as(
        "SELECT id, title, status, acknowledged_at, created_by
         FROM status_incidents
         WHERE id = ?",
    )
    .bind(&input.incident_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(incident) = row else {
        return Ok(());
    };

    if incident.status == "resolved" || incident.acknowledged_at.is_some() {
        return Ok(());
    }

    let creator_email: Option<(String,)> = sqlx::query_as("SELECT email FROM users WHERE id = ?")
        .bind(&incident.created_by)
        .fetch_optional(&mut *tx)
        .await?;

    let target_email = match creator_email {
        Some((email,)) => Some(email),
        None => {
            let admin_row: Option<(String,)> =
                // slabs:allow-scan: small users table fallback for admin escalation
                sqlx::query_as("SELECT email FROM users WHERE role = 'admin' LIMIT 1")
                    .fetch_optional(&mut *tx)
                    .await?;
            admin_row.map(|(email,)| email)
        }
    };

    ctx.webhooks
        .dispatch_in_tx(
            &mut tx,
            "global",
            "incident.escalated",
            &json!({
                "incident_id": incident.id,
                "title": incident.title,
                "status": incident.status,
            }),
        )
        .await?;

    if let Some(email) = target_email {
        let view_path = crate::routes::incidents::show_incident(&incident.id);
        let ack_path = crate::routes::incidents::acknowledge_incident(&incident.id);
        ctx.jobs
            .enqueue_with_options_in_tx(
                &mut tx,
                "send_alert_email",
                "alerts",
                json!({
                    "to": email,
                    "subject": format!("[ESCALATION] Unacknowledged incident: {}", incident.title),
                    "headline": format!("Escalation: {}", incident.title),
                    "body": format!(
                        "Incident {} is still unacknowledged.\nView: {view_path}\nAcknowledge: {ack_path}",
                        incident.id
                    ),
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
            "INSERT INTO users (id, email, name, password_hash, role, created_at)
             VALUES (?, 'oncall@example.com', 'On-Call Admin', 'hash', 'admin', ?)",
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
}
