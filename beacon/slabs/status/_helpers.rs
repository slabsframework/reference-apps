use serde::{Deserialize, Serialize};
use slabs::prelude::*;
use std::collections::HashMap;
use time::{
    format_description::FormatItem, macros::format_description, Date, Duration, OffsetDateTime,
    UtcOffset,
};

use crate::discovered_slabs::_limits::STATUS_SUMMARY_CACHE_KEY;

const STATUS_CACHE_TTL_SECS: i64 = 15;
pub const RECENT_CHECKS_LIMIT: usize = 60;
pub const DAILY_UPTIME_DAYS: usize = 30;

const FMT_ISO_DAY: &[FormatItem<'static>] = format_description!("[year]-[month]-[day]");
const FMT_SHORT_DAY: &[FormatItem<'static>] =
    format_description!("[month repr:short] [day padding:none]");

fn default_interval_secs() -> i64 {
    60
}

fn default_probe_type() -> String {
    "http".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyUptimeDay {
    pub day: String,
    pub up_checks: i64,
    pub total_checks: i64,
}

impl DailyUptimeDay {
    #[must_use]
    pub fn uptime_fraction(&self) -> Option<f64> {
        if self.total_checks <= 0 {
            None
        } else {
            Some(self.up_checks as f64 / self.total_checks as f64)
        }
    }

    #[must_use]
    pub fn bar_tone(&self) -> &'static str {
        match self.uptime_fraction() {
            None => "empty",
            Some(f) if f >= 0.999 => "up",
            Some(f) if f >= 0.95 => "degraded",
            Some(_) => "down",
        }
    }

    #[must_use]
    pub fn display_date(&self, today_iso: &str) -> String {
        if self.day == today_iso {
            return "Today".to_string();
        }
        Date::parse(&self.day, FMT_ISO_DAY)
            .ok()
            .and_then(|d| d.format(FMT_SHORT_DAY).ok())
            .unwrap_or_else(|| self.day.clone())
    }

    #[must_use]
    pub fn detail_label(&self) -> String {
        let Some(fraction) = self.uptime_fraction() else {
            return "No data".to_string();
        };
        let pct = fraction * 100.0;
        if self.up_checks >= self.total_checks {
            return "100% uptime".to_string();
        }
        let down_mins = ((1.0 - fraction) * 24.0 * 60.0).round() as i64;
        let down_text = if down_mins <= 0 {
            "<1 min down".to_string()
        } else {
            format!("{down_mins} min down")
        };
        format!("{pct:.2}% uptime · {down_text}")
    }
}

#[must_use]
pub fn format_window_uptime_pct(days: &[DailyUptimeDay]) -> Option<String> {
    let mut up: i64 = 0;
    let mut total: i64 = 0;
    for d in days {
        up = up.saturating_add(d.up_checks);
        total = total.saturating_add(d.total_checks);
    }
    if total <= 0 {
        return None;
    }
    if up >= total {
        return Some("100%".to_string());
    }
    let pct = (up as f64 / total as f64) * 100.0;
    Some(format!("{pct:.2}%"))
}

pub fn render_daily_uptime_strip(days: &[DailyUptimeDay], today_iso: &str) -> Markup {
    let pct_label = format_window_uptime_pct(days);
    maud! {
        div class="space-y-1.5" {
            div class="uptime-strip" role="img" aria-label=(format!("{}-day uptime history", days.len())) {
                @for day in days {
                    @let tone = day.bar_tone();
                    @let date_label = day.display_date(today_iso);
                    @let detail = day.detail_label();
                    span
                        class=(format!("uptime-bar uptime-bar-{tone} bc-has-tooltip"))
                        tabindex="0"
                        aria-label=(format!("{date_label}: {detail}"))
                    {
                        span class="bc-uptime-tooltip" role="tooltip" {
                            span class="bc-uptime-tooltip-date" { (date_label) }
                            span class="bc-uptime-tooltip-detail" { (detail) }
                        }
                    }
                }
            }
            div class="flex items-center justify-between gap-2 text-[11px] font-mono text-muted-foreground" {
                span { (days.len()) " days ago" }
                span {
                    @if let Some(ref pct) = pct_label {
                        (pct) " uptime"
                    } @else {
                        "No data yet"
                    }
                }
                span { "Today" }
            }
        }
    }
}

pub async fn load_daily_uptime_series(
    reader: &sqlx::SqlitePool,
    monitor_id: &str,
    now: OffsetDateTime,
) -> SlabResult<Vec<DailyUptimeDay>> {
    let today = now.to_offset(UtcOffset::UTC).date();
    let span = i64::try_from(DAILY_UPTIME_DAYS.saturating_sub(1)).unwrap_or(29);
    let start_day = today - Duration::days(span);
    let start_iso = start_day
        .format(FMT_ISO_DAY)
        .unwrap_or_else(|_| "1970-01-01".to_string());

    let rows: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT day, up_checks, total_checks \
         FROM daily_uptimes \
         WHERE monitor_id = ? AND day >= ? \
         ORDER BY day ASC",
    )
    .bind(monitor_id)
    .bind(&start_iso)
    .fetch_all(reader)
    .await?;

    let mut by_day: HashMap<String, (i64, i64)> = HashMap::with_capacity(rows.len());
    for (day, up, total) in rows {
        by_day.insert(day, (up, total));
    }

    let mut out = Vec::with_capacity(DAILY_UPTIME_DAYS);
    for offset in 0..DAILY_UPTIME_DAYS {
        let d = start_day + Duration::days(i64::try_from(offset).unwrap_or(0));
        let iso = d
            .format(FMT_ISO_DAY)
            .unwrap_or_else(|_| "1970-01-01".to_string());
        let (up_checks, total_checks) = by_day.get(&iso).copied().unwrap_or((0, 0));
        out.push(DailyUptimeDay {
            day: iso,
            up_checks,
            total_checks,
        });
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorSummary {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub url: String,
    #[serde(default = "default_probe_type")]
    pub probe_type: String,
    #[serde(default = "default_interval_secs")]
    pub interval_secs: i64,
    pub status: String,
    pub last_status_code: Option<i64>,
    pub last_latency_ms: Option<i64>,
    pub last_checked_at: Option<String>,
    #[serde(default)]
    pub under_maintenance: bool,
    #[serde(default)]
    pub recent_statuses: Vec<String>,
    #[serde(default)]
    pub recent_checked_at: Vec<String>,
    #[serde(default)]
    pub daily_uptimes: Vec<DailyUptimeDay>,
}

#[derive(Debug, sqlx::FromRow)]
struct MonitorRow {
    id: String,
    name: String,
    slug: String,
    url: String,
    probe_type: String,
    interval_secs: i64,
    status: String,
    last_status_code: Option<i64>,
    last_latency_ms: Option<i64>,
    last_checked_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveIncident {
    pub id: String,
    pub title: String,
    pub slug: String,
    pub status: String,
    pub body_md: String,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub monitor_names: Vec<String>,
}

#[derive(Debug, sqlx::FromRow)]
struct ActiveIncidentRow {
    id: String,
    monitor_id: Option<String>,
    title: String,
    slug: String,
    status: String,
    body_md: String,
    created_at: String,
    updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveMaintenance {
    pub id: String,
    pub title: String,
    pub body_md: String,
    pub starts_at: String,
    pub ends_at: String,
    pub status: String,
    #[serde(default)]
    pub monitor_ids: Vec<String>,
    #[serde(default)]
    pub monitor_names: Vec<String>,
}

#[derive(Debug, sqlx::FromRow)]
struct ActiveMaintenanceRow {
    id: String,
    title: String,
    body_md: String,
    starts_at: String,
    ends_at: String,
    status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusSnapshot {
    pub overall_status: String,
    pub overall_label: String,
    pub generated_at: String,
    pub monitors: Vec<MonitorSummary>,
    pub active_incidents: Vec<ActiveIncident>,
    #[serde(default)]
    pub active_maintenances: Vec<ActiveMaintenance>,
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

pub async fn load_or_build_snapshot(ctx: &AppCtx) -> SlabResult<StatusSnapshot> {
    if let Some(cached) = ctx
        .cache
        .get_json::<StatusSnapshot>(STATUS_SUMMARY_CACHE_KEY)
        .await?
    {
        return Ok(cached);
    }

    let now_dt = ctx.clock.now();
    let monitor_rows: Vec<MonitorRow> = sqlx::query_as(
        "SELECT id, name, slug, url, probe_type, interval_secs, status, last_status_code, last_latency_ms, last_checked_at \
         FROM monitors \
         WHERE enabled = 1 \
         ORDER BY position ASC, id ASC",
    )
    .fetch_all(ctx.db.reader())
    .await?;

    let monitor_name_by_id: HashMap<String, String> = monitor_rows
        .iter()
        .map(|m| (m.id.clone(), m.name.clone()))
        .collect();

    let maintenance_rows: Vec<ActiveMaintenanceRow> = sqlx::query_as(
        "SELECT id, title, body_md, starts_at, ends_at, status \
         FROM maintenances \
         WHERE status IN ('scheduled', 'in_progress') \
         ORDER BY starts_at ASC, id ASC \
         LIMIT 10",
    )
    .fetch_all(ctx.db.reader())
    .await?;

    let mut active_maintenances = Vec::with_capacity(maintenance_rows.len());
    let mut global_in_progress_maint = false;
    let mut scoped_in_progress_monitors = std::collections::HashSet::new();

    for m in maintenance_rows {
        let scoped: Vec<(String,)> =
            sqlx::query_as("SELECT monitor_id FROM maintenance_monitors WHERE maintenance_id = ?")
                .bind(&m.id)
                .fetch_all(ctx.db.reader())
                .await?;
        let monitor_ids: Vec<String> = scoped.into_iter().map(|(id,)| id).collect();
        let monitor_names: Vec<String> = monitor_ids
            .iter()
            .filter_map(|id| monitor_name_by_id.get(id).cloned())
            .collect();
        if m.status == "in_progress" {
            if monitor_ids.is_empty() {
                global_in_progress_maint = true;
            } else {
                for mid in &monitor_ids {
                    scoped_in_progress_monitors.insert(mid.clone());
                }
            }
        }
        active_maintenances.push(ActiveMaintenance {
            id: m.id,
            title: m.title,
            body_md: m.body_md,
            starts_at: m.starts_at,
            ends_at: m.ends_at,
            status: m.status,
            monitor_ids,
            monitor_names,
        });
    }

    let mut monitors = Vec::with_capacity(monitor_rows.len());
    for row in monitor_rows {
        let mut history: Vec<(String, String)> = sqlx::query_as(
            "SELECT status, checked_at \
             FROM check_results \
             WHERE monitor_id = ? \
             ORDER BY id DESC \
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
        let daily_uptimes = load_daily_uptime_series(ctx.db.reader(), &row.id, now_dt).await?;
        let under_maintenance =
            global_in_progress_maint || scoped_in_progress_monitors.contains(&row.id);

        monitors.push(MonitorSummary {
            id: row.id,
            name: row.name,
            slug: row.slug,
            url: row.url,
            probe_type: row.probe_type,
            interval_secs: row.interval_secs,
            status: row.status,
            last_status_code: row.last_status_code,
            last_latency_ms: row.last_latency_ms,
            last_checked_at: row.last_checked_at,
            under_maintenance,
            recent_statuses,
            recent_checked_at,
            daily_uptimes,
        });
    }

    let incident_rows: Vec<ActiveIncidentRow> = sqlx::query_as(
        "SELECT id, monitor_id, title, slug, status, body_md, created_at, updated_at \
         FROM status_incidents \
         WHERE status != 'resolved' \
         ORDER BY updated_at DESC, id DESC \
         LIMIT 10",
    )
    .fetch_all(ctx.db.reader())
    .await?;

    let mut active_incidents = Vec::with_capacity(incident_rows.len());
    for inc in incident_rows {
        let linked: Vec<(String,)> =
            sqlx::query_as("SELECT monitor_id FROM incident_monitors WHERE incident_id = ?")
                .bind(&inc.id)
                .fetch_all(ctx.db.reader())
                .await?;
        let mut names: Vec<String> = linked
            .into_iter()
            .filter_map(|(mid,)| monitor_name_by_id.get(&mid).cloned())
            .collect();
        if names.is_empty() {
            if let Some(ref mid) = inc.monitor_id {
                if let Some(name) = monitor_name_by_id.get(mid) {
                    names.push(name.clone());
                }
            }
        }
        active_incidents.push(ActiveIncident {
            id: inc.id,
            title: inc.title,
            slug: inc.slug,
            status: inc.status,
            body_md: inc.body_md,
            created_at: inc.created_at,
            updated_at: inc.updated_at,
            monitor_names: names,
        });
    }

    let in_maintenance = active_maintenances
        .iter()
        .any(|m| m.status == "in_progress");
    let has_outage = monitors
        .iter()
        .any(|m| !m.under_maintenance && m.status == "down")
        || active_incidents.iter().any(|inc| inc.status == "down");
    let has_degraded = monitors
        .iter()
        .any(|m| !m.under_maintenance && m.status == "degraded")
        || active_incidents.iter().any(|inc| inc.status == "degraded");

    let (overall_status, overall_label) = if has_outage {
        ("major_outage".to_string(), "Service outage".to_string())
    } else if in_maintenance {
        (
            "maintenance".to_string(),
            "Maintenance in progress".to_string(),
        )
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
        generated_at: format_rfc3339(now_dt),
        monitors,
        active_incidents,
        active_maintenances,
    };

    ctx.cache
        .set_json(STATUS_SUMMARY_CACHE_KEY, &snapshot, STATUS_CACHE_TTL_SECS)
        .await?;

    Ok(snapshot)
}

#[must_use]
pub fn statuspage_indicator(overall_status: &str) -> &'static str {
    match overall_status {
        "major_outage" => "major",
        "degraded" => "minor",
        "maintenance" => "maintenance",
        _ => "none",
    }
}

#[must_use]
pub fn statuspage_component_status(status: &str, under_maintenance: bool) -> &'static str {
    if under_maintenance {
        return "under_maintenance";
    }
    match status {
        "down" => "major_outage",
        "degraded" => "degraded_performance",
        _ => "operational",
    }
}

#[must_use]
pub fn statuspage_page_and_status(
    brand: &crate::discovered_slabs::_layout::Brand,
    snapshot: &StatusSnapshot,
    base_url: &str,
) -> (serde_json::Value, serde_json::Value) {
    let page = serde_json::json!({
        "id": "default",
        "name": brand.site_name,
        "url": base_url,
        "time_zone": "Etc/UTC",
        "updated_at": snapshot.generated_at,
    });
    let status = serde_json::json!({
        "indicator": statuspage_indicator(&snapshot.overall_status),
        "description": snapshot.overall_label,
    });
    (page, status)
}
