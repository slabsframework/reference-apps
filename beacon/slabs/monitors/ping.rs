use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use serde::Serialize;
use serde_json::json;
use slabs::prelude::*;

use super::_helpers::{
    is_in_active_maintenance, open_incident_recovery_state_in_tx, record_daily_uptime_in_tx,
    resolve_open_incidents_in_tx,
};
use crate::discovered_slabs::_incident_state::{
    apply_monitor_probe, MonitorIncidentEffect, MonitorSnapshot, MonitorStatus, ProbeOutcome,
};
use crate::discovered_slabs::_limits::{STATUS_REALTIME_TOPIC, STATUS_SUMMARY_CACHE_KEY};

pub fn slab() -> SlabDef {
    SlabDef::post("/ping/{token}", handle)
        .name("monitors.ping")
        .summary("Record a dead-simple heartbeat check-in via an unguessable ping URL")
        .public()
        .skip_csrf()
}

#[derive(Debug, Serialize)]
struct PingOutput {
    ok: bool,
    monitor_id: String,
    checked_at: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    Path(token): Path<String>,
) -> SlabResult<(StatusCode, Json<PingOutput>)> {
    ctx.rate_limit.check_in("ping_ip", &ip, 120, 60)?;

    let trimmed = token.trim();
    if trimmed.len() < 12 {
        return Err(SlabError::not_found("Monitor ping URL not found."));
    }
    let token_hash = ctx.auth.hash_token(trimmed);
    let now_dt = ctx.clock.now();
    let now = format_rfc3339(now_dt);
    let check_id = id::new("chk");

    let mut tx = ctx.db.begin().await?;
    let row: Option<(String, String, String, i64, i64)> = sqlx::query_as(
        "SELECT id, name, status, consecutive_failures, enabled \
         FROM monitors \
         WHERE ping_token_hash = ?",
    )
    .bind(&token_hash)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((monitor_id, monitor_name, prev_status, current_failures, enabled)) = row else {
        return Err(SlabError::not_found("Monitor ping URL not found."));
    };

    let (has_open_incident, _) =
        open_incident_recovery_state_in_tx(&mut tx, &monitor_id, now_dt).await?;
    let in_maintenance = is_in_active_maintenance(&mut tx, &monitor_id, now_dt).await?;

    let transition = apply_monitor_probe(
        MonitorSnapshot {
            status: MonitorStatus::parse(&prev_status),
            consecutive_failures: current_failures,
            enabled: enabled != 0,
            has_open_incident,
            in_maintenance,
            recovery_ready: true,
        },
        ProbeOutcome::HeartbeatUp,
    );

    sqlx::query(
        "INSERT INTO check_results (id, monitor_id, status, status_code, latency_ms, error_message, checked_at) \
         VALUES (?, ?, 'up', 200, 0, 'heartbeat ping', ?)",
    )
    .bind(&check_id)
    .bind(&monitor_id)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    record_daily_uptime_in_tx(&mut tx, &monitor_id, true, &now).await?;

    sqlx::query(
        "UPDATE monitors \
         SET status = ?, last_status_code = 200, last_latency_ms = 0, \
             last_checked_at = ?, consecutive_failures = ?, updated_at = ? \
         WHERE id = ?",
    )
    .bind(transition.next_status.as_str())
    .bind(&now)
    .bind(transition.next_consecutive_failures)
    .bind(&now)
    .bind(&monitor_id)
    .execute(&mut *tx)
    .await?;

    if transition.incident_effect == MonitorIncidentEffect::AutoResolveOpenIncidents {
        resolve_open_incidents_in_tx(
            &ctx,
            &mut tx,
            &monitor_id,
            &monitor_name,
            "Received a healthy heartbeat ping.",
            &now,
        )
        .await?;
    }

    tx.commit().await?;
    ctx.cache.delete(STATUS_SUMMARY_CACHE_KEY).await?;

    ctx.realtime.publish_json(
        STATUS_REALTIME_TOPIC,
        "status_update",
        &json!({
            "kind": "heartbeat",
            "monitor_id": monitor_id,
            "monitor_name": monitor_name,
            "status": "up",
            "status_code": 200,
            "latency_ms": 0,
            "checked_at": now,
        }),
    );

    Ok((
        StatusCode::OK,
        Json(PingOutput {
            ok: true,
            monitor_id,
            checked_at: now,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use slabs::prelude::id;

    #[tokio::test]
    async fn accepts_valid_ping_token_and_auto_resolves_open_incident() {
        let app = crate::test_app().await;
        let mon_id = id::new("mon");
        let inc_id = id::new("inc");
        let now = app.ctx.clock.now_rfc3339();
        let token = "PINGTOKEN1234567890ABCD";
        let hash = app.ctx.auth.hash_token(token);

        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, method, expected_status, interval_secs, \
             ping_token_hash, position, status, consecutive_failures, enabled, created_by, created_at, updated_at) \
             VALUES (?, 'Nightly Backup', 'nightly-backup', 'https://example.com/backup', 'GET', 0, 60, ?, 10.0, 'down', 3, 1, 'usr_1', ?, ?)",
        )
        .bind(&mon_id)
        .bind(&hash)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO status_incidents (id, monitor_id, title, slug, severity, status, body_md, fingerprint, version, created_by, created_at, updated_at) \
             VALUES (?, ?, 'Nightly Backup is down', 'nightly-down', 'major', 'down', 'Missed check.', 'fp_ping', 1, 'usr_1', ?, ?)",
        )
        .bind(&inc_id)
        .bind(&mon_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.post_form(&format!("/ping/{token}"), "")
            .await
            .assert_ok()
            .assert_contains("\"ok\":true");

        let (mon_status,): (String,) = sqlx::query_as("SELECT status FROM monitors WHERE id = ?")
            .bind(&mon_id)
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(mon_status, "up");

        let (inc_status,): (String,) =
            sqlx::query_as("SELECT status FROM status_incidents WHERE id = ?")
                .bind(&inc_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(inc_status, "resolved");

        app.post_form("/ping/WRONGTOKEN12345678", "")
            .await
            .assert_not_found();
    }
}
