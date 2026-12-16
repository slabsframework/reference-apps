//! Abuse guards, shared cache/realtime constants, and in-process manual-check lock.

use slabs::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

pub const STATUS_SUMMARY_CACHE_KEY: &str = "status_summary";
pub const STATUS_REALTIME_TOPIC: &str = "status_updates";
pub const ALLOWED_WEBHOOK_ACTIONS: &[&str] =
    &["incident.created", "incident.updated", "incident.resolved"];

pub const MAX_SSE_PER_IP: usize = 5;
pub const MAX_SSE_GLOBAL: usize = 200;

const DEFAULT_MAX_BUG_STORAGE_BYTES: i64 = 250 * 1024 * 1024;
const MAX_TRACKED_INSTANCES: usize = 512;

fn env_i64(name: &str, default: i64, min: i64) -> i64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|&v| v >= min)
        .unwrap_or(default)
}

/// Storage budget for bug report attachments in bytes (`BEACON_MAX_BUG_STORAGE_BYTES`).
#[must_use]
pub fn max_bug_storage_bytes() -> i64 {
    env_i64(
        "BEACON_MAX_BUG_STORAGE_BYTES",
        DEFAULT_MAX_BUG_STORAGE_BYTES,
        1024,
    )
}

/// Build a 24-hour signed URL allowing a teammate to post an incident update from email.
pub fn signed_incident_respond_url(ctx: &AppCtx, incident_id: &str) -> SlabResult<String> {
    let base_url = ctx.public_base_url(None);
    ctx.auth.sign_absolute_url(
        &base_url,
        &crate::routes::incidents::signed_update_page(incident_id),
        std::time::Duration::from_secs(24 * 3600),
    )
}

/// Convert an arbitrary name or title into a lowercase URL-safe slug.
#[must_use]
pub fn slugify(input: &str) -> String {
    let mut out = String::with_capacity(input.len().min(64));
    let mut prev_dash = true;
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= 48 {
            break;
        }
    }
    let trimmed = out.trim_end_matches('-');
    if trimmed.is_empty() {
        "item".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Format a human-readable downtime duration between two RFC 3339 timestamps.
#[must_use]
pub fn format_downtime_duration(started_at: &str, resolved_at: &str) -> Option<String> {
    use slabs::time::{format_description::well_known::Rfc3339, OffsetDateTime};

    let start = OffsetDateTime::parse(started_at, &Rfc3339).ok()?;
    let end = OffsetDateTime::parse(resolved_at, &Rfc3339).ok()?;
    let total_secs = (end - start).whole_seconds().max(0);
    if total_secs < 60 {
        return Some("less than a minute".to_string());
    }
    let total_mins = total_secs / 60;
    if total_mins == 1 {
        return Some("1 minute".to_string());
    }
    if total_mins < 60 {
        return Some(format!("{total_mins} minutes"));
    }
    let hours = total_mins / 60;
    let mins = total_mins % 60;
    let h_label = if hours == 1 { "hour" } else { "hours" };
    if mins == 0 {
        Some(format!("{hours} {h_label}"))
    } else {
        let m_label = if mins == 1 { "minute" } else { "minutes" };
        Some(format!("{hours} {h_label} and {mins} {m_label}"))
    }
}

#[derive(Debug, Default)]
struct CheckState {
    in_flight: Mutex<HashSet<String>>,
}

static CHECK_STATES: OnceLock<Mutex<HashMap<String, Arc<CheckState>>>> = OnceLock::new();

fn check_state(ctx: &AppCtx) -> Arc<CheckState> {
    let key = format!(
        "{}|{}",
        ctx.config.database_url,
        ctx.config.storage_dir.display()
    );
    let map = CHECK_STATES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut states = map
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(existing) = states.get(&key) {
        return Arc::clone(existing);
    }
    if states.len() >= MAX_TRACKED_INSTANCES {
        states.retain(|_, state| Arc::strong_count(state) > 1);
    }
    let state = Arc::new(CheckState::default());
    states.insert(key, Arc::clone(&state));
    state
}

#[derive(Debug)]
pub struct MonitorCheckGuard {
    state: Arc<CheckState>,
    monitor_id: String,
}

impl Drop for MonitorCheckGuard {
    fn drop(&mut self) {
        self.state
            .in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.monitor_id);
    }
}

/// Allow one manual check per monitor at a time.
pub fn try_begin_manual_check(ctx: &AppCtx, monitor_id: &str) -> SlabResult<MonitorCheckGuard> {
    let state = check_state(ctx);
    let inserted = state
        .in_flight
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(monitor_id.to_string());
    if !inserted {
        return Err(SlabError::conflict(
            "A check is already running for this monitor.",
        ));
    }
    Ok(MonitorCheckGuard {
        state,
        monitor_id: monitor_id.to_string(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeType {
    Http,
    Smtp,
    Mcp,
}

impl ProbeType {
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "smtp" => Self::Smtp,
            "mcp" => Self::Mcp,
            _ => Self::Http,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Smtp => "smtp",
            Self::Mcp => "mcp",
        }
    }

    #[must_use]
    pub const fn badge_label(self) -> &'static str {
        match self {
            Self::Http => "HTTP",
            Self::Smtp => "SMTP",
            Self::Mcp => "MCP",
        }
    }

    #[must_use]
    pub const fn code_prefix(self) -> &'static str {
        match self {
            Self::Smtp => "SMTP",
            Self::Http | Self::Mcp => "HTTP",
        }
    }
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0usize;
    while idx < bytes.len() {
        let Some(&b) = bytes.get(idx) else {
            break;
        };
        if b == b'+' {
            out.push(b' ');
            idx += 1;
        } else if b == b'%' {
            if let (Some(&hi), Some(&lo)) = (bytes.get(idx + 1), bytes.get(idx + 2)) {
                let hex = [hi, lo];
                if let Ok(hex_str) = std::str::from_utf8(&hex) {
                    if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                        out.push(val);
                        idx += 3;
                        continue;
                    }
                }
            }
            out.push(b);
            idx += 1;
        } else {
            out.push(b);
            idx += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parse an `application/x-www-form-urlencoded` body preserving repeated keys
/// such as multi-select `monitor_ids` checkboxes.
#[must_use]
pub fn parse_urlencoded_pairs(raw: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    for part in raw.split('&') {
        if part.is_empty() {
            continue;
        }
        let (k, v) = part.split_once('=').unwrap_or((part, ""));
        pairs.push((percent_decode(k), percent_decode(v)));
    }
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn manual_check_guard_allows_one_check_per_monitor() {
        let app = crate::test_app().await;
        let guard = try_begin_manual_check(&app.ctx, "mon_1").unwrap();
        assert!(try_begin_manual_check(&app.ctx, "mon_1").is_err());
        let _other = try_begin_manual_check(&app.ctx, "mon_2").unwrap();
        drop(guard);
        let _again = try_begin_manual_check(&app.ctx, "mon_1").unwrap();
    }

    #[test]
    fn formats_human_downtime_durations() {
        assert_eq!(
            format_downtime_duration("2026-12-16T10:00:00Z", "2026-12-16T10:00:40Z").as_deref(),
            Some("less than a minute")
        );
        assert_eq!(
            format_downtime_duration("2026-12-16T10:00:00Z", "2026-12-16T10:04:00Z").as_deref(),
            Some("4 minutes")
        );
        assert_eq!(
            format_downtime_duration("2026-12-16T10:00:00Z", "2026-12-16T11:15:00Z").as_deref(),
            Some("1 hour and 15 minutes")
        );
    }
}
