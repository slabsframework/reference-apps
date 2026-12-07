use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde::Serialize;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{
    format_timestamp, icon_chevron_left, icon_chevron_right, status_badge,
};

/// One check-history row. The same markup is used for the initial page, older
/// pages, and the row a manual check prepends, so the responsive layout stays
/// consistent whichever path inserted it.
pub fn check_result_row(
    checked_at: &str,
    status: &str,
    status_code: Option<i64>,
    latency_ms: i64,
    detail: &str,
) -> Markup {
    maud! {
        tr {
            td class="bc-check-when text-xs" {
                (format_timestamp(checked_at))
            }
            td class="bc-check-status" {
                (status_badge(status))
            }
            td class="bc-check-http font-mono" {
                @if let Some(code) = status_code {
                    (code)
                } @else {
                    "N/A"
                }
            }
            td class="bc-check-latency font-mono" {
                (latency_ms) " ms"
            }
            td class="bc-check-detail text-xs text-muted-foreground" title=(detail) {
                (detail)
            }
        }
    }
}

pub const CHART_BUCKETS: usize = 60;
const CHART_BUCKETS_I64: i64 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeWindow {
    Hour1,
    Hours4,
    Hours12,
    Hours24,
    Week1,
}

impl TimeWindow {
    pub const ALL: [Self; 5] = [
        Self::Hour1,
        Self::Hours4,
        Self::Hours12,
        Self::Hours24,
        Self::Week1,
    ];

    #[must_use]
    pub fn from_query(raw: Option<&str>) -> Self {
        match raw.map(str::trim).unwrap_or_default() {
            "4h" => Self::Hours4,
            "12h" => Self::Hours12,
            "24h" | "1d" => Self::Hours24,
            "1w" | "7d" | "week" => Self::Week1,
            _ => Self::Hour1,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Hour1 => "1h",
            Self::Hours4 => "4h",
            Self::Hours12 => "12h",
            Self::Hours24 => "24h",
            Self::Week1 => "1w",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        self.as_str()
    }

    #[must_use]
    pub const fn long_label(self) -> &'static str {
        match self {
            Self::Hour1 => "1 hour",
            Self::Hours4 => "4 hours",
            Self::Hours12 => "12 hours",
            Self::Hours24 => "24 hours",
            Self::Week1 => "1 week",
        }
    }

    #[must_use]
    pub const fn recent_phrase(self) -> &'static str {
        match self {
            Self::Hour1 => "last hour",
            Self::Hours4 => "last 4 hours",
            Self::Hours12 => "last 12 hours",
            Self::Hours24 => "last 24 hours",
            Self::Week1 => "last week",
        }
    }

    #[must_use]
    pub const fn secs(self) -> i64 {
        match self {
            Self::Hour1 => 3_600,
            Self::Hours4 => 14_400,
            Self::Hours12 => 43_200,
            Self::Hours24 => 86_400,
            Self::Week1 => 604_800,
        }
    }

    #[must_use]
    pub const fn bucket_secs(self) -> i64 {
        self.secs() / CHART_BUCKETS_I64
    }

    #[must_use]
    pub const fn is_default(self) -> bool {
        matches!(self, Self::Hour1)
    }
}

#[derive(Debug, Clone)]
pub struct TimeWindowBounds {
    pub window: TimeWindow,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub is_live: bool,
    pub start_rfc3339: String,
    pub end_exclusive_rfc3339: Option<String>,
    pub prev_to: i64,
    pub next_to: Option<Option<i64>>,
}

impl TimeWindowBounds {
    #[must_use]
    pub fn resolve(now: DateTime<Utc>, window: TimeWindow, to_param: Option<i64>) -> Self {
        let now_secs = now.timestamp();
        let window_secs = window.secs();
        let resolved_end_secs = to_param.filter(|&ts| ts >= 0 && ts < now_secs);
        let is_live = resolved_end_secs.is_none();
        let end_secs = resolved_end_secs.unwrap_or(now_secs);
        let start_secs = end_secs.saturating_sub(window_secs);

        let start = DateTime::from_timestamp(start_secs, 0).unwrap_or(DateTime::<Utc>::UNIX_EPOCH);
        let end = if is_live {
            now
        } else {
            DateTime::from_timestamp(end_secs, 0).unwrap_or(now)
        };
        let start_rfc3339 = start.to_rfc3339_opts(SecondsFormat::Micros, true);
        let end_exclusive_rfc3339 = if is_live {
            None
        } else {
            Some(end.to_rfc3339_opts(SecondsFormat::Micros, true))
        };
        let prev_to = start_secs;
        let next_to = if is_live {
            None
        } else {
            let stepped = end_secs.saturating_add(window_secs);
            if stepped >= now_secs {
                Some(None)
            } else {
                Some(Some(stepped))
            }
        };

        Self {
            window,
            start,
            end,
            is_live,
            start_rfc3339,
            end_exclusive_rfc3339,
            prev_to,
            next_to,
        }
    }

    #[must_use]
    pub fn format_range_summary(&self) -> String {
        if self.is_live {
            return format!("Check results from the {}.", self.window.recent_phrase());
        }
        if self.start.date_naive() == self.end.date_naive() {
            format!(
                "Showing checks from {} to {}.",
                self.start.format("%b %-d, %Y · %H:%M UTC"),
                self.end.format("%H:%M UTC"),
            )
        } else {
            format!(
                "Showing checks from {} to {}.",
                self.start.format("%b %-d, %Y · %H:%M UTC"),
                self.end.format("%b %-d, %Y · %H:%M UTC"),
            )
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct LatencyPoint {
    pub checked_at: String,
    pub latency_ms: i64,
    pub max_latency_ms: i64,
    pub check_count: i64,
    pub status: String,
}

#[derive(Debug, Clone)]
pub struct LatencyBucket {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub check_count: i64,
    pub latency_sum: i64,
    pub avg_latency_ms: i64,
    pub max_latency_ms: i64,
    pub worst_severity: i64,
    pub latest_checked_at: Option<String>,
}

impl LatencyBucket {
    #[must_use]
    pub const fn status_str(&self) -> &'static str {
        match self.worst_severity {
            3 => "down",
            2 => "degraded",
            _ => "up",
        }
    }

    #[must_use]
    pub const fn status_label(&self) -> &'static str {
        match self.worst_severity {
            3 => "Outage",
            2 => "Degraded",
            _ => "Operational",
        }
    }
}

#[derive(Debug, Clone)]
pub struct LatencyChartData {
    pub buckets: Vec<LatencyBucket>,
    pub max_latency_ms: i64,
    pub total_checks: i64,
}

impl LatencyChartData {
    #[must_use]
    pub fn to_points(&self) -> Vec<LatencyPoint> {
        self.buckets
            .iter()
            .filter(|b| b.check_count > 0)
            .map(|b| LatencyPoint {
                checked_at: b
                    .latest_checked_at
                    .clone()
                    .unwrap_or_else(|| b.end.to_rfc3339_opts(SecondsFormat::Secs, true)),
                latency_ms: b.avg_latency_ms,
                max_latency_ms: b.max_latency_ms,
                check_count: b.check_count,
                status: b.status_str().to_string(),
            })
            .collect()
    }
}

#[derive(Debug, sqlx::FromRow)]
struct BucketQueryRow {
    buckets_ago: Option<i64>,
    check_count: i64,
    latency_sum: Option<i64>,
    max_latency_ms: Option<i64>,
    worst_severity: Option<i64>,
    latest_checked_at: Option<String>,
}

pub async fn load_latency_buckets(
    pool: &sqlx::SqlitePool,
    monitor_id: &str,
    bounds: &TimeWindowBounds,
) -> SlabResult<LatencyChartData> {
    let bucket_secs = bounds.window.bucket_secs().max(1);
    let anchor_ts = if bounds.is_live {
        bounds.end.timestamp()
    } else {
        bounds.end.timestamp().saturating_sub(1)
    };

    let rows: Vec<BucketQueryRow> = sqlx::query_as(
        "SELECT \
             CAST((? - unixepoch(checked_at)) / ? AS INTEGER) AS buckets_ago, \
             COUNT(*) AS check_count, \
             SUM(latency_ms) AS latency_sum, \
             MAX(latency_ms) AS max_latency_ms, \
             MAX(CASE status WHEN 'down' THEN 3 WHEN 'degraded' THEN 2 ELSE 1 END) AS worst_severity, \
             MAX(checked_at) AS latest_checked_at \
         FROM check_results \
         WHERE monitor_id = ? \
           AND checked_at >= ? \
           AND (? IS NULL OR checked_at < ?) \
         GROUP BY buckets_ago",
    )
    .bind(anchor_ts)
    .bind(bucket_secs)
    .bind(monitor_id)
    .bind(&bounds.start_rfc3339)
    .bind(&bounds.end_exclusive_rfc3339)
    .bind(&bounds.end_exclusive_rfc3339)
    .fetch_all(pool)
    .await?;

    let mut buckets = Vec::with_capacity(CHART_BUCKETS);
    for idx in 0..CHART_BUCKETS {
        let idx_i64 = i64::try_from(idx).unwrap_or(0);
        let b_start = bounds.start + Duration::seconds(bucket_secs.saturating_mul(idx_i64));
        let b_end = if idx + 1 == CHART_BUCKETS {
            bounds.end
        } else {
            bounds.start + Duration::seconds(bucket_secs.saturating_mul(idx_i64 + 1))
        };
        buckets.push(LatencyBucket {
            start: b_start,
            end: b_end,
            check_count: 0,
            latency_sum: 0,
            avg_latency_ms: 0,
            max_latency_ms: 0,
            worst_severity: 0,
            latest_checked_at: None,
        });
    }

    let mut total_checks: i64 = 0;
    for row in rows {
        let Some(raw_ago) = row.buckets_ago else {
            continue;
        };
        let clamped_ago = raw_ago.clamp(0, CHART_BUCKETS_I64 - 1);
        let idx_i64 = (CHART_BUCKETS_I64 - 1) - clamped_ago;
        let Ok(idx) = usize::try_from(idx_i64) else {
            continue;
        };
        if let Some(bucket) = buckets.get_mut(idx) {
            bucket.check_count = bucket.check_count.saturating_add(row.check_count);
            bucket.latency_sum = bucket
                .latency_sum
                .saturating_add(row.latency_sum.unwrap_or(0));
            bucket.max_latency_ms = bucket.max_latency_ms.max(row.max_latency_ms.unwrap_or(0));
            bucket.worst_severity = bucket.worst_severity.max(row.worst_severity.unwrap_or(1));
            if let Some(latest) = row.latest_checked_at {
                let replace = bucket
                    .latest_checked_at
                    .as_deref()
                    .is_none_or(|cur| latest.as_str() > cur);
                if replace {
                    bucket.latest_checked_at = Some(latest);
                }
            }
            total_checks = total_checks.saturating_add(row.check_count);
        }
    }

    let mut max_latency_ms: i64 = 1;
    for bucket in &mut buckets {
        if bucket.check_count > 0 {
            let avg = (bucket.latency_sum + (bucket.check_count / 2)) / bucket.check_count;
            bucket.avg_latency_ms = avg.max(0);
            max_latency_ms = max_latency_ms.max(bucket.avg_latency_ms);
        }
    }

    Ok(LatencyChartData {
        buckets,
        max_latency_ms,
        total_checks,
    })
}

#[must_use]
pub fn build_monitor_href(
    monitor_id: &str,
    window: TimeWindow,
    to: Option<i64>,
    cursor: Option<&str>,
    limit: Option<i64>,
) -> String {
    let base = crate::routes::monitors::show_monitor(monitor_id);
    let mut params = Vec::new();
    if !window.is_default() {
        params.push(format!("window={}", window.as_str()));
    }
    if let Some(ts) = to {
        params.push(format!("to={ts}"));
    }
    if let Some(cur) = cursor.filter(|s| !s.is_empty()) {
        params.push(format!("cursor={cur}"));
    }
    if let Some(lim) = limit {
        params.push(format!("limit={lim}"));
    }
    if params.is_empty() {
        base
    } else {
        format!("{base}?{}", params.join("&"))
    }
}

#[must_use]
pub fn run_check_now_href(monitor_id: &str, window: TimeWindow) -> String {
    let base = crate::routes::monitors::run_check_now(monitor_id);
    if window.is_default() {
        base
    } else {
        format!("{base}?window={}", window.as_str())
    }
}

#[must_use]
pub fn render_run_check_button(monitor_id: &str, window: TimeWindow, oob: bool) -> Markup {
    maud! {
        button
            id="monitor-run-check-btn"
            type="button"
            class="btn btn-sm"
            hx-post=(run_check_now_href(monitor_id, window))
            hx-target="#latest-check-result"
            hx-swap="innerHTML"
            hx-swap-oob=[oob.then_some("outerHTML")]
        {
            "Run check now"
        }
    }
}

fn format_bucket_tooltip(bucket: &LatencyBucket) -> String {
    if bucket.check_count == 0 {
        return format!(
            "{} · No checks",
            bucket.start.format("%b %-d, %Y · %H:%M UTC")
        );
    }
    if bucket.check_count == 1 {
        let ts = bucket
            .latest_checked_at
            .as_deref()
            .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or(bucket.start);
        return format!(
            "{} · {} ms ({})",
            ts.format("%b %-d, %Y · %H:%M UTC"),
            bucket.avg_latency_ms,
            bucket.status_label()
        );
    }
    let range = if bucket.start.date_naive() == bucket.end.date_naive() {
        format!(
            "{} to {}",
            bucket.start.format("%b %-d, %Y · %H:%M UTC"),
            bucket.end.format("%H:%M UTC")
        )
    } else {
        format!(
            "{} to {}",
            bucket.start.format("%b %-d %H:%M UTC"),
            bucket.end.format("%b %-d %H:%M UTC")
        )
    };
    format!(
        "{range} · avg {} ms, max {} ms · {} checks ({})",
        bucket.avg_latency_ms,
        bucket.max_latency_ms,
        bucket.check_count,
        bucket.status_label()
    )
}

fn render_latency_axis(bounds: &TimeWindowBounds) -> Markup {
    let window_secs = bounds.window.secs();
    let ticks = [
        bounds.start,
        bounds.start + Duration::seconds(window_secs / 4),
        bounds.start + Duration::seconds(window_secs / 2),
        bounds.start + Duration::seconds((window_secs * 3) / 4),
        bounds.end,
    ];
    let multi_day = bounds.start.date_naive() != bounds.end.date_naive() || window_secs >= 86_400;

    maud! {
        div class="sparkline-axis" aria-label="Latency timeline" {
            @for (idx, dt) in ticks.iter().enumerate() {
                @let is_first = idx == 0;
                @let is_last = idx == 4;
                @let is_minor = idx == 1 || idx == 3;
                @let cls = if is_minor {
                    "sparkline-axis-tick sparkline-axis-minor"
                } else {
                    "sparkline-axis-tick"
                };
                @let label = if bounds.window == TimeWindow::Week1 {
                    if is_last {
                        dt.format("%b %-d UTC").to_string()
                    } else {
                        dt.format("%b %-d").to_string()
                    }
                } else if multi_day {
                    if is_last {
                        dt.format("%b %-d %H:%M UTC").to_string()
                    } else {
                        dt.format("%b %-d %H:%M").to_string()
                    }
                } else if is_first || is_last {
                    dt.format("%H:%M UTC").to_string()
                } else {
                    dt.format("%H:%M").to_string()
                };
                @let iso = dt.to_rfc3339_opts(SecondsFormat::Secs, true);
                @let full = dt.format("%b %-d, %Y · %H:%M UTC").to_string();
                time class=(cls) datetime=(iso) title=(full) { (label) }
            }
        }
    }
}

#[must_use]
pub fn render_latency_chart(
    monitor_id: &str,
    bounds: &TimeWindowBounds,
    chart: &LatencyChartData,
    oob: bool,
) -> Markup {
    let prev_href = build_monitor_href(monitor_id, bounds.window, Some(bounds.prev_to), None, None);
    let prev_label = format!("Previous {}", bounds.window.long_label());
    let next_label = format!("Next {}", bounds.window.long_label());

    maud! {
        div
            id="monitor-latency-chart"
            class="sparkline-shell"
            hx-swap-oob=[oob.then_some("outerHTML")]
        {
            a
                href=(prev_href)
                hx-get=(prev_href)
                hx-target="#monitor-history-card"
                hx-swap="outerHTML"
                hx-push-url="true"
                class="sparkline-nav-btn"
                aria-label=(prev_label)
                title=(prev_label)
            {
                (icon_chevron_left("h-4 w-4"))
            }

            div class="sparkline-plot" {
                @if chart.total_checks == 0 {
                    div class="sparkline-empty" aria-label="Latency sparkline" {
                        p class="text-xs text-muted-foreground text-center px-2" {
                            @if bounds.is_live {
                                "No checks recorded in the " (bounds.window.recent_phrase()) "."
                            } @else {
                                "No checks recorded in this time window."
                            }
                        }
                    }
                } @else {
                    div class="sparkline-grid" aria-label="Latency sparkline" {
                        @for bucket in &chart.buckets {
                            @let tooltip = format_bucket_tooltip(bucket);
                            @if bucket.check_count == 0 {
                                div class="sparkline-col sparkline-col-empty" title=(tooltip) {}
                            } @else {
                                @let pct = ((bucket.avg_latency_ms.max(0) * 100) / chart.max_latency_ms).clamp(12, 100);
                                @let height_cls = match pct {
                                    0..=20 => "spark-h-1",
                                    21..=32 => "spark-h-2",
                                    33..=45 => "spark-h-3",
                                    46..=58 => "spark-h-4",
                                    59..=70 => "spark-h-5",
                                    71..=82 => "spark-h-6",
                                    83..=92 => "spark-h-7",
                                    _ => "spark-h-8",
                                };
                                @let tone_cls = match bucket.status_str() {
                                    "up" => "uptime-bar-up",
                                    "degraded" => "uptime-bar-degraded",
                                    _ => "uptime-bar-down",
                                };
                                @let bar_cls = format!("sparkline-col {tone_cls} {height_cls}");
                                div class=(bar_cls) title=(tooltip) {}
                            }
                        }
                    }
                }
                (render_latency_axis(bounds))
            }

            @if let Some(next_to) = bounds.next_to {
                @let next_href = build_monitor_href(monitor_id, bounds.window, next_to, None, None);
                a
                    href=(next_href)
                    hx-get=(next_href)
                    hx-target="#monitor-history-card"
                    hx-swap="outerHTML"
                    hx-push-url="true"
                    class="sparkline-nav-btn"
                    aria-label=(next_label)
                    title=(next_label)
                {
                    (icon_chevron_right("h-4 w-4"))
                }
            } @else {
                button
                    type="button"
                    disabled
                    class="sparkline-nav-btn"
                    aria-label=(next_label)
                    title="Showing the latest window"
                {
                    (icon_chevron_right("h-4 w-4"))
                }
            }
        }
    }
}

pub fn toggle_action_url(monitor_id: &str, from: Option<&str>) -> String {
    let base = crate::routes::monitors::toggle_monitor(monitor_id);
    match from {
        Some("list") => format!("{base}?from=list"),
        Some("show") => format!("{base}?from=show"),
        _ => base,
    }
}

pub fn toggle_monitor_form(monitor_id: &str, enabled: i64, from: Option<&str>) -> Markup {
    let paused = enabled == 0;
    let action = toggle_action_url(monitor_id, from);
    let label = if paused { "Resume" } else { "Pause" };
    let pressed = if paused { "true" } else { "false" };

    maud! {
        form
            method="post"
            action=(action)
            hx-post=(action)
            hx-swap="outerHTML"
            class="inline"
        {
            button
                type="submit"
                class="btn-outline btn-sm"
                aria-pressed=(pressed)
            {
                (label)
            }
        }
    }
}

pub fn paused_badge(monitor_id: &str, enabled: i64, oob: bool) -> Markup {
    let id = format!("monitor-paused-badge-{monitor_id}");
    maud! {
        span
            id=(id)
            class="empty:hidden"
            hx-swap-oob=[if oob { Some("outerHTML") } else { None }]
        {
            @if enabled == 0 {
                span class="status-pill pill-pending" { "Paused" }
            }
        }
    }
}

/// Validate and normalize an optional monitor `Authorization` header value.
///
/// Rejects control characters (`\r`, `\n`, `\0`), values over 512 bytes, and
/// arbitrary non-authorization header names when a colon-separated `Name: Value`
/// form is supplied.
pub fn parse_monitor_auth_header(raw: &str) -> SlabResult<(&'static str, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(SlabError::validation(
            "auth_header",
            "authorization header cannot be empty",
        ));
    }
    if trimmed.len() > 512 {
        return Err(SlabError::validation(
            "auth_header",
            "authorization header must be 512 bytes or fewer",
        ));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(SlabError::validation(
            "auth_header",
            "authorization header cannot contain control characters",
        ));
    }
    if let Some((name, val)) = trimmed.split_once(':') {
        let lower_name = name.trim().to_ascii_lowercase();
        let val = val.trim();
        if val.is_empty() {
            return Err(SlabError::validation(
                "auth_header",
                "authorization header value cannot be empty",
            ));
        }
        let allowed_name: &'static str = match lower_name.as_str() {
            "authorization" => "authorization",
            "x-api-key" => "x-api-key",
            _ => {
                return Err(SlabError::validation(
                    "auth_header",
                    "only Authorization or X-Api-Key headers are allowed",
                ));
            }
        };
        return Ok((allowed_name, val.to_string()));
    }
    Ok(("authorization", trimmed.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_monitor_auth_header_restricts_header_names_and_length() {
        assert_eq!(
            parse_monitor_auth_header("Bearer secret-123").unwrap(),
            ("authorization", "Bearer secret-123".to_string())
        );
        assert_eq!(
            parse_monitor_auth_header("X-Api-Key: k_live_999").unwrap(),
            ("x-api-key", "k_live_999".to_string())
        );
        assert!(parse_monitor_auth_header("Host: evil.example").is_err());
        assert!(parse_monitor_auth_header("User-Agent: spoof").is_err());
        assert!(parse_monitor_auth_header("Bearer foo\r\nX-Evil: 1").is_err());
        assert!(parse_monitor_auth_header(&"a".repeat(513)).is_err());
    }
}
