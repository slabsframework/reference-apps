//! Webhook markup shared by the organization page and the reactivate slab, so a status
//! swapped in after an admin turns a webhook back on matches the server-rendered row.

use slabs::prelude::*;
use slabs::webhooks::WebhookRecord;

/// Single-tenant webhook scope shared by all outgoing webhooks on this instance.
pub const WEBHOOK_SCOPE: &str = "default";

/// DOM id of a webhook's status cell content.
#[must_use]
pub fn webhook_status_id(webhook_id: &str) -> String {
    format!("webhook-status-{webhook_id}")
}

/// DOM id of the button that turns a stopped webhook back on.
#[must_use]
pub fn webhook_reactivate_id(webhook_id: &str) -> String {
    format!("webhook-reactivate-{webhook_id}")
}

/// Status pill for one webhook. A webhook the framework stopped after repeated failed
/// deliveries (`SLABS_WEBHOOK_DISABLE_AFTER_FAILURES`) says so and shows the failure count.
#[must_use]
pub fn webhook_status(hook: &WebhookRecord) -> Markup {
    maud! {
        span id=(webhook_status_id(&hook.id)) class="inline-flex flex-col items-start gap-1" {
            @if hook.active {
                span class="status-pill pill-up" { "Active" }
            } @else if hook.disabled_at.is_some() {
                span class="status-pill pill-down" { "Stopped" }
                span class="text-xs text-muted-foreground" {
                    "Stopped after " (hook.consecutive_failures) " failed attempts in a row."
                }
            } @else {
                span class="status-pill pill-pending" { "Paused" }
            }
        }
    }
}

/// Admin button that turns an inactive webhook back on and resets its failure count.
#[must_use]
pub fn webhook_reactivate_button(hook: &WebhookRecord) -> Markup {
    maud! {
        button
            id=(webhook_reactivate_id(&hook.id))
            type="button"
            class="btn-outline btn-sm"
            hx-post=(crate::routes::webhooks::reactivate_webhook(&hook.id))
            hx-swap="none"
        { "Turn on" }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hook(active: bool, consecutive_failures: i64, disabled_at: Option<&str>) -> WebhookRecord {
        WebhookRecord {
            id: "whk_1".into(),
            scope_id: "global".into(),
            name: "Ops".into(),
            url: "https://hooks.example.com/ops".into(),
            signing_secret: String::new(),
            subscribed_actions_json: "[\"incident.created\"]".into(),
            active,
            created_at: "2026-01-01T00:00:00Z".into(),
            consecutive_failures,
            disabled_at: disabled_at.map(str::to_string),
        }
    }

    #[test]
    fn status_names_why_a_webhook_stopped() {
        let active = webhook_status(&hook(true, 3, None)).into_string();
        assert!(active.contains("id=\"webhook-status-whk_1\""));
        assert!(active.contains(">Active<"));

        let stopped = webhook_status(&hook(false, 50, Some("2026-01-02T00:00:00Z"))).into_string();
        assert!(stopped.contains(">Stopped<"));
        assert!(stopped.contains("after 50 failed attempts in a row"));

        let paused = webhook_status(&hook(false, 0, None)).into_string();
        assert!(paused.contains(">Paused<"));
        assert!(!paused.contains("failed attempts"));
    }

    #[test]
    fn reactivate_button_posts_without_swapping_itself() {
        let button =
            webhook_reactivate_button(&hook(false, 50, Some("2026-01-02T00:00:00Z"))).into_string();
        assert!(button.contains("id=\"webhook-reactivate-whk_1\""));
        assert!(button.contains("hx-post=\"/settings/webhooks/whk_1/reactivate\""));
        assert!(button.contains("hx-swap=\"none\""));
    }
}
