//! Campfire's abuse and cost ceilings.
//!
//! Request budgets live in `ctx.rate_limit` namespaces, one per route family, so a flood
//! of fresh IPs on one public route cannot evict a throttled key on another. Live
//! connections hold `ctx.realtime` slots, and outbound email goes through `Mailer` quotas
//! (`SLABS_MAIL_MAX_*`). This module holds the numbers Campfire passes to those primitives
//! and the checks that several slabs share.

use slabs::prelude::*;

pub const MAX_SSE_PER_USER: usize = 10;
pub const MAX_SSE_GLOBAL: usize = 1000;
pub const MAX_WS_PER_USER: usize = 10;
pub const MAX_WS_GLOBAL: usize = 500;
/// Inbound room WebSocket messages (typing pings) allowed per connection in each window.
pub const MAX_WS_MESSAGES_PER_WINDOW: u64 = 20;
pub const WS_MESSAGE_WINDOW_SECS: u64 = 10;

/// Default budget for chat uploads. It leaves room for the database on the 1 GB volume that
/// `fly.toml` creates.
const DEFAULT_MAX_UPLOAD_STORAGE_BYTES: i64 = 512 * 1024 * 1024;
pub const UPLOAD_SCOPE: &str = "campfire_upload";

/// Total bytes all members may store as chat uploads before new uploads get HTTP 413
/// (`CAMPFIRE_MAX_UPLOAD_STORAGE_BYTES`, at least 1 MiB).
#[must_use]
pub fn max_upload_storage_bytes() -> i64 {
    std::env::var("CAMPFIRE_MAX_UPLOAD_STORAGE_BYTES")
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|&v| v >= 1024 * 1024)
        .unwrap_or(DEFAULT_MAX_UPLOAD_STORAGE_BYTES)
}

/// Builds the per-account scope for `Mailer::send_with_quota`, so one workspace cannot
/// spend the whole instance's email budget.
#[must_use]
pub fn mail_scope(kind: &str, account_id: &str) -> String {
    format!("{kind}:{account_id}")
}

/// Rejects a new upload once `stored` bytes reach `max`. One upload can overshoot `max` by
/// at most the route's body limit.
pub fn ensure_upload_capacity(stored: i64, max: i64) -> SlabResult<()> {
    if stored >= max {
        tracing::warn!(stored, max, "chat upload storage budget is full");
        return Err(SlabError::payload_too_large(
            "Upload storage is full. Ask an admin to delete old files.",
        ));
    }
    Ok(())
}

/// Join-code sign-up: 10 per IP and 5 per email per minute.
pub fn check_sign_up(ctx: &AppCtx, ip: &str, email: &str) -> SlabResult<()> {
    ctx.rate_limit.check_in("sign_up_ip", ip, 10, 60)?;
    ctx.rate_limit.check_in("sign_up_email", email, 5, 60)?;
    Ok(())
}

/// Password sign-in: 20 per IP and 10 per email per minute.
pub fn check_sign_in(ctx: &AppCtx, ip: &str, email: &str) -> SlabResult<()> {
    ctx.rate_limit.check_in("sign_in_ip", ip, 20, 60)?;
    ctx.rate_limit.check_in("sign_in_email", email, 10, 60)?;
    Ok(())
}

/// First-run workspace setup: 10 per IP and 20 across all callers per minute.
pub fn check_setup(ctx: &AppCtx, ip: &str) -> SlabResult<()> {
    ctx.rate_limit.check_in("setup_ip", ip, 10, 60)?;
    ctx.rate_limit.check_in("setup_global", "global", 20, 60)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn namespaces_isolate_buckets_with_the_same_key() {
        let app = crate::test_app().await;
        for _ in 0..5 {
            check_sign_up(&app.ctx, "203.0.113.9", "a@example.com").unwrap();
        }
        // Same email value in another namespace is untouched.
        assert!(check_sign_up(&app.ctx, "203.0.113.9", "a@example.com").is_err());
        assert!(check_sign_in(&app.ctx, "203.0.113.9", "a@example.com").is_ok());
    }

    #[test]
    fn upload_budget_rejects_at_the_cap() {
        assert!(ensure_upload_capacity(99, 100).is_ok());
        assert!(ensure_upload_capacity(100, 100).is_err());
    }

    #[test]
    fn mail_scope_is_per_account() {
        assert_eq!(mail_scope("mention", "acc_1"), "mention:acc_1");
    }
}
