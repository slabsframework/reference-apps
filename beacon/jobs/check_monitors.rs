use serde_json::{json, Value};
use slabs::prelude::*;
use slabs::time::{format_description::well_known::Rfc3339, OffsetDateTime, UtcOffset};
use std::time::Duration;

use crate::discovered_slabs::_incident_state::{
    apply_monitor_probe, MonitorIncidentEffect, MonitorSnapshot, MonitorStatus, ProbeOutcome,
};
use crate::discovered_slabs::_limits::{STATUS_REALTIME_TOPIC, STATUS_SUMMARY_CACHE_KEY};
use crate::discovered_slabs::monitors::_helpers::{
    advance_maintenance_windows, clear_open_incidents_recovery_in_tx, is_in_active_maintenance,
    mark_open_incidents_recovering_in_tx, open_incident_recovery_state_in_tx,
    record_daily_uptime_in_tx, resolve_open_incidents_in_tx, signed_incident_respond_url,
};
use crate::discovered_slabs::monitors::_probes::{
    run_probe, ProbeOutcomeData, ProbeSpec, ProbeType,
};

const MAX_CONCURRENT_CHECKS: usize = 16;
const CONFIRM_RETRY_DELAY: Duration = Duration::from_secs(3);
const SWEEP_DEADLINE: Duration = Duration::from_secs(45);
const MIN_SCHEDULED_INTERVAL_SECS: i64 = 60;
const BACKOFF_FAILURE_THRESHOLD: i64 = 10;
const BACKOFF_INTERVAL_SECS: i64 = 600;

pub fn job() -> JobDef {
    JobDef::new("check_monitors", handle)
        .queue("checks")
        .summary(
        "Advance maintenance windows and poll enabled monitors with retry and recovery debounce",
    )
}

pub fn schedule() -> ScheduleDef {
    ScheduleDef::every(Duration::from_secs(60), "check_monitors", json!({})).skip_if_running()
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct MonitorTarget {
    id: String,
    name: String,
    slug: String,
    url: String,
    probe_type: String,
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
    let _ = advance_maintenance_windows(&ctx).await?;

    let target_monitor_id = payload
        .get("monitor_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(monitor_id) = target_monitor_id {
        let monitor: Option<MonitorTarget> = sqlx::query_as(
            "SELECT id, name, slug, url, probe_type, method, expected_status, \
                    interval_secs, last_checked_at, consecutive_failures, \
                    auth_header_enc, created_by \
             FROM monitors \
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
        "SELECT id, name, slug, url, probe_type, method, expected_status, \
                interval_secs, last_checked_at, consecutive_failures, \
                auth_header_enc, created_by \
         FROM monitors \
         WHERE enabled = 1 \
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
                tracing::warn!(monitor_id = %monitor_id, error = %err, "monitor check failed");
            }
            Ok(Some(Ok((_, Ok(()))))) => {}
            Ok(Some(Err(join_err))) => {
                tracing::warn!(error = %join_err, "monitor check task exited unexpectedly");
            }
            Ok(None) => break,
            Err(_) => {
                tracing::warn!(in_flight = join_set.len(), "monitor sweep reached deadline");
                join_set.abort_all();
                break;
            }
        }
    }

    Ok(())
}

async fn run_single_probe(ctx: &AppCtx, monitor: &MonitorTarget) -> ProbeOutcomeData {
    let auth_raw = monitor
        .auth_header_enc
        .as_deref()
        .and_then(|enc| ctx.auth.decrypt_str("monitor_auth", enc).ok());

    run_probe(
        ctx,
        ProbeSpec {
            probe_type: ProbeType::parse(&monitor.probe_type),
            target: &monitor.url,
            method: &monitor.method,
            expected_status: monitor.expected_status,
            auth_header_raw: auth_raw.as_deref(),
            failure_status_on_mismatch: "down",
        },
    )
    .await
}

async fn check_one_monitor(ctx: &AppCtx, monitor: &MonitorTarget) -> SlabResult<()> {
    let first = run_single_probe(ctx, monitor).await;
    // Confirmation retry: when a probe fails, wait briefly and re-verify once
    // so transient network blips never mark a healthy site down.
    let probe = if first.status == "down" {
        if cfg!(not(test)) {
            tokio::time::sleep(CONFIRM_RETRY_DELAY).await;
        }
        run_single_probe(ctx, monitor).await
    } else {
        first
    };
    let ProbeOutcomeData {
        status: new_status,
        status_code,
        error_message,
        response_snippet,
        latency_ms,
    } = probe;

    let check_id = id::new("chk");
    let now_dt = ctx.clock.now();
    let now = format_rfc3339(now_dt);

    let mut tx = ctx.db.begin().await?;
    let current_state: Option<(String, i64, i64)> =
        sqlx::query_as("SELECT status, consecutive_failures, enabled FROM monitors WHERE id = ?")
            .bind(&monitor.id)
            .fetch_optional(&mut *tx)
            .await?;

    let Some((previous_status, current_failures, current_enabled)) = current_state else {
        return Ok(());
    };

    let (has_open_incident, recovery_ready) =
        open_incident_recovery_state_in_tx(&mut tx, &monitor.id, now_dt).await?;
    let in_maintenance = is_in_active_maintenance(&mut tx, &monitor.id, now_dt).await?;

    let outcome = if new_status == "up" {
        ProbeOutcome::ScheduledUp
    } else {
        ProbeOutcome::ScheduledDown
    };
    let transition = apply_monitor_probe(
        MonitorSnapshot {
            status: MonitorStatus::parse(&previous_status),
            consecutive_failures: current_failures,
            enabled: current_enabled != 0,
            has_open_incident,
            in_maintenance,
            recovery_ready,
        },
        outcome,
    );

    if !transition.record_check {
        return Ok(());
    }

    let persisted_status = transition.next_status.as_str();

    sqlx::query(
        "INSERT INTO check_results \
         (id, monitor_id, status, status_code, latency_ms, error_message, response_snippet, checked_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&check_id)
    .bind(&monitor.id)
    .bind(persisted_status)
    .bind(status_code)
    .bind(latency_ms)
    .bind(&error_message)
    .bind(&response_snippet)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    record_daily_uptime_in_tx(&mut tx, &monitor.id, persisted_status == "up", &now).await?;

    sqlx::query(
        "UPDATE monitors \
         SET status = ?, last_status_code = ?, last_latency_ms = ?, \
             last_checked_at = ?, consecutive_failures = ?, enabled = ?, updated_at = ? \
         WHERE id = ?",
    )
    .bind(persisted_status)
    .bind(status_code)
    .bind(latency_ms)
    .bind(&now)
    .bind(transition.next_consecutive_failures)
    .bind(i64::from(transition.next_enabled))
    .bind(&now)
    .bind(&monitor.id)
    .execute(&mut *tx)
    .await?;

    match transition.incident_effect {
        MonitorIncidentEffect::OpenAutoIncident => {
            let inc_id = id::new("inc");
            let upd_id = id::new("upd");
            let title = format!("{} is down", monitor.name);
            let slug = format!("{}-outage-{}", monitor.slug, &inc_id[4..10]);
            let reason = error_message
                .as_deref()
                .unwrap_or("Monitor failed two consecutive checks.");
            let body_md = format!(
                "Automated checks for {} ({}) failed twice in a row. Latest error: {}",
                monitor.name, monitor.url, reason
            );
            let fp = fingerprint(&["auto_incident", &monitor.id, &now]);

            sqlx::query(
                "INSERT INTO status_incidents \
                 (id, monitor_id, title, slug, severity, status, body_md, fingerprint, version, created_by, created_at, updated_at) \
                 VALUES (?, ?, ?, ?, 'major', 'down', ?, ?, 1, ?, ?, ?)",
            )
            .bind(&inc_id)
            .bind(&monitor.id)
            .bind(&title)
            .bind(&slug)
            .bind(&body_md)
            .bind(&fp)
            .bind(&monitor.created_by)
            .bind(&now)
            .bind(&now)
            .execute(&mut *tx)
            .await?;

            sqlx::query(
                "INSERT OR IGNORE INTO incident_monitors (incident_id, monitor_id) VALUES (?, ?)",
            )
            .bind(&inc_id)
            .bind(&monitor.id)
            .execute(&mut *tx)
            .await?;

            sqlx::query(
                "INSERT INTO incident_updates \
                 (id, incident_id, status, body_md, author_name, created_by, created_at) \
                 VALUES (?, ?, 'down', ?, 'Beacon Probes', NULL, ?)",
            )
            .bind(&upd_id)
            .bind(&inc_id)
            .bind(&body_md)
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
                        "monitor_id": monitor.id,
                        "title": title,
                        "status": "down",
                    }),
                )
                .await?;

            let view_url = ctx.public_url(None, &crate::routes::incidents::show_incident(&inc_id));
            let respond_url = signed_incident_respond_url(ctx, &inc_id)?;
            let base_url = ctx.public_base_url(None);

            // Team members receive a signed one-click link to post an update or resolve from email.
            let team_emails: Vec<(String,)> = sqlx::query_as("SELECT email FROM users")
                .fetch_all(&mut *tx)
                .await?;
            let mut emailed_team = std::collections::HashSet::new();
            for (email,) in &team_emails {
                emailed_team.insert(email.clone());
                ctx.jobs
                    .enqueue_in_tx(
                        &mut tx,
                        "send_alert_email",
                        json!({
                            "to": email,
                            "subject": format!("[Down] {title}"),
                            "headline": title,
                            "body": format!("{body_md}\nPost an update or mark it resolved from the link below."),
                            "cta_label": "Post status update",
                            "cta_url": respond_url,
                            "footer_link_label": "View incident",
                            "footer_link_url": view_url,
                        }),
                    )
                    .await?;
            }

            // Confirmed public subscribers receive one clear outage email with an unsubscribe link.
            let subscribers: Vec<(String, String)> =
                sqlx::query_as("SELECT id, email FROM subscribers WHERE confirmed = 1")
                    .fetch_all(&mut *tx)
                    .await?;
            for (sub_id, email) in subscribers {
                if emailed_team.contains(&email) {
                    continue;
                }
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
                            "subject": format!("[Outage] {title}"),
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
        }
        MonitorIncidentEffect::MarkRecovering => {
            mark_open_incidents_recovering_in_tx(&mut tx, &monitor.id, &now).await?;
        }
        MonitorIncidentEffect::ClearRecovery => {
            clear_open_incidents_recovery_in_tx(&mut tx, &monitor.id).await?;
        }
        MonitorIncidentEffect::AutoResolveOpenIncidents => {
            let probe_kind = ProbeType::parse(&monitor.probe_type);
            let code_note = status_code
                .map(|c| format!("{} {c}", probe_kind.code_prefix()))
                .unwrap_or_else(|| "OK".to_string());
            resolve_open_incidents_in_tx(
                ctx,
                &mut tx,
                &monitor.id,
                &monitor.name,
                &format!(
                    "{} recovered with {code_note} in {latency_ms} ms.",
                    monitor.name
                ),
                &now,
            )
            .await?;
        }
        MonitorIncidentEffect::None => {}
    }

    tx.commit().await?;
    ctx.cache.delete(STATUS_SUMMARY_CACHE_KEY).await?;

    ctx.realtime.publish_json(
        STATUS_REALTIME_TOPIC,
        "status_update",
        &json!({
            "kind": "probe",
            "monitor_id": monitor.id,
            "monitor_name": monitor.name,
            "probe_type": ProbeType::parse(&monitor.probe_type).as_str(),
            "status": persisted_status,
            "status_code": status_code,
            "latency_ms": latency_ms,
            "checked_at": now,
        }),
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use slabs::prelude::id;

    #[tokio::test]
    async fn suppresses_auto_incident_during_active_maintenance() {
        let app = crate::test_app().await;
        let mon_id = id::new("mon");
        let maint_id = id::new("mnt");
        let now_dt = app.ctx.clock.now();
        let now = format_rfc3339(now_dt);
        let ends = format_rfc3339(now_dt + slabs::time::Duration::minutes(30));

        // Private loopback URL fails SSRF check cleanly without network access.
        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, method, expected_status, interval_secs, \
             position, status, consecutive_failures, enabled, created_by, created_at, updated_at) \
             VALUES (?, 'Internal API', 'internal-api', 'http://127.0.0.1:9', 'GET', 0, 60, 10.0, 'down', 1, 1, 'usr_1', ?, ?)",
        )
        .bind(&mon_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO maintenances (id, title, body_md, starts_at, ends_at, status, created_by, created_at, updated_at) \
             VALUES (?, 'Database upgrade', 'Planned upgrade.', ?, ?, 'in_progress', 'usr_1', ?, ?)",
        )
        .bind(&maint_id)
        .bind(&now)
        .bind(&ends)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.run_job_now("check_monitors", json!({ "monitor_id": mon_id }))
            .await;

        let (incidents,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM status_incidents WHERE monitor_id = ?")
                .bind(&mon_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(incidents, 0);
    }

    #[tokio::test]
    async fn auto_advances_scheduled_maintenance_and_scopes_suppression() {
        let app = crate::test_app().await;
        let now_dt = app.ctx.clock.now();
        let now = format_rfc3339(now_dt);
        let starts = format_rfc3339(now_dt + slabs::time::Duration::seconds(45));
        let ends = format_rfc3339(now_dt + slabs::time::Duration::minutes(15));

        for (mid, slug) in [("mon_scoped", "scoped"), ("mon_other", "other")] {
            sqlx::query(
                "INSERT INTO monitors (id, name, slug, url, position, status, enabled, created_by, created_at, updated_at) \
                 VALUES (?, ?, ?, 'https://example.com', 10.0, 'up', 1, 'usr_1', ?, ?)",
            )
            .bind(mid)
            .bind(slug)
            .bind(slug)
            .bind(&now)
            .bind(&now)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        }

        sqlx::query(
            "INSERT INTO maintenances (id, title, body_md, starts_at, ends_at, status, created_by, created_at, updated_at) \
             VALUES ('mnt_auto', 'Scoped upgrade', '', ?, ?, 'scheduled', 'usr_1', ?, ?)",
        )
        .bind(&starts)
        .bind(&ends)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO maintenance_monitors (maintenance_id, monitor_id) VALUES ('mnt_auto', 'mon_scoped')",
        )
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        // Within 1-minute lead: scoped monitor is suppressed, unrelated monitor is not.
        let mut tx = app.ctx.db.begin().await.unwrap();
        assert!(is_in_active_maintenance(&mut tx, "mon_scoped", now_dt)
            .await
            .unwrap());
        assert!(!is_in_active_maintenance(&mut tx, "mon_other", now_dt)
            .await
            .unwrap());
        tx.commit().await.unwrap();

        // Advance past starts_at -> auto-transitions to in_progress.
        app.advance_time(Duration::from_secs(60));
        assert_eq!(advance_maintenance_windows(&app.ctx).await.unwrap(), 1);
        let (st,): (String,) =
            sqlx::query_as("SELECT status FROM maintenances WHERE id = 'mnt_auto'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(st, "in_progress");

        // Advance past ends_at -> auto-transitions to completed.
        app.advance_time(Duration::from_secs(20 * 60));
        assert_eq!(advance_maintenance_windows(&app.ctx).await.unwrap(), 1);
        let (st2,): (String,) =
            sqlx::query_as("SELECT status FROM maintenances WHERE id = 'mnt_auto'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(st2, "completed");
    }

    #[tokio::test]
    async fn recovery_debounce_requires_five_minutes_before_ready() {
        let app = crate::test_app().await;
        let t0 = app.ctx.clock.now();
        let t0_str = format_rfc3339(t0);

        sqlx::query(
            "INSERT INTO monitors (id, name, slug, url, position, status, enabled, created_by, created_at, updated_at) \
             VALUES ('mon_deb', 'API', 'api', 'https://example.com', 10.0, 'down', 1, 'usr_1', ?, ?)",
        )
        .bind(&t0_str)
        .bind(&t0_str)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO status_incidents \
             (id, monitor_id, title, slug, severity, status, body_md, fingerprint, version, created_by, created_at, updated_at) \
             VALUES ('inc_deb', 'mon_deb', 'API is down', 'api-down', 'major', 'down', 'Down.', 'fp_deb', 1, 'usr_1', ?, ?)",
        )
        .bind(&t0_str)
        .bind(&t0_str)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let mut tx = app.ctx.db.begin().await.unwrap();
        mark_open_incidents_recovering_in_tx(&mut tx, "mon_deb", &t0_str)
            .await
            .unwrap();
        assert_eq!(
            open_incident_recovery_state_in_tx(
                &mut tx,
                "mon_deb",
                t0 + slabs::time::Duration::minutes(4)
            )
            .await
            .unwrap(),
            (true, false)
        );
        assert_eq!(
            open_incident_recovery_state_in_tx(
                &mut tx,
                "mon_deb",
                t0 + slabs::time::Duration::minutes(5)
            )
            .await
            .unwrap(),
            (true, true)
        );
        clear_open_incidents_recovery_in_tx(&mut tx, "mon_deb")
            .await
            .unwrap();
        assert_eq!(
            open_incident_recovery_state_in_tx(
                &mut tx,
                "mon_deb",
                t0 + slabs::time::Duration::minutes(10)
            )
            .await
            .unwrap(),
            (true, false)
        );
        tx.commit().await.unwrap();
    }

    #[tokio::test]
    async fn multi_service_incident_waits_for_all_affected_monitors_before_resolving() {
        let app = crate::test_app().await;
        let t0 = app.ctx.clock.now();
        let t0_str = format_rfc3339(t0);

        for (mid, slug, status) in [
            ("mon_multi_a", "multi-a", "up"),
            ("mon_multi_b", "multi-b", "down"),
        ] {
            sqlx::query(
                "INSERT INTO monitors (id, name, slug, url, position, status, enabled, created_by, created_at, updated_at) \
                 VALUES (?, ?, ?, 'https://example.com', 10.0, ?, 1, 'usr_1', ?, ?)",
            )
            .bind(mid)
            .bind(slug)
            .bind(slug)
            .bind(status)
            .bind(&t0_str)
            .bind(&t0_str)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        }

        sqlx::query(
            "INSERT INTO status_incidents \
             (id, monitor_id, title, slug, severity, status, body_md, fingerprint, version, created_by, created_at, updated_at) \
             VALUES ('inc_multi', 'mon_multi_a', 'Shared outage', 'shared-outage', 'major', 'down', 'Both down.', 'fp_multi', 1, 'usr_1', ?, ?)",
        )
        .bind(&t0_str)
        .bind(&t0_str)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO incident_monitors (incident_id, monitor_id) \
             VALUES ('inc_multi', 'mon_multi_a'), ('inc_multi', 'mon_multi_b')",
        )
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        // Monitor A is up, but Monitor B is still down: must NOT mark recovering or auto-resolve.
        let mut tx = app.ctx.db.begin().await.unwrap();
        mark_open_incidents_recovering_in_tx(&mut tx, "mon_multi_a", &t0_str)
            .await
            .unwrap();
        assert_eq!(
            open_incident_recovery_state_in_tx(
                &mut tx,
                "mon_multi_a",
                t0 + slabs::time::Duration::minutes(10)
            )
            .await
            .unwrap(),
            (true, false)
        );
        let resolved_early = resolve_open_incidents_in_tx(
            &app.ctx,
            &mut tx,
            "mon_multi_a",
            "multi-a",
            "Recovered",
            &t0_str,
        )
        .await
        .unwrap();
        assert_eq!(resolved_early, 0);

        // Once Monitor B is also up, recovery debounce starts and resolves cleanly.
        sqlx::query("UPDATE monitors SET status = 'up' WHERE id = 'mon_multi_b'")
            .execute(&mut *tx)
            .await
            .unwrap();
        mark_open_incidents_recovering_in_tx(&mut tx, "mon_multi_b", &t0_str)
            .await
            .unwrap();
        assert_eq!(
            open_incident_recovery_state_in_tx(
                &mut tx,
                "mon_multi_b",
                t0 + slabs::time::Duration::minutes(5)
            )
            .await
            .unwrap(),
            (true, true)
        );
        let resolved_now = resolve_open_incidents_in_tx(
            &app.ctx,
            &mut tx,
            "mon_multi_b",
            "multi-b",
            "Recovered",
            &format_rfc3339(t0 + slabs::time::Duration::minutes(5)),
        )
        .await
        .unwrap();
        assert_eq!(resolved_now, 1);
        tx.commit().await.unwrap();
    }
}
