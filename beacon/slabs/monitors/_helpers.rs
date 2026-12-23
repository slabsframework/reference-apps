use serde::Serialize;
use slabs::prelude::*;
use time::{
    format_description::{well_known::Rfc3339, FormatItem},
    macros::format_description,
    Duration, OffsetDateTime, UtcOffset,
};

const FMT_FULL_UTC: &[FormatItem<'static>] =
    format_description!("[month repr:short] [day padding:none], [year] · [hour]:[minute] UTC");
const FMT_HM_UTC: &[FormatItem<'static>] = format_description!("[hour]:[minute] UTC");
const FMT_HM: &[FormatItem<'static>] = format_description!("[hour]:[minute]");
const FMT_MD_HM_UTC: &[FormatItem<'static>] =
    format_description!("[month repr:short] [day padding:none] [hour]:[minute] UTC");
const FMT_MD_HM: &[FormatItem<'static>] =
    format_description!("[month repr:short] [day padding:none] [hour]:[minute]");
const FMT_MD_UTC: &[FormatItem<'static>] =
    format_description!("[month repr:short] [day padding:none] UTC");
const FMT_MD: &[FormatItem<'static>] = format_description!("[month repr:short] [day padding:none]");
const FMT_RFC3339_SECS: &[FormatItem<'static>] =
    format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]Z");

fn fmt_utc(dt: OffsetDateTime, fmt: &[FormatItem<'static>]) -> String {
    dt.to_offset(UtcOffset::UTC)
        .format(fmt)
        .unwrap_or_else(|_| format_rfc3339(dt))
}

use crate::discovered_slabs::_layout::{
    format_short_timestamp, format_timestamp, icon_chevron_left, icon_chevron_right, status_badge,
};

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CheckLogEntry {
    pub status: String,
    pub status_code: Option<i64>,
    pub latency_ms: i64,
    pub error_message: Option<String>,
    pub response_snippet: Option<String>,
    pub checked_at: String,
}

impl CheckLogEntry {
    fn is_plain_healthy(&self) -> bool {
        self.status == "up"
            && self
                .error_message
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            && self
                .response_snippet
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
    }
}

#[derive(Debug)]
pub enum CheckLogItem<'a> {
    Single {
        check: &'a CheckLogEntry,
        recovered: bool,
    },
    HealthyRun {
        checks: &'a [CheckLogEntry],
        min_latency_ms: i64,
        max_latency_ms: i64,
    },
}

/// Fold consecutive healthy checks (newest-first) into expandable runs while
/// keeping the latest check, every non-healthy check, and the first healthy
/// check right after an outage expanded by default.
#[must_use]
pub fn fold_check_rows(checks: &[CheckLogEntry]) -> Vec<CheckLogItem<'_>> {
    let mut out = Vec::new();
    let mut rest = checks;
    let mut at_head = true;

    while let Some((first, tail)) = rest.split_first() {
        if !first.is_plain_healthy() {
            out.push(CheckLogItem::Single {
                check: first,
                recovered: false,
            });
            rest = tail;
            at_head = false;
            continue;
        }

        let run_len = rest.iter().take_while(|chk| chk.is_plain_healthy()).count();
        let (mut run, after) = rest.split_at(run_len);
        let follows_unhealthy = after.first().is_some_and(|c| !c.is_plain_healthy());

        if at_head {
            if let Some((latest, remaining)) = run.split_first() {
                let recovered = follows_unhealthy && remaining.is_empty();
                out.push(CheckLogItem::Single {
                    check: latest,
                    recovered,
                });
                run = remaining;
            }
        }

        let recovery_check = if follows_unhealthy {
            if let Some((oldest_in_run, remaining)) = run.split_last() {
                run = remaining;
                Some(oldest_in_run)
            } else {
                None
            }
        } else {
            None
        };

        if let Some((head, others)) = run.split_first().filter(|(_, o)| !o.is_empty()) {
            let mut min_latency_ms = head.latency_ms;
            let mut max_latency_ms = head.latency_ms;
            for chk in others {
                min_latency_ms = min_latency_ms.min(chk.latency_ms);
                max_latency_ms = max_latency_ms.max(chk.latency_ms);
            }
            out.push(CheckLogItem::HealthyRun {
                checks: run,
                min_latency_ms,
                max_latency_ms,
            });
        } else {
            for chk in run {
                out.push(CheckLogItem::Single {
                    check: chk,
                    recovered: false,
                });
            }
        }

        if let Some(chk) = recovery_check {
            out.push(CheckLogItem::Single {
                check: chk,
                recovered: true,
            });
        }

        rest = after;
        at_head = false;
    }

    out
}

pub fn render_check_log_item(item: &CheckLogItem<'_>) -> Markup {
    match item {
        CheckLogItem::Single { check, recovered } => {
            let detail = match check.error_message.as_deref() {
                Some(msg) if !msg.trim().is_empty() => msg,
                _ if *recovered => "Recovered",
                _ => "OK",
            };
            check_result_row(
                &check.checked_at,
                &check.status,
                check.status_code,
                check.latency_ms,
                detail,
                check.response_snippet.as_deref(),
            )
        }
        CheckLogItem::HealthyRun {
            checks,
            min_latency_ms,
            max_latency_ms,
        } => {
            let newest = checks
                .first()
                .map(|c| c.checked_at.as_str())
                .unwrap_or_default();
            let oldest = checks
                .last()
                .map(|c| c.checked_at.as_str())
                .unwrap_or_default();
            let latency_label = if min_latency_ms == max_latency_ms {
                format!("{min_latency_ms} ms")
            } else {
                format!("{min_latency_ms} to {max_latency_ms} ms")
            };
            maud! {
                tr class="bc-check-run-row" {
                    td colspan="5" class="bc-check-run-cell" {
                        details class="bc-check-run" data-check-run="" {
                            summary class="bc-check-run-summary" {
                                span class="bc-check-run-lead" {
                                    span class="bc-check-run-chevron" aria-hidden="true" {
                                        (icon_chevron_right("h-3.5 w-3.5"))
                                    }
                                    span class="beacon-dot beacon-dot-up" aria-hidden="true" {}
                                    span class="bc-check-run-count" { (checks.len()) " healthy checks" }
                                }
                                span class="bc-check-run-range" {
                                    (format_short_timestamp(oldest))
                                    " to "
                                    (format_short_timestamp(newest))
                                }
                                span class="bc-check-run-latency font-mono" { (latency_label) }
                            }
                            div class="bc-check-run-items" {
                                @for chk in *checks {
                                    div class="bc-check-run-item" {
                                        span class="bc-check-run-item-when text-xs" {
                                            (format_timestamp(&chk.checked_at))
                                        }
                                        span class="bc-check-run-item-meta font-mono text-xs text-muted-foreground" {
                                            @if let Some(code) = chk.status_code {
                                                span { (code) }
                                            } @else {
                                                span { "N/A" }
                                            }
                                            span class="bc-inline-meta-sep" aria-hidden="true" { "·" }
                                            span { (chk.latency_ms) " ms" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// One check-history row. The same markup is used for the initial page, older
/// pages, and the row a manual check prepends, so the responsive layout stays
/// consistent whichever path inserted it.
pub fn check_result_row(
    checked_at: &str,
    status: &str,
    status_code: Option<i64>,
    latency_ms: i64,
    detail: &str,
    response_snippet: Option<&str>,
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
                span { (detail) }
                @if let Some(snippet) = response_snippet.filter(|s| !s.trim().is_empty()) {
                    details class="mt-1.5" {
                        summary class="cursor-pointer text-xs font-medium text-foreground hover:underline select-none" {
                            "View response"
                        }
                        div class="mt-1.5 space-y-1.5" {
                            div class="flex justify-end" {
                                button
                                    type="button"
                                    class="btn-outline btn-sm text-xs"
                                    data-copy-text=(snippet)
                                    data-copied-label="Copied"
                                { "Copy" }
                            }
                            pre class="rounded-md bg-background border border-border p-2.5 text-xs font-mono text-foreground whitespace-pre-wrap break-all max-h-60 overflow-auto" {
                                code { (snippet) }
                            }
                        }
                    }
                }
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
    pub start: OffsetDateTime,
    pub end: OffsetDateTime,
    pub is_live: bool,
    pub start_rfc3339: String,
    pub end_exclusive_rfc3339: Option<String>,
    pub prev_to: i64,
    pub next_to: Option<Option<i64>>,
}

impl TimeWindowBounds {
    #[must_use]
    pub fn resolve(now: OffsetDateTime, window: TimeWindow, to_param: Option<i64>) -> Self {
        let now_secs = now.unix_timestamp();
        let window_secs = window.secs();
        let resolved_end_secs = to_param.filter(|&ts| ts >= 0 && ts < now_secs);
        let is_live = resolved_end_secs.is_none();
        let end_secs = resolved_end_secs.unwrap_or(now_secs);
        let start_secs = end_secs.saturating_sub(window_secs);

        let start =
            OffsetDateTime::from_unix_timestamp(start_secs).unwrap_or(OffsetDateTime::UNIX_EPOCH);
        let end = if is_live {
            now
        } else {
            OffsetDateTime::from_unix_timestamp(end_secs).unwrap_or(now)
        };
        let start_rfc3339 = format_rfc3339(start);
        let end_exclusive_rfc3339 = if is_live {
            None
        } else {
            Some(format_rfc3339(end))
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
        if self.start.date() == self.end.date() {
            format!(
                "Showing checks from {} to {}.",
                fmt_utc(self.start, FMT_FULL_UTC),
                fmt_utc(self.end, FMT_HM_UTC),
            )
        } else {
            format!(
                "Showing checks from {} to {}.",
                fmt_utc(self.start, FMT_FULL_UTC),
                fmt_utc(self.end, FMT_FULL_UTC),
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
    pub start: OffsetDateTime,
    pub end: OffsetDateTime,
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
                    .unwrap_or_else(|| fmt_utc(b.end, FMT_RFC3339_SECS)),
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
        bounds.end.unix_timestamp()
    } else {
        bounds.end.unix_timestamp().saturating_sub(1)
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
        return format!("{} · No checks", fmt_utc(bucket.start, FMT_FULL_UTC));
    }
    if bucket.check_count == 1 {
        let ts = bucket
            .latest_checked_at
            .as_deref()
            .and_then(|raw| OffsetDateTime::parse(raw, &Rfc3339).ok())
            .map(|dt| dt.to_offset(UtcOffset::UTC))
            .unwrap_or(bucket.start);
        return format!(
            "{} · {} ms ({})",
            fmt_utc(ts, FMT_FULL_UTC),
            bucket.avg_latency_ms,
            bucket.status_label()
        );
    }
    let range = if bucket.start.date() == bucket.end.date() {
        format!(
            "{} to {}",
            fmt_utc(bucket.start, FMT_FULL_UTC),
            fmt_utc(bucket.end, FMT_HM_UTC)
        )
    } else {
        format!(
            "{} to {}",
            fmt_utc(bucket.start, FMT_MD_HM_UTC),
            fmt_utc(bucket.end, FMT_MD_HM_UTC)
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
    let multi_day = bounds.start.date() != bounds.end.date() || window_secs >= 86_400;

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
                        fmt_utc(*dt, FMT_MD_UTC)
                    } else {
                        fmt_utc(*dt, FMT_MD)
                    }
                } else if multi_day {
                    if is_last {
                        fmt_utc(*dt, FMT_MD_HM_UTC)
                    } else {
                        fmt_utc(*dt, FMT_MD_HM)
                    }
                } else if is_first || is_last {
                    fmt_utc(*dt, FMT_HM_UTC)
                } else {
                    fmt_utc(*dt, FMT_HM)
                };
                @let iso = fmt_utc(*dt, FMT_RFC3339_SECS);
                @let full = fmt_utc(*dt, FMT_FULL_UTC);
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
    let button_cls = if paused {
        "btn-success btn-sm"
    } else {
        "btn-warning btn-sm"
    };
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
                class=(button_cls)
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

/// Check whether an HTTP status code is healthy. `expected_status == 0` accepts any 2xx response.
#[must_use]
pub const fn status_matches(code: i64, expected_status: i64) -> bool {
    if expected_status == 0 {
        code >= 200 && code <= 299
    } else {
        code == expected_status
    }
}

/// Format an expected status code for human display (`2xx` when unset / `0`).
#[must_use]
pub fn format_expected_status(expected_status: i64) -> String {
    if expected_status == 0 {
        "2xx".to_string()
    } else {
        expected_status.to_string()
    }
}

/// Derive a clean display name from a monitor URL when the user only pastes a URL.
#[must_use]
pub fn infer_name_from_url(raw_url: &str) -> String {
    let trimmed = raw_url.trim();
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    let host_port = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(without_scheme);
    let host = host_port.split(':').next().unwrap_or(host_port);
    let clean_host = host.strip_prefix("www.").unwrap_or(host);
    if clean_host.is_empty() {
        return "Website".to_string();
    }
    let parts: Vec<&str> = clean_host.split('.').collect();
    if parts.len() == 2 {
        if let Some(first_part) = parts.first() {
            let mut chars = first_part.chars();
            if let Some(first) = chars.next() {
                return format!("{}{}", first.to_uppercase(), chars.as_str());
            }
        }
    }
    clean_host.to_string()
}

/// Normalize a pasted URL, defaulting bare hostnames like `example.com` to `https://example.com`.
#[must_use]
pub fn normalize_monitor_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("https://")
        || trimmed.starts_with("http://")
        || trimmed.contains("://")
    {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    }
}

/// Upsert a monitor's daily uptime counter for the UTC calendar day of `now_rfc3339`.
pub async fn record_daily_uptime_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    monitor_id: &str,
    is_up: bool,
    now_rfc3339: &str,
) -> SlabResult<()> {
    let day = now_rfc3339.get(..10).unwrap_or(now_rfc3339);
    let up_inc: i64 = i64::from(is_up);
    sqlx::query(
        "INSERT INTO daily_uptimes (monitor_id, day, up_checks, total_checks, updated_at) \
         VALUES (?, ?, ?, 1, ?) \
         ON CONFLICT(monitor_id, day) DO UPDATE SET \
             up_checks = daily_uptimes.up_checks + excluded.up_checks, \
             total_checks = daily_uptimes.total_checks + 1, \
             updated_at = excluded.updated_at",
    )
    .bind(monitor_id)
    .bind(day)
    .bind(up_inc)
    .bind(now_rfc3339)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Automatically start scheduled maintenance windows whose `starts_at` has passed
/// and complete active windows whose `ends_at` has passed.
pub async fn advance_maintenance_windows(ctx: &AppCtx) -> SlabResult<u64> {
    let now = ctx.clock.now_rfc3339();
    let mut tx = ctx.db.begin().await?;
    let started = sqlx::query(
        "UPDATE maintenances \
         SET status = 'in_progress', updated_at = ? \
         WHERE status = 'scheduled' AND starts_at <= ? AND ends_at > ?",
    )
    .bind(&now)
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?
    .rows_affected();

    let completed = sqlx::query(
        "UPDATE maintenances \
         SET status = 'completed', updated_at = ? \
         WHERE status IN ('scheduled', 'in_progress') AND ends_at <= ?",
    )
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?
    .rows_affected();

    tx.commit().await?;

    let changed = started.saturating_add(completed);
    if changed > 0 {
        ctx.cache
            .delete(crate::discovered_slabs::_limits::STATUS_SUMMARY_CACHE_KEY)
            .await?;
    }
    Ok(changed)
}

/// Return true when an active or imminent (within 1 minute) maintenance window
/// applies to `monitor_id` (either global or scoped to that monitor).
pub async fn is_in_active_maintenance(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    monitor_id: &str,
    now_dt: OffsetDateTime,
) -> SlabResult<bool> {
    use crate::discovered_slabs::_incident_state::MAINTENANCE_SUPPRESSION_LEAD_SECS;

    let now = format_rfc3339(now_dt);
    let lead = format_rfc3339(now_dt + Duration::seconds(MAINTENANCE_SUPPRESSION_LEAD_SECS));
    let (active,): (i64,) = sqlx::query_as(
        "SELECT EXISTS( \
             SELECT 1 FROM maintenances m \
             WHERE (m.status = 'in_progress' \
                    OR (m.status = 'scheduled' AND m.starts_at <= ? AND m.ends_at > ?)) \
               AND (NOT EXISTS (SELECT 1 FROM maintenance_monitors mm WHERE mm.maintenance_id = m.id) \
                    OR EXISTS (SELECT 1 FROM maintenance_monitors mm WHERE mm.maintenance_id = m.id AND mm.monitor_id = ?)) \
         )",
    )
    .bind(&lead)
    .bind(&now)
    .bind(monitor_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(active != 0)
}

/// Check whether `monitor_id` has an open incident and whether any open incident
/// whose affected monitors are ALL up has elapsed its recovery debounce timer.
pub async fn open_incident_recovery_state_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    monitor_id: &str,
    now_dt: OffsetDateTime,
) -> SlabResult<(bool, bool)> {
    use crate::discovered_slabs::_incident_state::RECOVERY_DEBOUNCE_SECS;

    let rows: Vec<(Option<String>, i64)> = sqlx::query_as(
        "SELECT recovery_started_at, \
                EXISTS( \
                    SELECT 1 FROM incident_monitors im2 \
                    JOIN monitors m2 ON m2.id = im2.monitor_id \
                    WHERE im2.incident_id = status_incidents.id \
                      AND m2.id != ? \
                      AND m2.status != 'up' \
                ) AS has_other_unhealthy \
         FROM status_incidents \
         WHERE status != 'resolved' \
           AND (monitor_id = ? \
                OR EXISTS (SELECT 1 FROM incident_monitors im WHERE im.incident_id = status_incidents.id AND im.monitor_id = ?))",
    )
    .bind(monitor_id)
    .bind(monitor_id)
    .bind(monitor_id)
    .fetch_all(&mut **tx)
    .await?;

    if rows.is_empty() {
        return Ok((false, false));
    }

    let recovery_ready = rows.iter().any(|(raw, has_other_unhealthy)| {
        *has_other_unhealthy == 0
            && raw
                .as_deref()
                .and_then(|ts| OffsetDateTime::parse(ts, &Rfc3339).ok())
                .is_some_and(|started| {
                    (now_dt.to_offset(UtcOffset::UTC) - started.to_offset(UtcOffset::UTC))
                        .whole_seconds()
                        >= RECOVERY_DEBOUNCE_SECS
                })
    });
    Ok((true, recovery_ready))
}

/// Start the recovery debounce clock on open incidents for `monitor_id` only when
/// every other monitor linked to that incident is already up.
pub async fn mark_open_incidents_recovering_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    monitor_id: &str,
    now: &str,
) -> SlabResult<()> {
    sqlx::query(
        "UPDATE status_incidents \
         SET recovery_started_at = COALESCE(recovery_started_at, ?) \
         WHERE status != 'resolved' \
           AND (monitor_id = ? \
                OR EXISTS (SELECT 1 FROM incident_monitors im WHERE im.incident_id = status_incidents.id AND im.monitor_id = ?)) \
           AND NOT EXISTS ( \
                SELECT 1 FROM incident_monitors im2 \
                JOIN monitors m2 ON m2.id = im2.monitor_id \
                WHERE im2.incident_id = status_incidents.id \
                  AND m2.id != ? \
                  AND m2.status != 'up' \
           )",
    )
    .bind(now)
    .bind(monitor_id)
    .bind(monitor_id)
    .bind(monitor_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Clear any pending recovery debounce clock when a check fails or maintenance starts.
pub async fn clear_open_incidents_recovery_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    monitor_id: &str,
) -> SlabResult<()> {
    sqlx::query(
        "UPDATE status_incidents \
         SET recovery_started_at = NULL \
         WHERE status != 'resolved' AND recovery_started_at IS NOT NULL \
           AND (monitor_id = ? \
                OR EXISTS (SELECT 1 FROM incident_monitors im WHERE im.incident_id = status_incidents.id AND im.monitor_id = ?))",
    )
    .bind(monitor_id)
    .bind(monitor_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Build a signed one-click email response URL for an incident (valid 24 hours).
pub fn signed_incident_respond_url(ctx: &AppCtx, incident_id: &str) -> SlabResult<String> {
    let base_url = ctx.public_base_url(None);
    ctx.auth.sign_absolute_url(
        &base_url,
        &crate::routes::incidents::signed_update_page(incident_id),
        std::time::Duration::from_secs(24 * 3600),
    )
}

/// Auto-resolve open incidents for `monitor_id`, append a recovery timeline entry,
/// send one calm recovery email with downtime duration, and dispatch `incident.resolved`.
pub async fn resolve_open_incidents_in_tx(
    ctx: &AppCtx,
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    monitor_id: &str,
    monitor_name: &str,
    recovery_note: &str,
    now: &str,
) -> SlabResult<usize> {
    use crate::discovered_slabs::_incident_state::{
        apply, IncidentCommand, IncidentSideEffect, IncidentSnapshot, IncidentStatus,
    };
    use crate::discovered_slabs::_limits::format_downtime_duration;

    #[derive(sqlx::FromRow)]
    struct OpenIncidentRow {
        id: String,
        title: String,
        status: String,
        acknowledged_at: Option<String>,
        resolved_at: Option<String>,
        created_at: String,
    }

    let open_incidents: Vec<OpenIncidentRow> = sqlx::query_as(
        "SELECT id, title, status, acknowledged_at, resolved_at, created_at \
             FROM status_incidents \
             WHERE status != 'resolved' \
               AND (monitor_id = ? \
                    OR EXISTS (SELECT 1 FROM incident_monitors im WHERE im.incident_id = status_incidents.id AND im.monitor_id = ?)) \
               AND NOT EXISTS ( \
                    SELECT 1 FROM incident_monitors im2 \
                    JOIN monitors m2 ON m2.id = im2.monitor_id \
                    WHERE im2.incident_id = status_incidents.id \
                      AND m2.id != ? \
                      AND m2.status != 'up' \
               )",
    )
    .bind(monitor_id)
    .bind(monitor_id)
    .bind(monitor_id)
    .fetch_all(&mut **tx)
    .await?;

    let mut resolved_count = 0usize;
    let subscribers: Vec<(String, String)> =
        sqlx::query_as("SELECT id, email FROM subscribers WHERE confirmed = 1")
            .fetch_all(&mut **tx)
            .await?;
    let team_emails: Vec<(String,)> = sqlx::query_as("SELECT email FROM users")
        .fetch_all(&mut **tx)
        .await?;

    for OpenIncidentRow {
        id: inc_id,
        title: inc_title,
        status: inc_status,
        acknowledged_at: ack_at,
        resolved_at: res_at,
        created_at,
    } in open_incidents
    {
        let Some(status_enum) = IncidentStatus::parse(&inc_status) else {
            continue;
        };
        let transition = apply(
            IncidentSnapshot {
                status: status_enum,
                acknowledged: ack_at.is_some(),
                resolved_at_set: res_at.is_some(),
            },
            IncidentCommand::AutoResolve,
        );
        if !transition.persist_incident {
            continue;
        }

        let duration_text = format_downtime_duration(&created_at, now);
        let note_with_duration = match duration_text.as_deref() {
            Some(dur) => format!("{recovery_note} Total downtime: {dur}."),
            None => recovery_note.to_string(),
        };

        sqlx::query(
            "UPDATE status_incidents \
             SET status = 'resolved', resolved_at = ?, recovery_started_at = NULL, updated_at = ? \
             WHERE id = ?",
        )
        .bind(now)
        .bind(now)
        .bind(&inc_id)
        .execute(&mut **tx)
        .await?;

        let update_id = id::new("upd");
        sqlx::query(
            "INSERT INTO incident_updates (id, incident_id, status, body_md, author_name, created_by, created_at) \
             VALUES (?, ?, 'resolved', ?, 'Beacon Probes', NULL, ?)",
        )
        .bind(&update_id)
        .bind(&inc_id)
        .bind(&note_with_duration)
        .bind(now)
        .execute(&mut **tx)
        .await?;

        if transition.side_effect == Some(IncidentSideEffect::DispatchResolvedWebhook) {
            ctx.webhooks
                .dispatch_in_tx(
                    tx,
                    crate::discovered_slabs::_webhooks::WEBHOOK_SCOPE,
                    "incident.resolved",
                    &serde_json::json!({
                        "incident_id": inc_id,
                        "monitor_id": monitor_id,
                        "title": inc_title,
                        "status": "resolved",
                        "downtime": duration_text,
                    }),
                )
                .await?;
        }

        let headline = match duration_text.as_deref() {
            Some(dur) => format!("{monitor_name} recovered after {dur}"),
            None => format!("{monitor_name} recovered"),
        };
        let view_url = ctx.public_url(None, &crate::routes::incidents::show_incident(&inc_id));
        let base_url = ctx.public_base_url(None);

        let mut sent_to = std::collections::HashSet::new();
        for (sub_id, email) in &subscribers {
            sent_to.insert(email.clone());
            let unsub_url = ctx.auth.sign_absolute_url(
                &base_url,
                &format!(
                    "{}?id={}",
                    crate::routes::subscribers::unsubscribe(),
                    sub_id
                ),
                std::time::Duration::from_secs(30 * 24 * 3600),
            )?;
            ctx.jobs
                .enqueue_in_tx(
                    tx,
                    "send_alert_email",
                    serde_json::json!({
                        "to": email,
                        "subject": format!("[Resolved] {headline}"),
                        "headline": headline,
                        "body": note_with_duration,
                        "cta_label": "View incident",
                        "cta_url": view_url,
                        "footer_link_label": "Unsubscribe",
                        "footer_link_url": unsub_url,
                    }),
                )
                .await?;
        }

        for (email,) in &team_emails {
            if !sent_to.insert(email.clone()) {
                continue;
            }
            ctx.jobs
                .enqueue_in_tx(
                    tx,
                    "send_alert_email",
                    serde_json::json!({
                        "to": email,
                        "subject": format!("[Resolved] {headline}"),
                        "headline": headline,
                        "body": note_with_duration,
                        "cta_label": "View incident",
                        "cta_url": view_url,
                    }),
                )
                .await?;
        }

        resolved_count += 1;
    }

    Ok(resolved_count)
}

/// Render the monitor name as the page heading. Clicking it swaps in the rename form.
pub fn monitor_name_heading(monitor_id: &str, name: &str) -> Markup {
    let edit_href = format!(
        "{}?rename=1",
        crate::routes::monitors::show_monitor(monitor_id)
    );
    maud! {
        h1 id="monitor-name" class="truncate" {
            a
                href=(edit_href)
                hx-get=(edit_href)
                hx-select="#monitor-name"
                hx-target="#monitor-name"
                hx-swap="outerHTML"
                class="bc-rename-link"
                title="Rename"
            { (name) }
        }
    }
}

/// Render the inline rename form that replaces the monitor heading.
///
/// Enter saves. Escape or Cancel swaps the heading back in without saving.
pub fn monitor_name_form(monitor_id: &str, value: &str, error: Option<&str>) -> Markup {
    let show_href = crate::routes::monitors::show_monitor(monitor_id);
    let action = crate::routes::monitors::rename_monitor(monitor_id);
    maud! {
        form
            id="monitor-name"
            method="post"
            action=(action)
            hx-post=(action)
            hx-target="this"
            hx-swap="outerHTML"
            class="bc-rename-form"
        {
            label for="monitor-name-input" class="sr-only" { "Monitor name" }
            input
                id="monitor-name-input"
                type="text"
                name="name"
                value=(value)
                required
                maxlength="80"
                autocomplete="off"
                autofocus
                aria-invalid=[error.map(|_| "true")]
                aria-describedby=[error.map(|_| "monitor-name-error")]
                hx-get=(show_href)
                hx-trigger="keydown[key=='Escape']"
                hx-params="none"
                hx-select="#monitor-name"
                hx-target="#monitor-name"
                hx-swap="outerHTML"
                class="input bc-rename-input";
            div class="flex items-center gap-2" {
                button type="submit" class="btn btn-sm" { "Save" }
                a
                    href=(show_href)
                    hx-get=(show_href)
                    hx-select="#monitor-name"
                    hx-target="#monitor-name"
                    hx-swap="outerHTML"
                    class="btn-outline btn-sm"
                { "Cancel" }
            }
            @if let Some(message) = error {
                p id="monitor-name-error" class="text-sm text-destructive basis-full" role="alert" { (message) }
            }
        }
    }
}

/// Render the drag handle that reorders a monitor row. `sortable-list.js` makes it work with a
/// pointer (drag) or the keyboard (Up and Down arrow keys).
/// Days of history Beacon can see: failed checks and daily uptime rows last 30 days.
const STATUS_HISTORY_DAYS: i64 = 30;

/// What the monitor page says first: the current state, how long it has held, and
/// 30-day uptime.
#[derive(Debug, Clone)]
pub struct StatusSummary {
    status: String,
    enabled: bool,
    /// When the current state began, as RFC 3339.
    since: Option<String>,
    /// Up with no failure inside the 30 days Beacon keeps failed checks.
    beyond_history: bool,
    elapsed_secs: i64,
    uptime_pct: Option<String>,
}

/// Work out how long a monitor has held its current state. Passing checks are pruned
/// after 24 hours, so an up streak is measured from the last failed check, which Beacon
/// keeps for 30 days. A failing streak is measured from its first failed check.
pub async fn load_status_summary(
    reader: &sqlx::SqlitePool,
    monitor_id: &str,
    status: &str,
    enabled: bool,
    created_at: &str,
    now: OffsetDateTime,
) -> SlabResult<StatusSummary> {
    let history_start = now - Duration::days(STATUS_HISTORY_DAYS);
    let (since, beyond_history) = match status {
        "up" => {
            let (last_failure,): (Option<String>,) = sqlx::query_as(
                "SELECT MAX(checked_at) FROM check_results WHERE monitor_id = ? AND status != 'up'",
            )
            .bind(monitor_id)
            .fetch_one(reader)
            .await?;
            match last_failure {
                Some(at) => (Some(at), false),
                None => {
                    let created = OffsetDateTime::parse(created_at, &Rfc3339).ok();
                    if created.is_some_and(|c| c < history_start) {
                        (None, true)
                    } else {
                        (Some(created_at.to_string()), false)
                    }
                }
            }
        }
        "down" | "degraded" => {
            let (first_failure,): (Option<String>,) = sqlx::query_as(
                "SELECT MIN(checked_at) FROM check_results \
                 WHERE monitor_id = ? AND id > COALESCE( \
                     (SELECT MAX(id) FROM check_results WHERE monitor_id = ? AND status != ?), '')",
            )
            .bind(monitor_id)
            .bind(monitor_id)
            .bind(status)
            .fetch_one(reader)
            .await?;
            (first_failure, false)
        }
        _ => (None, false),
    };

    let elapsed_secs = since
        .as_deref()
        .and_then(|at| OffsetDateTime::parse(at, &Rfc3339).ok())
        .map_or(0, |at| (now - at).whole_seconds().max(0));

    let start_day = fmt_utc(
        now - Duration::days(STATUS_HISTORY_DAYS - 1),
        format_description!("[year]-[month]-[day]"),
    );
    let (up, total): (i64, i64) = sqlx::query_as(
        "SELECT COALESCE(SUM(up_checks), 0), COALESCE(SUM(total_checks), 0) \
         FROM daily_uptimes WHERE monitor_id = ? AND day >= ?",
    )
    .bind(monitor_id)
    .bind(&start_day)
    .fetch_one(reader)
    .await?;
    let uptime_pct = match (up, total) {
        (_, t) if t <= 0 => None,
        (u, t) if u >= t => Some("100%".to_string()),
        (u, t) => Some(format!("{:.2}%", (u as f64 / t as f64) * 100.0)),
    };

    Ok(StatusSummary {
        status: status.to_string(),
        enabled,
        since,
        beyond_history,
        elapsed_secs,
        uptime_pct,
    })
}

/// "3 minutes", "5 hours", "14 days": the rough length of a streak.
#[must_use]
pub fn format_span(secs: i64) -> String {
    let plural = |n: i64, unit: &str| {
        if n == 1 {
            format!("1 {unit}")
        } else {
            format!("{n} {unit}s")
        }
    };
    match secs {
        s if s < 60 => "less than a minute".to_string(),
        s if s < 3_600 => plural(s / 60, "minute"),
        s if s < 172_800 => plural(s / 3_600, "hour"),
        s => plural(s / 86_400, "day"),
    }
}

pub fn render_status_summary(summary: &StatusSummary, oob: bool) -> Markup {
    let span = format_span(summary.elapsed_secs);
    let state = match summary.status.as_str() {
        "down" => "Down",
        "degraded" => "Degraded",
        _ => "Up",
    };
    maud! {
        p
            id="monitor-status-summary"
            class="text-base font-medium text-foreground"
            hx-swap-oob=[if oob { Some("outerHTML") } else { None }]
        {
            @if !summary.enabled {
                "Paused. Beacon is not checking this monitor."
            } @else if summary.beyond_history {
                "Up for more than 30 days"
            } @else if let Some(ref since) = summary.since {
                @if summary.status == "up" {
                    "Up for " (span)
                } @else {
                    (state) " since " (format_timestamp(since)) ", " (span) " ago"
                }
            } @else {
                "Waiting for the first check"
            }
            @if summary.enabled {
                @if let Some(ref pct) = summary.uptime_pct {
                    span class="text-muted-foreground font-normal" { " · " (pct) " uptime over 30 days" }
                }
            }
        }
    }
}

pub fn sort_handle(name: &str) -> Markup {
    maud! {
        button
            type="button"
            class="bc-sort-handle"
            data-sortable-handle
            aria-label=(format!("Reorder {name}"))
            aria-describedby="sort-handle-hint"
            title="Drag to reorder"
        {
            svg viewBox="0 0 24 24" fill="currentColor" class="size-4" aria-hidden="true" {
                circle cx="9" cy="6" r="1.6" {}
                circle cx="15" cy="6" r="1.6" {}
                circle cx="9" cy="12" r="1.6" {}
                circle cx="15" cy="12" r="1.6" {}
                circle cx="9" cy="18" r="1.6" {}
                circle cx="15" cy="18" r="1.6" {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_span_rounds_down_to_the_largest_unit() {
        assert_eq!(format_span(30), "less than a minute");
        assert_eq!(format_span(60), "1 minute");
        assert_eq!(format_span(720), "12 minutes");
        assert_eq!(format_span(3 * 3_600), "3 hours");
        assert_eq!(format_span(47 * 3_600), "47 hours");
        assert_eq!(format_span(14 * 86_400), "14 days");
    }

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

    fn make_check(status: &str, latency_ms: i64, checked_at: &str) -> CheckLogEntry {
        CheckLogEntry {
            status: status.to_string(),
            status_code: Some(if status == "up" { 200 } else { 502 }),
            latency_ms,
            error_message: (status != "up").then(|| "Bad Gateway".to_string()),
            response_snippet: None,
            checked_at: checked_at.to_string(),
        }
    }

    #[test]
    fn fold_check_rows_keeps_latest_failures_and_recovery_expanded() {
        let checks = vec![
            make_check("up", 12, "2026-12-16T15:05:00Z"),
            make_check("up", 18, "2026-12-16T15:04:00Z"),
            make_check("up", 9, "2026-12-16T15:03:00Z"),
            make_check("up", 24, "2026-12-16T15:02:00Z"),
            make_check("down", 410, "2026-12-16T15:01:00Z"),
            make_check("down", 390, "2026-12-16T15:00:00Z"),
            make_check("up", 15, "2026-12-16T14:59:00Z"),
            make_check("up", 22, "2026-12-16T14:58:00Z"),
            make_check("up", 11, "2026-12-16T14:57:00Z"),
        ];

        let folded = fold_check_rows(&checks);
        assert_eq!(folded.len(), 6);

        // Latest check stays expanded
        assert!(matches!(
            folded[0],
            CheckLogItem::Single { check, recovered: false } if check.checked_at == "2026-12-16T15:05:00Z"
        ));
        // Middle healthy run folds with min..max latency
        assert!(matches!(
            folded[1],
            CheckLogItem::HealthyRun { checks, min_latency_ms: 9, max_latency_ms: 18 } if checks.len() == 2
        ));
        // First healthy check after outage stays expanded as recovered
        assert!(matches!(
            folded[2],
            CheckLogItem::Single { check, recovered: true } if check.checked_at == "2026-12-16T15:02:00Z"
        ));
        // Both failure checks stay expanded
        assert!(matches!(
            folded[3],
            CheckLogItem::Single { check, recovered: false } if check.status == "down"
        ));
        assert!(matches!(
            folded[4],
            CheckLogItem::Single { check, recovered: false } if check.status == "down"
        ));
        // Older healthy run folds completely
        assert!(matches!(
            folded[5],
            CheckLogItem::HealthyRun { checks, min_latency_ms: 11, max_latency_ms: 22 } if checks.len() == 3
        ));
    }

    #[test]
    fn fold_check_rows_does_not_fold_single_healthy_check() {
        let checks = vec![
            make_check("up", 10, "2026-12-16T15:01:00Z"),
            make_check("up", 12, "2026-12-16T15:00:00Z"),
        ];
        let folded = fold_check_rows(&checks);
        assert_eq!(folded.len(), 2);
        assert!(matches!(folded[0], CheckLogItem::Single { .. }));
        assert!(matches!(folded[1], CheckLogItem::Single { .. }));
    }

    #[test]
    fn fold_check_rows_marks_single_latest_recovery() {
        let checks = vec![
            make_check("up", 14, "2026-12-16T15:01:00Z"),
            make_check("down", 500, "2026-12-16T15:00:00Z"),
        ];
        let folded = fold_check_rows(&checks);
        assert_eq!(folded.len(), 2);
        assert!(matches!(
            folded[0],
            CheckLogItem::Single {
                recovered: true,
                ..
            }
        ));
        assert!(matches!(
            folded[1],
            CheckLogItem::Single { check, recovered: false } if check.status == "down"
        ));
    }
}
