use chrono::SecondsFormat;
use serde_json::{json, Value};
use slabs::prelude::*;
use std::time::Duration;

pub fn job() -> JobDef {
    JobDef::new("prune_checks", handle)
        .queue("maintenance")
        .summary(
        "Prune old check results, stale unconfirmed subscribers, and old bug report attachments",
    )
}

pub fn schedule() -> ScheduleDef {
    ScheduleDef::every(Duration::from_secs(86_400), "prune_checks", json!({})).skip_if_running()
}

const CHECK_RETENTION_DAYS: i64 = 30;
const UNCONFIRMED_SUBSCRIBER_RETENTION_DAYS: i64 = 7;
const BUG_ATTACHMENT_RETENTION_DAYS: u64 = 30;
const BUG_ATTACHMENT_PURGE_BATCH: i64 = 500;

/// Framework housekeeping already trims `slabs_audit_log`, `slabs_mail_outbox`, and
/// `slabs_webhook_deliveries` (`SLABS_*_RETENTION_DAYS`), so this job only covers Beacon's tables.
async fn handle(ctx: AppCtx, _payload: Value) -> SlabResult<()> {
    let now = ctx.clock.now();
    let check_cutoff = (now - chrono::Duration::days(CHECK_RETENTION_DAYS))
        .to_rfc3339_opts(SecondsFormat::Micros, true);
    let subscriber_cutoff = (now - chrono::Duration::days(UNCONFIRMED_SUBSCRIBER_RETENTION_DAYS))
        .to_rfc3339_opts(SecondsFormat::Micros, true);

    let mut tx = ctx.db.begin().await?;
    let checks = sqlx::query("DELETE FROM check_results WHERE checked_at < ?")
        .bind(&check_cutoff)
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
        checks = checks.rows_affected(),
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
    async fn prunes_checks_older_than_30_days_using_injectable_clock_and_eventually() {
        let app = crate::test_app().await;
        let monitor_id = id::new("mon");
        let old_check_id = id::new("chk");
        let fresh_check_id = id::new("chk");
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
             VALUES (?, ?, 'up', 200, 42, NULL, ?)",
        )
        .bind(&old_check_id)
        .bind(&monitor_id)
        .bind(&t0)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        // Advance injectable clock by 31 days and insert a fresh check result
        app.advance_time(Duration::from_secs(31 * 86_400));
        let t1 = app.ctx.clock.now_rfc3339();

        sqlx::query(
            "INSERT INTO check_results
                (id, monitor_id, status, status_code, latency_ms, error_message, checked_at)
             VALUES (?, ?, 'up', 200, 35, NULL, ?)",
        )
        .bind(&fresh_check_id)
        .bind(&monitor_id)
        .bind(&t1)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        app.run_job_now("prune_checks", json!({})).await;

        let remaining: Vec<(String,)> =
            sqlx::query_as("SELECT id FROM check_results WHERE monitor_id = ?")
                .bind(&monitor_id)
                .fetch_all(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].0, fresh_check_id);

        // Verify slabs::test::eventually with background job drain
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
            "INSERT INTO subscribers (id, organization_id, email, confirmed, created_at)
             VALUES ('sub_old_unconf', 'org_beacon', 'ghost@example.com', 0, ?),
                    ('sub_old_conf', 'org_beacon', 'kept@example.com', 1, ?)",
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
