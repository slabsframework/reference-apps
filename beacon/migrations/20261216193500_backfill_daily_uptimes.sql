-- Backfill daily_uptimes from historical check_results so upgraded deployments
-- display full 30-day uptime bars immediately without waiting for daily pruning.
INSERT INTO daily_uptimes (monitor_id, day, up_checks, total_checks, updated_at)
SELECT
    monitor_id,
    substr(checked_at, 1, 10) AS day,
    SUM(CASE WHEN status = 'up' THEN 1 ELSE 0 END) AS up_checks,
    COUNT(*) AS total_checks,
    MAX(checked_at) AS updated_at
FROM check_results
GROUP BY monitor_id, substr(checked_at, 1, 10)
ON CONFLICT(monitor_id, day) DO UPDATE SET
    up_checks = MAX(daily_uptimes.up_checks, excluded.up_checks),
    total_checks = MAX(daily_uptimes.total_checks, excluded.total_checks),
    updated_at = MAX(daily_uptimes.updated_at, excluded.updated_at);
