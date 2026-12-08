use serde::{Deserialize, Serialize};
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::STATUS_SUMMARY_CACHE_KEY;

const STATUS_CACHE_TTL_SECS: i64 = 15;
pub const RECENT_CHECKS_LIMIT: usize = 60;

fn default_interval_secs() -> i64 {
    60
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorSummary {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub url: String,
    #[serde(default = "default_interval_secs")]
    pub interval_secs: i64,
    pub status: String,
    pub last_status_code: Option<i64>,
    pub last_latency_ms: Option<i64>,
    pub last_checked_at: Option<String>,
    #[serde(default)]
    pub recent_statuses: Vec<String>,
    #[serde(default)]
    pub recent_checked_at: Vec<String>,
}

#[derive(Debug, sqlx::FromRow)]
struct MonitorRow {
    id: String,
    name: String,
    slug: String,
    url: String,
    interval_secs: i64,
    status: String,
    last_status_code: Option<i64>,
    last_latency_ms: Option<i64>,
    last_checked_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ActiveIncident {
    pub id: String,
    pub title: String,
    pub slug: String,
    pub severity: String,
    pub status: String,
    #[serde(default)]
    pub acknowledged_at: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusSnapshot {
    pub overall_status: String,
    pub overall_label: String,
    pub generated_at: String,
    pub monitors: Vec<MonitorSummary>,
    pub active_incidents: Vec<ActiveIncident>,
}

pub struct SnapshotStats {
    pub up_count: usize,
    pub total_count: usize,
    pub avg_latency: Option<i64>,
}

pub fn summarize_snapshot(snapshot: &StatusSnapshot) -> SnapshotStats {
    let up_count = snapshot
        .monitors
        .iter()
        .filter(|m| m.status == "up")
        .count();
    let total_count = snapshot.monitors.len();
    let latencies: Vec<i64> = snapshot
        .monitors
        .iter()
        .filter_map(|m| m.last_latency_ms)
        .collect();
    let avg_latency = if latencies.is_empty() {
        None
    } else {
        let sum: i64 = latencies.iter().copied().sum();
        i64::try_from(latencies.len()).ok().map(|n| sum / n)
    };
    SnapshotStats {
        up_count,
        total_count,
        avg_latency,
    }
}

pub fn empty_snapshot(ctx: &AppCtx) -> StatusSnapshot {
    StatusSnapshot {
        overall_status: "operational".to_string(),
        overall_label: "All systems operational".to_string(),
        generated_at: ctx.clock.now_rfc3339(),
        monitors: Vec::new(),
        active_incidents: Vec::new(),
    }
}

pub async fn load_or_build_snapshot(
    ctx: &AppCtx,
    organization_id: &str,
) -> SlabResult<StatusSnapshot> {
    let scoped_cache = ctx.scoped(organization_id).cache;
    if let Some(cached) = scoped_cache
        .get_json::<StatusSnapshot>(STATUS_SUMMARY_CACHE_KEY)
        .await?
    {
        return Ok(cached);
    }

    let monitor_rows: Vec<MonitorRow> = sqlx::query_as(
        "SELECT id, name, slug, url, interval_secs, status, last_status_code, last_latency_ms, last_checked_at
         FROM monitors
         WHERE organization_id = ? AND enabled = 1
         ORDER BY position ASC, id ASC",
    )
    .bind(organization_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let mut monitors = Vec::with_capacity(monitor_rows.len());
    for row in monitor_rows {
        let mut history: Vec<(String, String)> = sqlx::query_as(
            "SELECT status, checked_at
             FROM check_results
             WHERE monitor_id = ?
             ORDER BY id DESC
             LIMIT 60",
        )
        .bind(&row.id)
        .fetch_all(ctx.db.reader())
        .await?;
        history.reverse();
        let mut recent_statuses = Vec::with_capacity(history.len());
        let mut recent_checked_at = Vec::with_capacity(history.len());
        for (status, checked_at) in history {
            recent_statuses.push(status);
            recent_checked_at.push(checked_at);
        }
        monitors.push(MonitorSummary {
            id: row.id,
            name: row.name,
            slug: row.slug,
            url: row.url,
            interval_secs: row.interval_secs,
            status: row.status,
            last_status_code: row.last_status_code,
            last_latency_ms: row.last_latency_ms,
            last_checked_at: row.last_checked_at,
            recent_statuses,
            recent_checked_at,
        });
    }

    let active_incidents: Vec<ActiveIncident> = sqlx::query_as(
        "SELECT id, title, slug, severity, status, acknowledged_at, created_at
         FROM status_incidents
         WHERE organization_id = ? AND status != 'resolved'
         ORDER BY updated_at DESC, id DESC
         LIMIT 10",
    )
    .bind(organization_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let has_outage = monitors.iter().any(|m| m.status == "down")
        || active_incidents
            .iter()
            .any(|inc| inc.severity == "critical" || inc.severity == "major");
    let has_degraded =
        monitors.iter().any(|m| m.status == "degraded") || !active_incidents.is_empty();

    let (overall_status, overall_label) = if has_outage {
        ("major_outage".to_string(), "Major outage".to_string())
    } else if has_degraded {
        ("degraded".to_string(), "Degraded performance".to_string())
    } else {
        (
            "operational".to_string(),
            "All systems operational".to_string(),
        )
    };

    let snapshot = StatusSnapshot {
        overall_status,
        overall_label,
        generated_at: ctx.clock.now_rfc3339(),
        monitors,
        active_incidents,
    };

    scoped_cache
        .set_json(STATUS_SUMMARY_CACHE_KEY, &snapshot, STATUS_CACHE_TTL_SECS)
        .await?;

    Ok(snapshot)
}
