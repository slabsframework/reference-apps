use serde_json::{json, Value};
use slabs::prelude::*;
use slabs::time::{format_description::well_known::Rfc3339, OffsetDateTime, UtcOffset};
use std::time::{Duration, Instant};

use crate::discovered_slabs::_organizations::{
    webhook_scope_for_org, STATUS_REALTIME_TOPIC, STATUS_SUMMARY_CACHE_KEY,
};
use crate::discovered_slabs::incidents::_state::{
    apply, apply_monitor_probe, IncidentCommand, IncidentSideEffect, IncidentSnapshot,
    IncidentStatus, MonitorIncidentEffect, MonitorSnapshot, MonitorStatus, ProbeOutcome,
};
use crate::discovered_slabs::monitors::_helpers::parse_monitor_auth_header;

const MAX_CONCURRENT_CHECKS: usize = 16;
const CHECK_TIMEOUT: Duration = Duration::from_secs(5);
const SWEEP_DEADLINE: Duration = Duration::from_secs(45);
const MIN_SCHEDULED_INTERVAL_SECS: i64 = 60;
const BACKOFF_FAILURE_THRESHOLD: i64 = 10;
const BACKOFF_INTERVAL_SECS: i64 = 600;

pub fn job() -> JobDef {
    JobDef::new("check_monitors", handle)
        .queue("checks")
        .summary("Poll enabled HTTP monitors, record check history, and manage incidents")
}

/// A sweep that runs long, or waits behind a busy queue, holds back the next one instead of
/// stacking a second sweep on top of it.
pub fn schedule() -> ScheduleDef {
    ScheduleDef::every(Duration::from_secs(60), "check_monitors", json!({})).skip_if_running()
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct MonitorTarget {
    id: String,
    organization_id: String,
    name: String,
    slug: String,
    url: String,
    method: String,
    expected_status: i64,
    interval_secs: i64,
    last_checked_at: Option<String>,
    consecutive_failures: i64,
    auth_header_enc: Option<String>,
    created_by: String,
}

fn is_monitor_due(monitor: &MonitorTarget, now: OffsetDateTime) -> bool {
    let Some(raw_last) = monitor.last_checked_at.as_deref() else {
        return true;
    };
    let Ok(last_dt) = OffsetDateTime::parse(raw_last, &Rfc3339) else {
        return true;
    };
    let effective_interval = if monitor.consecutive_failures >= BACKOFF_FAILURE_THRESHOLD {
        monitor.interval_secs.max(BACKOFF_INTERVAL_SECS)
    } else {
        monitor.interval_secs.max(MIN_SCHEDULED_INTERVAL_SECS)
    };
    let elapsed_secs = (now - last_dt.to_offset(UtcOffset::UTC)).whole_seconds();
    elapsed_secs + 5 >= effective_interval
}

async fn handle(ctx: AppCtx, payload: Value) -> SlabResult<()> {
    let target_monitor_id = payload
        .get("monitor_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(monitor_id) = target_monitor_id {
        let monitor: Option<MonitorTarget> = sqlx::query_as(
            "SELECT id, organization_id, name, slug, url, method, expected_status,
                    interval_secs, last_checked_at, consecutive_failures,
                    auth_header_enc, created_by
             FROM monitors
             WHERE id = ? AND enabled = 1",
        )
        .bind(monitor_id)
        .fetch_optional(ctx.db.reader())
        .await?;

        if let Some(monitor) = monitor {
            check_one_monitor(&ctx, &monitor).await?;
        }
        return Ok(());
    }

    let monitors: Vec<MonitorTarget> = sqlx::query_as(
        "SELECT id, organization_id, name, slug, url, method, expected_status,
                interval_secs, last_checked_at, consecutive_failures,
                auth_header_enc, created_by
         FROM monitors
         WHERE enabled = 1
         ORDER BY position ASC, id ASC",
    )
    .fetch_all(ctx.db.reader())
    .await?;

    let now = ctx.clock.now();
    let due_monitors: Vec<MonitorTarget> = monitors
        .into_iter()
        .filter(|m| is_monitor_due(m, now))
        .collect();

    if due_monitors.is_empty() {
        return Ok(());
    }

    let deadline = tokio::time::Instant::now() + SWEEP_DEADLINE;
    let mut join_set = tokio::task::JoinSet::new();
    let mut pending = due_monitors.into_iter();

    loop {
        while join_set.len() < MAX_CONCURRENT_CHECKS {
            let Some(monitor) = pending.next() else {
                break;
            };
            let task_ctx = ctx.clone();
            join_set.spawn(async move {
                let monitor_id = monitor.id.clone();
                let res = check_one_monitor(&task_ctx, &monitor).await;
                (monitor_id, res)
            });
        }

        if join_set.is_empty() {
            break;
        }

        match tokio::time::timeout_at(deadline, join_set.join_next()).await {
            Ok(Some(Ok((monitor_id, Err(err))))) => {
                tracing::warn!(
                    monitor_id = %monitor_id,
                    error = %err,
                    "monitor check failed during scheduled sweep"
                );
            }
            Ok(Some(Ok((_, Ok(()))))) => {}
            Ok(Some(Err(join_err))) => {
                tracing::warn!(error = %join_err, "monitor check task exited unexpectedly");
            }
            Ok(None) => break,
            Err(_) => {
                tracing::warn!(
                    in_flight = join_set.len(),
                    "scheduled monitor sweep reached wall-clock deadline"
                );
                join_set.abort_all();
                break;
            }
        }
    }

    Ok(())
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

async fn check_one_monitor(ctx: &AppCtx, monitor: &MonitorTarget) -> SlabResult<()> {
    let client = ctx.http_client();
    let mut req = match monitor.method.trim().to_ascii_uppercase().as_str() {
        "HEAD" => client.head(&monitor.url),
        _ => client.get(&monitor.url),
    }
    .header(
        "user-agent",
        "BeaconUptimeMonitor/0.1 (+https://github.com/slabsframework/slabs)",
    )
    .timeout(CHECK_TIMEOUT);

    if let Some(ref enc) = monitor.auth_header_enc {
        match ctx.auth.decrypt_str("monitor_auth", enc) {
            Ok(raw_header) => match parse_monitor_auth_header(&raw_header) {
                Ok((h_name, h_val)) => {
                    req = req.header(h_name, h_val);
                }
                Err(err) => {
                    tracing::warn!(
                        monitor_id = %monitor.id,
                        error = %err,
                        "ignoring disallowed monitor auth header"
                    );
                }
            },
            Err(err) => {
                tracing::warn!(
                    monitor_id = %monitor.id,
                    error = %err,
                    "failed to decrypt monitor auth header"
                );
            }
        }
    }

    let started = Instant::now();
    let response = req.send().await;
    let latency_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);

    let (new_status, status_code, error_message) = match response {
        Ok(resp) => {
            let code = i64::from(resp.status().as_u16());
            if code == monitor.expected_status {
                ("up", Some(code), None)
            } else {
                (
                    "down",
                    Some(code),
                    Some(format!(
                        "unexpected HTTP status {code} (expected {})",
                        monitor.expected_status
                    )),
                )
            }
        }
        Err(err) => (
            "down",
            None,
            Some(slabs::redact::redact_text(&err.to_string())),
        ),
    };

    let check_id = id::new("chk");
    let now = ctx.clock.now_rfc3339();

    let mut tx = ctx.db.begin().await?;

    // Re-read current monitor state (including `enabled`) inside BEGIN IMMEDIATE so concurrent
    // probes, manual checks, heartbeats, or pause actions cannot race or overwrite transitions.
    let current_state: Option<(String, i64, i64)> =
        sqlx::query_as("SELECT status, consecutive_failures, enabled FROM monitors WHERE id = ?")
            .bind(&monitor.id)
            .fetch_optional(&mut *tx)
            .await?;

    let Some((previous_status, current_failures, current_enabled)) = current_state else {
        return Ok(());
    };

    let open_incidents: Vec<OpenIncidentRow> = sqlx::query_as(
        "SELECT id, title, status, version, acknowledged_at, resolved_at
         FROM status_incidents
         WHERE monitor_id = ?
           AND status IN ('investigating', 'identified', 'monitoring')",
    )
    .bind(&monitor.id)
    .fetch_all(&mut *tx)
    .await?;

    let outcome = if new_status == "up" {
        ProbeOutcome::ScheduledUp
    } else {
        ProbeOutcome::ScheduledDown
    };
    let probe_transition = apply_monitor_probe(
        MonitorSnapshot {
            status: MonitorStatus::parse(&previous_status),
            consecutive_failures: current_failures,
            enabled: current_enabled != 0,
            has_open_incident: !open_incidents.is_empty(),
        },
        outcome,
    );

    if !probe_transition.record_check {
        return Ok(());
    }

    let persisted_status = probe_transition.next_status.as_str();
    let next_failures = probe_transition.next_consecutive_failures;
    let should_auto_pause = probe_transition.auto_paused;

    sqlx::query(
        "INSERT INTO check_results
            (id, monitor_id, status, status_code, latency_ms, error_message, checked_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&check_id)
    .bind(&monitor.id)
    .bind(persisted_status)
    .bind(status_code)
    .bind(latency_ms)
    .bind(&error_message)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE monitors
         SET status = ?,
             last_status_code = ?,
             last_latency_ms = ?,
             last_checked_at = ?,
             consecutive_failures = ?,
             enabled = CASE WHEN ? THEN 0 ELSE enabled END,
             updated_at = ?
         WHERE id = ?",
    )
    .bind(persisted_status)
    .bind(status_code)
    .bind(latency_ms)
    .bind(&now)
    .bind(next_failures)
    .bind(should_auto_pause)
    .bind(&now)
    .bind(&monitor.id)
    .execute(&mut *tx)
    .await?;

    if should_auto_pause {
        tracing::warn!(
            monitor_id = %monitor.id,
            consecutive_failures = next_failures,
            "auto-paused monitor after repeated consecutive failures"
        );
    }

    match probe_transition.incident_effect {
        MonitorIncidentEffect::OpenAutoIncident => {
            let incident_id = id::new("inc");
            let title = format!("{} is down", monitor.name);
            let inc_slug = slug::slugify(&format!("{}-{incident_id}", monitor.slug));
            let fp = fingerprint(&["monitor_down", &monitor.id, &now]);
            let detail = error_message
                .as_deref()
                .unwrap_or("health check did not return expected status");
            let body_md = format!(
                "Automated monitoring detected consecutive failures for **{}** ({}).\n\nLast error: `{detail}`",
                monitor.name, monitor.url
            );

            sqlx::query(
                "INSERT INTO status_incidents
                    (id, monitor_id, organization_id, title, slug, severity, status, body_md, fingerprint,
                     version, created_by, created_at, updated_at)
                 VALUES (?, ?, ?, ?, ?, 'major', 'investigating', ?, ?, 1, ?, ?, ?)",
            )
            .bind(&incident_id)
            .bind(&monitor.id)
            .bind(&monitor.organization_id)
            .bind(&title)
            .bind(&inc_slug)
            .bind(&body_md)
            .bind(&fp)
            .bind(&monitor.created_by)
            .bind(&now)
            .bind(&now)
            .execute(&mut *tx)
            .await?;

            ctx.webhooks
                .dispatch_in_tx(
                    &mut tx,
                    webhook_scope_for_org(&monitor.organization_id),
                    "incident.created",
                    &json!({
                        "incident_id": incident_id,
                        "monitor_id": monitor.id,
                        "monitor_name": monitor.name,
                        "title": title,
                        "severity": "major",
                        "status": "investigating",
                    }),
                )
                .await?;

            ctx.jobs
                .enqueue_with_options_in_tx(
                    &mut tx,
                    "escalate_incident",
                    "alerts",
                    json!({ "incident_id": incident_id }),
                    5,
                    900,
                )
                .await?;

            let subscribers: Vec<(String, String)> = sqlx::query_as(
                "SELECT id, email
                 FROM subscribers
                 WHERE organization_id = ? AND confirmed = 1
                 ORDER BY created_at DESC
                 LIMIT 100",
            )
            .bind(&monitor.organization_id)
            .fetch_all(&mut *tx)
            .await?;

            let base_url = ctx.public_base_url(None);
            let incident_url =
                ctx.public_url(None, &crate::routes::incidents::show_incident(&incident_id));
            for (sub_id, email) in subscribers {
                let unsub_url = ctx.auth.sign_absolute_url(
                    &base_url,
                    &format!("{}?id={sub_id}", crate::routes::subscribers::unsubscribe()),
                    Duration::from_secs(365 * 86_400),
                )?;
                ctx.jobs
                    .enqueue_with_options_in_tx(
                        &mut tx,
                        "send_alert_email",
                        "alerts",
                        json!({
                            "organization_id": monitor.organization_id,
                            "to": email,
                            "subject": format!("[Incident] {title}"),
                            "headline": title,
                            "body": detail,
                            "cta_label": "View incident",
                            "cta_url": incident_url,
                            "footer_link_label": "Unsubscribe",
                            "footer_link_url": unsub_url,
                        }),
                        5,
                        0,
                    )
                    .await?;
            }
        }
        MonitorIncidentEffect::AutoResolveOpenIncidents => {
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
                            webhook_scope_for_org(&monitor.organization_id),
                            "incident.resolved",
                            &json!({
                                "incident_id": inc.id,
                                "monitor_id": monitor.id,
                                "monitor_name": monitor.name,
                                "title": inc.title,
                                "resolved_at": now,
                            }),
                        )
                        .await?;
                }
            }
        }
        MonitorIncidentEffect::None => {}
    }

    tx.commit().await?;

    let scoped = ctx.scoped(&monitor.organization_id);
    if let Err(err) = scoped.cache.delete(STATUS_SUMMARY_CACHE_KEY).await {
        tracing::warn!(error = %err, "failed to invalidate status summary cache");
    }

    let _subs = scoped.realtime.publish_json(
        STATUS_REALTIME_TOPIC,
        "status_update",
        &json!({
            "kind": "probe",
            "monitor_id": monitor.id,
            "monitor_name": monitor.name,
            "url": monitor.url,
            "status": new_status,
            "status_code": status_code,
            "latency_ms": latency_ms,
            "checked_at": now,
        }),
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use slabs::prelude::id;

    #[test]
    fn schedule_skips_a_tick_while_a_sweep_is_queued_or_running() {
        assert!(super::schedule().skip_if_running);
    }

    #[tokio::test]
    async fn runs_cleanly_with_no_monitors() {
        let app = crate::test_app().await;
        app.run_job_now("check_monitors", json!({})).await;
    }

    #[tokio::test]
    async fn failing_monitor_records_check_result_and_opens_incident_on_second_failure() {
        let app = crate::test_app().await;
        let monitor_id = id::new("mon");
        let sub_id = id::new("sub");
        let now = app.ctx.clock.now_rfc3339();

        // Register a webhook and confirmed subscriber to verify side effects
        app.ctx
            .webhooks
            .register(
                "global",
                "Ops Hook",
                "https://hooks.example.com/ops",
                &["incident.created".to_string()],
            )
            .await
            .unwrap();

        sqlx::query(
            "INSERT INTO subscribers (id, email, confirmed, created_at, confirmed_at)
             VALUES (?, 'ops@example.com', 1, ?, ?)",
        )
        .bind(&sub_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        // Insert a monitor with consecutive_failures = 1 targeting a non-global loopback address
        // (immediately rejected by the SSRF-hardened client with zero network wait)
        sqlx::query(
            "INSERT INTO monitors
                (id, name, slug, url, method, expected_status, interval_secs,
                 auth_header_enc, heartbeat_secret_enc, position, status,
                 consecutive_failures, enabled, created_by, created_at, updated_at)
             VALUES (?, 'Payments API', 'payments-api', 'http://127.0.0.1:1/health', 'GET', 200, 60,
                     NULL, NULL, 1.0, 'down', 1, 1, 'usr_admin', ?, ?)",
        )
        .bind(&monitor_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.run_job_now("check_monitors", json!({ "monitor_id": monitor_id }))
            .await;

        let (status, failures): (String, i64) =
            sqlx::query_as("SELECT status, consecutive_failures FROM monitors WHERE id = ?")
                .bind(&monitor_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(status, "down");
        assert_eq!(failures, 2);

        let (check_count,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM check_results WHERE monitor_id = ? AND status = 'down'",
        )
        .bind(&monitor_id)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(check_count, 1);

        let (incident_count,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM status_incidents WHERE monitor_id = ? AND status = 'investigating'",
        )
        .bind(&monitor_id)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(incident_count, 1);

        let jobs = app.enqueued_jobs().await;
        assert!(jobs.iter().any(|j| j.job_name == "escalate_incident"));
        let alert_job = jobs
            .iter()
            .find(|j| j.job_name == "send_alert_email")
            .expect("send_alert_email should be enqueued");
        let payload: serde_json::Value = serde_json::from_str(&alert_job.payload_json).unwrap();
        let cta_url = payload["cta_url"].as_str().expect("cta_url");
        let unsub_url = payload["footer_link_url"]
            .as_str()
            .expect("footer_link_url");
        assert!(cta_url.starts_with("http://") || cta_url.starts_with("https://"));
        assert!(cta_url.contains("/incidents/inc_"));
        assert!(unsub_url.starts_with("http://") || unsub_url.starts_with("https://"));
        assert!(unsub_url.contains("/subscribe/unsubscribe?id="));
        assert!(jobs.iter().any(|j| j.job_name == "slabs.deliver_webhook"));
    }

    #[tokio::test]
    async fn paused_monitor_is_skipped_by_scheduled_and_targeted_checks() {
        let app = crate::test_app().await;
        let monitor_id = id::new("mon");
        let now = app.ctx.clock.now_rfc3339();

        sqlx::query(
            "INSERT INTO monitors
                (id, name, slug, url, method, expected_status, interval_secs,
                 auth_header_enc, heartbeat_secret_enc, position, status,
                 consecutive_failures, enabled, created_by, created_at, updated_at)
             VALUES (?, 'Paused API', 'paused-api', 'http://127.0.0.1:1/health', 'GET', 200, 60,
                     NULL, NULL, 1.0, 'up', 0, 0, 'usr_admin', ?, ?)",
        )
        .bind(&monitor_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.run_job_now("check_monitors", json!({})).await;
        app.run_job_now("check_monitors", json!({ "monitor_id": monitor_id }))
            .await;

        let (check_count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM check_results WHERE monitor_id = ?")
                .bind(&monitor_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(check_count, 0);
    }

    #[tokio::test]
    async fn scheduled_sweep_respects_interval_and_failure_backoff() {
        let app = crate::test_app().await;
        let monitor_id = id::new("mon");
        let t0 = app.ctx.clock.now_rfc3339();

        sqlx::query(
            "INSERT INTO monitors
                (id, name, slug, url, method, expected_status, interval_secs,
                 auth_header_enc, heartbeat_secret_enc, position, status,
                 last_checked_at, consecutive_failures, enabled, created_by, created_at, updated_at)
             VALUES (?, 'Slow Poll API', 'slow-poll-api', 'http://127.0.0.1:1/health', 'GET', 200, 300,
                     NULL, NULL, 1.0, 'up', ?, 0, 1, 'usr_admin', ?, ?)",
        )
        .bind(&monitor_id)
        .bind(&t0)
        .bind(&t0)
        .bind(&t0)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        // 60 seconds later: not yet due for a 300s interval monitor.
        app.advance_time(std::time::Duration::from_secs(60));
        app.run_job_now("check_monitors", json!({})).await;
        let (count_early,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM check_results WHERE monitor_id = ?")
                .bind(&monitor_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(count_early, 0);

        // 300 seconds after t0: monitor is due and gets checked once.
        app.advance_time(std::time::Duration::from_secs(240));
        app.run_job_now("check_monitors", json!({})).await;
        let (count_due,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM check_results WHERE monitor_id = ?")
                .bind(&monitor_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(count_due, 1);

        // After 10 consecutive failures, backoff stretches to 600s.
        sqlx::query("UPDATE monitors SET consecutive_failures = 10 WHERE id = ?")
            .bind(&monitor_id)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        app.advance_time(std::time::Duration::from_secs(300));
        app.run_job_now("check_monitors", json!({})).await;
        let (count_backed_off,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM check_results WHERE monitor_id = ?")
                .bind(&monitor_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(count_backed_off, 1);
    }

    #[tokio::test]
    async fn auto_pauses_monitor_after_60_consecutive_failures() {
        let app = crate::test_app().await;
        let monitor_id = id::new("mon");
        let now = app.ctx.clock.now_rfc3339();

        sqlx::query(
            "INSERT INTO monitors
                (id, name, slug, url, method, expected_status, interval_secs,
                 auth_header_enc, heartbeat_secret_enc, position, status,
                 consecutive_failures, enabled, created_by, created_at, updated_at)
             VALUES (?, 'Dead Endpoint', 'dead-endpoint', 'http://127.0.0.1:1/health', 'GET', 200, 60,
                     NULL, NULL, 1.0, 'down', 59, 1, 'usr_admin', ?, ?)",
        )
        .bind(&monitor_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.run_job_now("check_monitors", json!({ "monitor_id": monitor_id }))
            .await;

        let (enabled, failures): (i64, i64) =
            sqlx::query_as("SELECT enabled, consecutive_failures FROM monitors WHERE id = ?")
                .bind(&monitor_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(failures, 60);
        assert_eq!(enabled, 0);
    }
}
