use serde_json::{json, Value};
use slabs::prelude::*;
use std::time::Duration;

pub fn job() -> JobDef {
    JobDef::new("prune_checks", handle)
        .queue("maintenance")
        .summary(
        "Roll up daily uptime and prune old green checks (24h), failed checks (30d), stale subscribers, and bug attachments",
    )
}

pub fn schedule() -> ScheduleDef {
    ScheduleDef::every(Duration::from_secs(86_400), "prune_checks", json!({})).skip_if_running()
}

const SUCCESS_RETENTION_HOURS: i64 = 24;
const FAILURE_RETENTION_DAYS: i64 = 30;
const FAILURE_RETENTION_LIMIT: i64 = 20_000;
const UNCONFIRMED_SUBSCRIBER_RETENTION_DAYS: i64 = 7;
const BUG_ATTACHMENT_RETENTION_DAYS: u64 = 30;
const BUG_ATTACHMENT_PURGE_BATCH: i64 = 500;

/// Framework housekeeping already trims `slabs_audit_log`, `slabs_mail_outbox`, and
/// `slabs_webhook_deliveries` (`SLABS_*_RETENTION_DAYS`), so this job only covers Beacon's tables.
async fn handle(ctx: AppCtx, _payload: Value) -> SlabResult<()> {
    let now = ctx.clock.now();
    let now_rfc3339 = format_rfc3339(now);
    let success_cutoff =
        format_rfc3339(now - slabs::time::Duration::hours(SUCCESS_RETENTION_HOURS));
    let failure_cutoff = format_rfc3339(now - slabs::time::Duration::days(FAILURE_RETENTION_DAYS));
    let subscriber_cutoff =
        format_rfc3339(now - slabs::time::Duration::days(UNCONFIRMED_SUBSCRIBER_RETENTION_DAYS));

    let mut tx = ctx.db.begin().await?;

    // Backfill daily uptime rows for any older checks not yet rolled up before pruning green rows.
    sqlx::query(
        "INSERT OR IGNORE INTO daily_uptimes (monitor_id, day, up_checks, total_checks, updated_at) \
         SELECT monitor_id, \
                substr(checked_at, 1, 10) AS day, \
                SUM(CASE WHEN status = 'up' THEN 1 ELSE 0 END) AS up_checks, \
                COUNT(*) AS total_checks, \
                ? \
         FROM check_results \
         WHERE checked_at < ? \
         GROUP BY monitor_id, substr(checked_at, 1, 10)",
    )
    .bind(&now_rfc3339)
    .bind(&success_cutoff)
    .execute(&mut *tx)
    .await?;

    let pruned_successes =
        sqlx::query("DELETE FROM check_results WHERE status = 'up' AND checked_at < ?")
            .bind(&success_cutoff)
            .execute(&mut *tx)
            .await?;

    let cap_cutoff: Option<(String,)> = sqlx::query_as(
        "SELECT checked_at FROM check_results \
         WHERE status != 'up' \
         ORDER BY checked_at DESC \
         LIMIT 1 OFFSET ?",
    )
    .bind(FAILURE_RETENTION_LIMIT)
    .fetch_optional(&mut *tx)
    .await?;

    let effective_failure_cutoff = match cap_cutoff {
        Some((cap_ts,)) if cap_ts > failure_cutoff => cap_ts,
        _ => failure_cutoff,
    };

    let pruned_failures =
        sqlx::query("DELETE FROM check_results WHERE status != 'up' AND checked_at < ?")
            .bind(&effective_failure_cutoff)
            .execute(&mut *tx)
            .await?;

    let unconfirmed_subscribers =
        sqlx::query("DELETE FROM subscribers WHERE confirmed = 0 AND created_at < ?")
            .bind(&subscriber_cutoff)
            .execute(&mut *tx)
            .await?;
    tx.commit().await?;

    let bug_blobs = ctx
        .storage
        .purge_scoped_older_than(
            "bug_report",
            BUG_ATTACHMENT_RETENTION_DAYS,
            BUG_ATTACHMENT_PURGE_BATCH,
        )
        .await?;

    tracing::info!(
        pruned_successes = pruned_successes.rows_affected(),
        pruned_failures = pruned_failures.rows_affected(),
        unconfirmed_subscribers = unconfirmed_subscribers.rows_affected(),
        bug_blobs,
        "pruned expired Beacon records"
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use slabs::prelude::id;
    use std::time::Duration;

    #[test]
    fn schedule_skips_a_tick_while_a_prune_is_queued_or_running() {
        assert!(super::schedule().skip_if_running);
    }

    #[tokio::test]
    async fn prunes_green_checks_after_24h_and_keeps_failures_for_30_days() {
        let app = crate::test_app().await;
        let monitor_id = id::new("mon");
        let old_green_id = id::new("chk");
        let old_red_id = id::new("chk");
        let fresh_green_id = id::new("chk");
        let t0 = app.ctx.clock.now_rfc3339();

        sqlx::query(
            "INSERT INTO monitors
                (id, name, slug, url, method, expected_status, interval_secs,
                 auth_header_enc, heartbeat_secret_enc, position, status,
                 consecutive_failures, enabled, created_by, created_at, updated_at)
             VALUES (?, 'Core API', 'core-api', 'https://example.com', 'GET', 200, 60,
                     NULL, NULL, 1.0, 'up', 0, 1, 'usr_admin', ?, ?)",
        )
        .bind(&monitor_id)
        .bind(&t0)
        .bind(&t0)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO check_results
                (id, monitor_id, status, status_code, latency_ms, error_message, checked_at)
             VALUES (?, ?, 'up', 200, 42, NULL, ?),
                    (?, ?, 'down', 502, 120, 'HTTP 502', ?)",
        )
        .bind(&old_green_id)
        .bind(&monitor_id)
        .bind(&t0)
        .bind(&old_red_id)
        .bind(&monitor_id)
        .bind(&t0)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        // Advance 48 hours: green check should be rolled up and pruned, failed check kept.
        app.advance_time(Duration::from_secs(48 * 3600));
        let t1 = app.ctx.clock.now_rfc3339();

        sqlx::query(
            "INSERT INTO check_results
                (id, monitor_id, status, status_code, latency_ms, error_message, checked_at)
             VALUES (?, ?, 'up', 200, 35, NULL, ?)",
        )
        .bind(&fresh_green_id)
        .bind(&monitor_id)
        .bind(&t1)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.run_job_now("prune_checks", json!({})).await;

        let remaining: Vec<(String,)> =
            sqlx::query_as("SELECT id FROM check_results WHERE monitor_id = ? ORDER BY checked_at")
                .bind(&monitor_id)
                .fetch_all(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(remaining.len(), 2);
        assert_eq!(remaining[0].0, old_red_id);
        assert_eq!(remaining[1].0, fresh_green_id);

        // Daily uptime row was backfilled before pruning the green check.
        let (up_checks, total_checks): (i64, i64) = sqlx::query_as(
            "SELECT up_checks, total_checks FROM daily_uptimes WHERE monitor_id = ? AND day = ?",
        )
        .bind(&monitor_id)
        .bind(&t0[..10])
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!((up_checks, total_checks), (1, 2));

        // Advance 31 more days: old failed check is now pruned too.
        app.advance_time(Duration::from_secs(31 * 86_400));
        app.ctx
            .jobs
            .enqueue("prune_checks", json!({}))
            .await
            .unwrap();
        assert_eq!(app.drain_jobs().await, 1);

        slabs::test::eventually(Duration::from_secs(2), || async {
            let stats = app.ctx.jobs.stats().await.unwrap();
            stats.pending == 0 && stats.completed >= 1
        })
        .await;

        let after_30d: Vec<(String,)> =
            sqlx::query_as("SELECT id FROM check_results WHERE monitor_id = ?")
                .bind(&monitor_id)
                .fetch_all(app.ctx.db.reader())
                .await
                .unwrap();
        assert!(after_30d.is_empty());
    }

    #[tokio::test]
    async fn prunes_unconfirmed_subscribers_and_old_bug_blobs() {
        let app = crate::test_app().await;
        let t0 = app.ctx.clock.now_rfc3339();

        let blob = app
            .ctx
            .storage
            .put_scoped(
                "bug_report",
                "shot.png",
                Some("image/png"),
                b"\x89PNG\r\n\x1a\n1234",
            )
            .await
            .unwrap();
        sqlx::query("UPDATE slabs_blobs SET created_at = ? WHERE id = ?")
            .bind(&t0)
            .bind(&blob.id)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();

        sqlx::query(
            "INSERT INTO subscribers (id, email, confirmed, created_at)
             VALUES ('sub_old_unconf', 'ghost@example.com', 0, ?),
                    ('sub_old_conf', 'kept@example.com', 1, ?)",
        )
        .bind(&t0)
        .bind(&t0)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.advance_time(Duration::from_secs(31 * 86_400));
        app.run_job_now("prune_checks", json!({})).await;

        assert!(app
            .ctx
            .storage
            .get_scoped(&blob.id, Some("bug_report"))
            .await
            .unwrap()
            .is_none());

        let remaining_subs: Vec<(String,)> =
            sqlx::query_as("SELECT id FROM subscribers ORDER BY id")
                .fetch_all(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(remaining_subs, vec![("sub_old_conf".to_string(),)]);
    }
}
