//! Beacon's abuse and cost ceilings.
//!
//! The framework enforces most of them: `ctx.rate_limit` for request budgets,
//! `ctx.realtime` connection slots for SSE and WebSocket streams, `Mailer` quotas
//! (`SLABS_MAIL_MAX_*`) for outbound email, and `RegisterWebhookOptions` for webhooks.
//! This module holds the numbers Beacon passes to those primitives, the global
//! resource caps operators can tune through environment variables, and two
//! in-process guards that keep monitor checks from overlapping.

use slabs::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub const MAX_WEBHOOKS_PER_ORG: i64 = 5;
pub const MAX_SUBSCRIBERS_PER_ORG: i64 = 500;
pub const MAX_OPEN_INCIDENTS_PER_ORG: i64 = 25;
/// Incidents an organization can open within `INCIDENT_LIMIT_WINDOW_DAYS`. Incidents cannot be
/// deleted, so a lifetime cap would lock an organization out of declaring incidents for good.
pub const MAX_INCIDENTS_PER_ORG: i64 = 500;
pub const INCIDENT_LIMIT_WINDOW_DAYS: i64 = 30;
pub const ALLOWED_WEBHOOK_ACTIONS: &[&str] = &[
    "incident.created",
    "incident.updated",
    "incident.resolved",
    "incident.escalated",
];

pub const MAX_SSE_PER_IP: usize = 5;
pub const MAX_SSE_GLOBAL: usize = 200;
pub const MAX_WS_PER_USER: usize = 5;
pub const MAX_WS_GLOBAL: usize = 100;
/// Inbound war-room messages allowed per connection in each window.
pub const MAX_WS_MESSAGES_PER_WINDOW: u64 = 30;
pub const WS_MESSAGE_WINDOW_SECS: u64 = 10;

const DEFAULT_MAX_ORGANIZATIONS_GLOBAL: i64 = 500;
const DEFAULT_MAX_MONITORS_GLOBAL: i64 = 500;
const DEFAULT_MAX_BUG_STORAGE_BYTES: i64 = 250 * 1024 * 1024;
const MAX_TRACKED_INSTANCES: usize = 512;

fn env_i64(name: &str, default: i64, min: i64) -> i64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|&v| v >= min)
        .unwrap_or(default)
}

/// Maximum number of organizations across the whole instance (`BEACON_MAX_ORGANIZATIONS`).
#[must_use]
pub fn max_organizations_global() -> i64 {
    env_i64(
        "BEACON_MAX_ORGANIZATIONS",
        DEFAULT_MAX_ORGANIZATIONS_GLOBAL,
        1,
    )
}

/// Maximum number of monitors across the whole instance (`BEACON_MAX_MONITORS_GLOBAL`).
#[must_use]
pub fn max_monitors_global() -> i64 {
    env_i64("BEACON_MAX_MONITORS_GLOBAL", DEFAULT_MAX_MONITORS_GLOBAL, 1)
}

/// Error shown when the instance-wide organization limit stops a new organization.
#[must_use]
pub fn organization_limit_message() -> String {
    format!(
        "New organizations are paused because Beacon Probes reached its limit of {} \
         organizations. Try again later.",
        max_organizations_global()
    )
}

/// Error shown when the instance-wide limit stops another monitor from running.
#[must_use]
pub fn monitor_limit_message() -> String {
    format!(
        "Beacon Probes reached its limit of {} active monitors. Try again later.",
        max_monitors_global()
    )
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

#[derive(Debug, Default)]
struct CheckState {
    in_flight: Mutex<HashSet<String>>,
    sweep_running: AtomicBool,
}

static CHECK_STATES: OnceLock<Mutex<HashMap<String, Arc<CheckState>>>> = OnceLock::new();

/// Per-instance state keyed by database and storage location, so parallel test apps in one
/// process never share a guard.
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

/// Releases a monitor's manual-check slot on drop.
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

/// Releases the scheduled sweep slot on drop.
#[derive(Debug)]
pub struct ScheduledCheckGuard {
    state: Arc<CheckState>,
}

impl Drop for ScheduledCheckGuard {
    fn drop(&mut self) {
        self.state.sweep_running.store(false, Ordering::Release);
    }
}

/// Start a scheduled `check_monitors` sweep unless one is already running on this instance.
pub fn try_begin_scheduled_check(ctx: &AppCtx) -> Option<ScheduledCheckGuard> {
    let state = check_state(ctx);
    state
        .sweep_running
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .ok()
        .map(|_| ScheduledCheckGuard { state })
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

    #[tokio::test]
    async fn scheduled_check_guard_prevents_overlapping_sweeps() {
        let app = crate::test_app().await;
        let guard = try_begin_scheduled_check(&app.ctx).unwrap();
        assert!(try_begin_scheduled_check(&app.ctx).is_none());
        drop(guard);
        assert!(try_begin_scheduled_check(&app.ctx).is_some());
    }
}
