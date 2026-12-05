use chrono::SecondsFormat;
use serde_json::{json, Value};
use slabs::prelude::*;
use std::time::Duration;

pub fn job() -> JobDef {
    JobDef::new("prune_checks", handle)
        .queue("maintenance")
        .summary("Delete monitor check results older than 30 days")
}

pub fn schedule() -> ScheduleDef {
    ScheduleDef::every(Duration::from_secs(86_400), "prune_checks", json!({}))
}

async fn handle(ctx: AppCtx, _payload: Value) -> SlabResult<()> {
    let cutoff =
        (ctx.clock.now() - chrono::Duration::days(30)).to_rfc3339_opts(SecondsFormat::Micros, true);

    let res = sqlx::query("DELETE FROM check_results WHERE checked_at < ?")
        .bind(&cutoff)
        .execute(ctx.db.writer())
        .await?;

    tracing::info!(
        deleted = res.rows_affected(),
        cutoff = %cutoff,
        "pruned expired check results"
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use slabs::prelude::id;
    use std::time::Duration;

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
}
