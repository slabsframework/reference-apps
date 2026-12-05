use slabs::prelude::*;

use crate::discovered_slabs::_layout::{format_timestamp, status_badge};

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
