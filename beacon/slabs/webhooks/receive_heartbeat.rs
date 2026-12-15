use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use serde::Serialize;
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_incident_state::{
    apply, apply_monitor_probe, IncidentCommand, IncidentSideEffect, IncidentSnapshot,
    IncidentStatus, MonitorIncidentEffect, MonitorSnapshot, MonitorStatus, ProbeOutcome,
};
use crate::discovered_slabs::_organizations::{
    webhook_scope_for_org, STATUS_REALTIME_TOPIC, STATUS_SUMMARY_CACHE_KEY,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/webhooks/heartbeat/{monitor_id}", handle)
        .name("webhooks.receive_heartbeat")
        .summary("Receive a timestamped HMAC-signed inbound heartbeat for a monitor")
        .max_body_bytes(16 * 1024)
        .public()
        .skip_csrf()
}

#[derive(Debug, Serialize)]
struct HeartbeatOutput {
    status: &'static str,
    accepted: bool,
}

fn required_header<'a>(headers: &'a HeaderMap, name: &str) -> SlabResult<&'a str> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| SlabError::bad_request(format!("missing {name} header")))
}

#[derive(Debug, sqlx::FromRow)]
struct OpenIncidentRow {
    id: String,
    title: String,
    status: String,
    version: i64,
    acknowledged_at: Option<String>,
    resolved_at: Option<String>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    Path(monitor_id): Path<String>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    body: Bytes,
) -> SlabResult<(StatusCode, Json<HeartbeatOutput>)> {
    ctx.rate_limit.check_in("heartbeat_ip", &ip, 60, 60)?;

    let signature = required_header(&headers, "x-beacon-signature")?;
    let timestamp_raw = required_header(&headers, "x-beacon-timestamp")?;
    let delivery_id = required_header(&headers, "x-beacon-delivery")?;

    if delivery_id.len() > 200 {
        return Err(SlabError::bad_request(
            "x-beacon-delivery header exceeds 200 bytes",
        ));
    }

    let timestamp_unix: i64 = timestamp_raw
        .parse()
        .map_err(|_| SlabError::bad_request("invalid x-beacon-timestamp header"))?;

    let row: Option<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT name, organization_id, heartbeat_secret_enc FROM monitors WHERE id = ?",
    )
    .bind(&monitor_id)
    .fetch_optional(ctx.db.reader())
    .await?;

    let Some((monitor_name, organization_id, Some(enc))) = row else {
        return Err(SlabError::unauthorized(
            "invalid or expired heartbeat signature",
        ));
    };

    let secret = ctx.auth.decrypt_str("heartbeat_secret", &enc)?;

    if !slabs::webhooks::Webhooks::verify_signed_timestamped_webhook(
        &secret,
        timestamp_unix,
        300,
        &body,
        signature,
        "sha256=",
    ) {
        return Err(SlabError::unauthorized(
            "invalid or expired heartbeat signature",
        ));
    }

    ctx.rate_limit
        .check_in("heartbeat_mon", &monitor_id, 4, 60)?;

    let mut tx = ctx.db.begin().await?;
    let first = ctx
        .webhooks
        .claim_idempotency_in_tx(&mut tx, &format!("heartbeat:{monitor_id}"), delivery_id)
        .await?;

    if !first {
        tx.commit().await?;
        return Ok((
            StatusCode::OK,
            Json(HeartbeatOutput {
                status: "duplicate",
                accepted: false,
            }),
        ));
    }

    let current_monitor: Option<(String, i64, i64)> =
        sqlx::query_as("SELECT status, consecutive_failures, enabled FROM monitors WHERE id = ?")
            .bind(&monitor_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((previous_status, current_failures, current_enabled)) = current_monitor else {
        return Err(SlabError::unauthorized(
            "invalid or expired heartbeat signature",
        ));
    };

    let open_incidents: Vec<OpenIncidentRow> = sqlx::query_as(
        "SELECT id, title, status, version, acknowledged_at, resolved_at
         FROM status_incidents
         WHERE monitor_id = ?
           AND status IN ('investigating', 'identified', 'monitoring')",
    )
    .bind(&monitor_id)
    .fetch_all(&mut *tx)
    .await?;

    let probe_transition = apply_monitor_probe(
        MonitorSnapshot {
            status: MonitorStatus::parse(&previous_status),
            consecutive_failures: current_failures,
            enabled: current_enabled != 0,
            has_open_incident: !open_incidents.is_empty(),
        },
        ProbeOutcome::HeartbeatUp,
    );

    let check_id = id::new("chk");
    let now = ctx.clock.now_rfc3339();

    sqlx::query(
        "INSERT INTO check_results (id, monitor_id, status, status_code, latency_ms, error_message, checked_at)
         VALUES (?, ?, ?, 200, 0, NULL, ?)",
    )
    .bind(&check_id)
    .bind(&monitor_id)
    .bind(probe_transition.next_status.as_str())
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE monitors
         SET status = ?,
             last_status_code = 200,
             last_latency_ms = 0,
             consecutive_failures = ?,
             last_checked_at = ?,
             updated_at = ?
         WHERE id = ?",
    )
    .bind(probe_transition.next_status.as_str())
    .bind(probe_transition.next_consecutive_failures)
    .bind(&now)
    .bind(&now)
    .bind(&monitor_id)
    .execute(&mut *tx)
    .await?;

    if probe_transition.incident_effect == MonitorIncidentEffect::AutoResolveOpenIncidents {
        for inc in open_incidents {
            let Some(inc_status) = IncidentStatus::parse(&inc.status) else {
                continue;
            };
            let transition = apply(
                IncidentSnapshot {
                    status: inc_status,
                    version: inc.version,
                    acknowledged: inc.acknowledged_at.is_some(),
                    resolved_at_set: inc.resolved_at.is_some(),
                    escalated: false,
                },
                IncidentCommand::AutoResolve,
            )
            .map_err(|_| SlabError::internal("auto-resolve transition failed unexpectedly"))?;

            if !transition.persist_incident {
                continue;
            }

            sqlx::query(
                "UPDATE status_incidents
                 SET status = ?,
                     resolved_at = ?,
                     version = ?,
                     updated_at = ?
                 WHERE id = ? AND version = ?",
            )
            .bind(transition.next.status.as_str())
            .bind(&now)
            .bind(transition.next.version)
            .bind(&now)
            .bind(&inc.id)
            .bind(inc.version)
            .execute(&mut *tx)
            .await?;

            if transition.side_effect == Some(IncidentSideEffect::DispatchResolvedWebhook) {
                ctx.webhooks
                    .dispatch_in_tx(
                        &mut tx,
                        webhook_scope_for_org(&organization_id),
                        "incident.resolved",
                        &json!({
                            "incident_id": inc.id,
                            "monitor_id": monitor_id,
                            "monitor_name": monitor_name,
                            "title": inc.title,
                            "resolved_at": now,
                        }),
                    )
                    .await?;
            }
        }
    }

    tx.commit().await?;

    let scoped = ctx.scoped(&organization_id);
    if let Err(err) = scoped.cache.delete(STATUS_SUMMARY_CACHE_KEY).await {
        tracing::warn!(error = %err, "failed to invalidate status summary cache");
    }

    let _subs = scoped.realtime.publish_json(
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
        Json(HeartbeatOutput {
            status: "recorded",
            accepted: true,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{Method, Request},
    };
    use slabs::prelude::id;
    use slabs::time::OffsetDateTime;
    use slabs::webhooks::Webhooks;

    async fn insert_heartbeat_monitor(app: &slabs::test::TestApp, secret: &str) -> String {
        let monitor_id = id::new("mon");
        let enc = app
            .ctx
            .auth
            .encrypt_str("heartbeat_secret", secret)
            .unwrap();
        let now = app.ctx.clock.now_rfc3339();

        sqlx::query(
            "INSERT INTO monitors
                (id, name, slug, url, method, expected_status, interval_secs,
                 auth_header_enc, heartbeat_secret_enc, position, status,
                 consecutive_failures, enabled, created_by, created_at, updated_at)
             VALUES (?, 'Cron Worker', 'cron-worker', 'https://example.com/cron', 'GET', 200, 60,
                     NULL, ?, 1.0, 'down', 2, 1, 'usr_admin', ?, ?)",
        )
        .bind(&monitor_id)
        .bind(&enc)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        monitor_id
    }

    fn signed_heartbeat_req(
        monitor_id: &str,
        secret: &str,
        ts: i64,
        delivery_id: &str,
        body_str: &str,
    ) -> Request<Body> {
        let sig = Webhooks::sign_payload(secret, &format!("{ts}.{body_str}"));
        Request::builder()
            .method(Method::POST)
            .uri(format!("/webhooks/heartbeat/{monitor_id}"))
            .header("x-beacon-signature", sig)
            .header("x-beacon-timestamp", ts.to_string())
            .header("x-beacon-delivery", delivery_id)
            .body(Body::from(body_str.to_string()))
            .unwrap()
    }

    #[tokio::test]
    async fn valid_heartbeat_records_up_and_deduplicates_replay() {
        let app = crate::test_app().await;
        let secret = "hb_secret_test_value_123456";
        let monitor_id = insert_heartbeat_monitor(&app, secret).await;
        let ts = OffsetDateTime::now_utc().unix_timestamp();
        let payload = r#"{"ok":true}"#;

        let first = app
            .request(signed_heartbeat_req(
                &monitor_id,
                secret,
                ts,
                "deliv_001",
                payload,
            ))
            .await;
        first.assert_ok();
        let first_json: serde_json::Value = first.json();
        assert_eq!(first_json["status"], "recorded");
        assert_eq!(first_json["accepted"], true);

        let (status, failures): (String, i64) =
            sqlx::query_as("SELECT status, consecutive_failures FROM monitors WHERE id = ?")
                .bind(&monitor_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(status, "up");
        assert_eq!(failures, 0);

        // Replay with identical X-Beacon-Delivery returns accepted: false and inserts no duplicate
        let replay = app
            .request(signed_heartbeat_req(
                &monitor_id,
                secret,
                ts,
                "deliv_001",
                payload,
            ))
            .await;
        replay.assert_ok();
        let replay_json: serde_json::Value = replay.json();
        assert_eq!(replay_json["status"], "duplicate");
        assert_eq!(replay_json["accepted"], false);

        let (count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM check_results WHERE monitor_id = ?")
                .bind(&monitor_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(count, 1);
    }

    #[tokio::test]
    async fn heartbeat_recovery_auto_resolves_open_incident_and_replay_is_idempotent() {
        let app = crate::test_app().await;
        let secret = "hb_secret_recovery_123456";
        let monitor_id = insert_heartbeat_monitor(&app, secret).await;
        let incident_id = id::new("inc");
        let now = app.ctx.clock.now_rfc3339();

        app.ctx
            .webhooks
            .register(
                "global",
                "Recovery Hook",
                "https://hooks.example.com/recovery",
                &["incident.resolved".to_string()],
            )
            .await
            .unwrap();

        sqlx::query(
            "INSERT INTO status_incidents
                (id, monitor_id, organization_id, title, slug, severity, status, body_md,
                 fingerprint, version, created_by, created_at, updated_at)
             VALUES (?, ?, 'org_beacon', 'Cron Worker is down', 'cron-down', 'major', 'investigating',
                     'Consecutive failures.', 'fp_hb_rec', 1, 'usr_admin', ?, ?)",
        )
        .bind(&incident_id)
        .bind(&monitor_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let ts = OffsetDateTime::now_utc().unix_timestamp();
        let payload = r#"{"ok":true}"#;
        app.request(signed_heartbeat_req(
            &monitor_id,
            secret,
            ts,
            "deliv_recover_1",
            payload,
        ))
        .await
        .assert_ok();

        let (inc_status, inc_version, resolved_at): (String, i64, Option<String>) = sqlx::query_as(
            "SELECT status, version, resolved_at FROM status_incidents WHERE id = ?",
        )
        .bind(&incident_id)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(inc_status, "resolved");
        assert_eq!(inc_version, 2);
        assert!(resolved_at.is_some());

        // Replaying the same delivery ID must not bump version or dispatch a second webhook.
        app.request(signed_heartbeat_req(
            &monitor_id,
            secret,
            ts,
            "deliv_recover_1",
            payload,
        ))
        .await
        .assert_ok();

        let (deliveries,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM slabs_webhook_deliveries WHERE action = 'incident.resolved'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(deliveries, 1);
    }

    #[tokio::test]
    async fn rejects_bad_signature_and_stale_timestamp_with_401() {
        let app = crate::test_app().await;
        let secret = "hb_secret_test_value_abcdef";
        let monitor_id = insert_heartbeat_monitor(&app, secret).await;
        let now_ts = OffsetDateTime::now_utc().unix_timestamp();
        let payload = r#"{"ok":true}"#;

        // Wrong secret -> 401
        app.request(signed_heartbeat_req(
            &monitor_id,
            "wrong_secret",
            now_ts,
            "deliv_bad_sig",
            payload,
        ))
        .await
        .assert_unauthorized();

        // Stale timestamp (10 minutes old, skew limit is 5 min) -> 401
        let stale_ts = now_ts - 600;
        app.request(signed_heartbeat_req(
            &monitor_id,
            secret,
            stale_ts,
            "deliv_stale",
            payload,
        ))
        .await
        .assert_unauthorized();

        // Unknown monitor_id returns uniform 401 (no existence oracle)
        app.request(signed_heartbeat_req(
            "mon_does_not_exist",
            secret,
            now_ts,
            "deliv_missing",
            payload,
        ))
        .await
        .assert_unauthorized();
    }

    #[tokio::test]
    async fn enforces_per_monitor_heartbeat_rate_limit() {
        let app = crate::test_app().await;
        let secret = "hb_secret_rate_limit_test";
        let monitor_id = insert_heartbeat_monitor(&app, secret).await;
        let ts = OffsetDateTime::now_utc().unix_timestamp();
        let payload = r#"{"ok":true}"#;

        for idx in 0..5 {
            let resp = app
                .request(signed_heartbeat_req(
                    &monitor_id,
                    secret,
                    ts,
                    &format!("deliv_rate_{idx}"),
                    payload,
                ))
                .await;
            if idx < 4 {
                resp.assert_ok();
            } else {
                assert_eq!(resp.status, axum::http::StatusCode::TOO_MANY_REQUESTS);
            }
        }
    }
}
