use serde_json::json;
use slabs::prelude::*;

const DEFAULT_DESCRIPTION: &str = "Real-time group chat built on Slabs Transaction Scripts.";

/// Render a full Campfire HTML5 page with shared metadata, automatic OS light/dark theme, and versioned assets.
pub fn page(ctx: &AppCtx, title: &str, description: Option<&str>, body: Markup) -> Markup {
    let wrapped = if crate::is_demo_mode() {
        maud! {
            div class="border-b border-amber-500/30 bg-amber-500/10 px-4 py-2 text-center text-xs font-medium text-amber-900 dark:text-amber-200" role="note" {
                "Public read-only demo · Locked example account (posting & sign-ups disabled) · "
                a class="underline underline-offset-2 font-semibold" href="https://github.com/sogamoso/slabs-reference-apps/tree/main/campfire" target="_blank" rel="noopener noreferrer" {
                    "Run your own copy"
                }
            }
            (body)
        }
    } else {
        body
    };

    html::Page::new(title, wrapped)
        .theme(ctx.config.default_theme)
        .description(description.unwrap_or(DEFAULT_DESCRIPTION))
        .stylesheets(&ctx.assets.stylesheet_urls())
        .scripts(&ctx.assets.behavior_urls())
        .render()
}

/// Render a centered ONCE-style setup or sign-in shell with an optional one-shot flash banner.
pub fn auth(ctx: &AppCtx, title: &str, flash: Option<&Flash>, body: Markup) -> Markup {
    page(
        ctx,
        title,
        None,
        maud! {
            main class="cf-auth-shell" {
                div class="cf-auth-stack" {
                    (body)
                }
            }
            (flash_toast(flash))
        },
    )
}

/// Render a floating, dismissible, auto-hiding toast for one-shot [`Flash`] messages.
#[must_use]
pub fn flash_toast(flash: Option<&Flash>) -> Markup {
    let Some(flash) = flash else {
        return maud! {};
    };

    let (kind_str, role, live, dismiss_ms, accent_cls) = match flash.kind {
        FlashKind::Success => (
            "success",
            "status",
            "polite",
            "4500",
            "flash-toast flash-toast-success",
        ),
        FlashKind::Info => (
            "info",
            "status",
            "polite",
            "4500",
            "flash-toast flash-toast-info",
        ),
        FlashKind::Warning => (
            "warning",
            "status",
            "polite",
            "6000",
            "flash-toast flash-toast-warning",
        ),
        FlashKind::Error => (
            "error",
            "alert",
            "assertive",
            "6500",
            "flash-toast flash-toast-error",
        ),
    };

    maud! {
        div class="flash-toaster" data-flash-toaster="" {
            div
                class=(accent_cls)
                role=(role)
                aria-live=(live)
                aria-atomic="true"
                data-flash-toast=""
                data-flash-kind=(kind_str)
                data-dismiss-ms=(dismiss_ms)
            {
                span class="flash-toast-icon" aria-hidden="true" {
                    @match flash.kind {
                        FlashKind::Success => {
                            svg viewBox="0 0 20 20" fill="currentColor" class="h-4 w-4" {
                                path fill-rule="evenodd" d="M10 18a8 8 0 1 0 0-16 8 8 0 0 0 0 16Zm3.857-9.809a.75.75 0 0 0-1.214-.882l-3.483 4.79-1.88-1.88a.75.75 0 1 0-1.06 1.061l2.5 2.5a.75.75 0 0 0 1.137-.089l4-5.5Z" clip-rule="evenodd" {}
                            }
                        }
                        FlashKind::Info => {
                            svg viewBox="0 0 20 20" fill="currentColor" class="h-4 w-4" {
                                path fill-rule="evenodd" d="M18 10a8 8 0 1 1-16 0 8 8 0 0 1 16 0Zm-7-4a1 1 0 1 1-2 0 1 1 0 0 1 2 0ZM9 9a.75.75 0 0 0 0 1.5h.253a.25.25 0 0 1 .244.304l-.459 2.066A1.75 1.75 0 0 0 10.747 15H11a.75.75 0 0 0 0-1.5h-.253a.25.25 0 0 1-.244-.304l.459-2.066A1.75 1.75 0 0 0 9.253 9H9Z" clip-rule="evenodd" {}
                            }
                        }
                        FlashKind::Warning => {
                            svg viewBox="0 0 20 20" fill="currentColor" class="h-4 w-4" {
                                path fill-rule="evenodd" d="M8.485 2.495c.673-1.167 2.357-1.167 3.03 0l6.28 10.875c.673 1.167-.17 2.625-1.516 2.625H3.72c-1.347 0-2.189-1.458-1.515-2.625L8.485 2.495ZM10 5a.75.75 0 0 1 .75.75v3.5a.75.75 0 0 1-1.5 0v-3.5A.75.75 0 0 1 10 5Zm0 9a1 1 0 1 0 0-2 1 1 0 0 0 0 2Z" clip-rule="evenodd" {}
                            }
                        }
                        FlashKind::Error => {
                            svg viewBox="0 0 20 20" fill="currentColor" class="h-4 w-4" {
                                path fill-rule="evenodd" d="M10 18a8 8 0 1 0 0-16 8 8 0 0 0 0 16ZM8.28 7.22a.75.75 0 0 0-1.06 1.06L8.94 10l-1.72 1.72a.75.75 0 1 0 1.06 1.06L10 11.06l1.72 1.72a.75.75 0 1 0 1.06-1.06L11.06 10l1.72-1.72a.75.75 0 0 0-1.06-1.06L10 8.94 8.28 7.22Z" clip-rule="evenodd" {}
                            }
                        }
                    }
                }
                p class="flash-toast-message" { (flash.message) }
                button
                    type="button"
                    class="flash-toast-close"
                    aria-label="Dismiss notification"
                    data-toast-close=""
                {
                    svg viewBox="0 0 20 20" fill="currentColor" class="h-3.5 w-3.5" aria-hidden="true" {
                        path d="M6.28 5.22a.75.75 0 0 0-1.06 1.06L8.94 10l-3.72 3.72a.75.75 0 1 0 1.06 1.06L10 11.06l3.72 3.72a.75.75 0 1 0 1.06-1.06L11.06 10l3.72-3.72a.75.75 0 0 0-1.06-1.06L10 8.94 6.28 5.22Z" {}
                    }
                }
                span class="flash-toast-progress" aria-hidden="true" {}
            }
        }
    }
}

/// Deterministic 6-color circular avatar palette class (`.cf-av-0`..`.cf-av-5`).
#[must_use]
pub fn avatar_class(name: &str) -> &'static str {
    let mut hash: u32 = 2_166_136_261;
    for byte in name.trim().to_ascii_lowercase().bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(16_777_619);
    }
    match hash % 6 {
        0 => "cf-av-0",
        1 => "cf-av-1",
        2 => "cf-av-2",
        3 => "cf-av-3",
        4 => "cf-av-4",
        _ => "cf-av-5",
    }
}

/// Extract up to two uppercase initials from a display name without indexing or slicing.
#[must_use]
pub fn initials(name: &str) -> String {
    let mut words = name.split_whitespace();
    let Some(first) = words.next() else {
        return "?".to_string();
    };
    let mut out = String::new();
    if let Some(ch) = first.chars().next() {
        for upper in ch.to_uppercase() {
            out.push(upper);
        }
    }
    if let Some(second) = words.next() {
        if let Some(ch) = second.chars().next() {
            for upper in ch.to_uppercase() {
                out.push(upper);
            }
        }
    } else if let Some(ch) = first.chars().nth(1) {
        for upper in ch.to_uppercase() {
            out.push(upper);
        }
    }
    if out.is_empty() {
        "?".to_string()
    } else {
        out
    }
}

/// Format an ISO-8601 UTC timestamp (`YYYY-MM-DDTHH:MM:...`) into a compact `HH:MM` label.
#[must_use]
pub fn format_time(iso: &str) -> String {
    if let Some((_date, time_part)) = iso.split_once('T') {
        let hhmm: String = time_part.chars().take(5).collect();
        if hhmm.len() == 5 {
            return hhmm;
        }
    }
    iso.to_string()
}

/// Warm glowing ONCE Campfire flame emblem badge.
#[must_use]
pub fn flame_badge(large: bool) -> Markup {
    let cls = if large {
        "cf-flame-badge cf-flame-badge-lg"
    } else {
        "cf-flame-badge"
    };
    let icon_size = if large { "h-7 w-7" } else { "h-4 w-4" };
    maud! {
        span class=(cls) aria-hidden="true" {
            svg class=(icon_size) viewBox="0 0 24 24" fill="currentColor" {
                path d="M12.9 2.6c.4 2.4-.5 4.2-1.7 5.5-1.1 1.2-2.2 2.4-2.2 4.1 0 1.4.9 2.5 2.1 2.8-.6-.9-.6-2.1.1-3.1.5-.8 1.4-1.4 2.1-2.2.3 1.4 1.3 2.5 2.1 3.7.8 1.2 1.3 2.5 1.1 4-.3 2.4-2.4 4.1-5 4.1-3.2 0-5.8-2.5-5.8-5.9 0-2.6 1.4-4.7 3-6.7 1.3-1.6 2.8-3.4 4.2-6.3z" {}
            }
        }
    }
}

/// Render a message's floating emoji boost pills (used identically for SSR, SSE `message-created`, and SSE `boost-updated`).
#[must_use]
pub fn render_boosts(message_id: &str, boosts: &[(String, i64)], oob: bool) -> Markup {
    maud! {
        div id=(format!("boosts-{message_id}"))
            hx-swap-oob=[oob.then_some("outerHTML")]
            class="cf-boosts" {
            @for (emoji, count) in boosts {
                @let hx_vals = serde_json::to_string(&json!({ "emoji": emoji }))
                    .unwrap_or_else(|_| "{}".to_string());
                button class="cf-boost-pill cf-boost-active"
                       type="button"
                       hx-post=(format!("/web/messages/{message_id}/boosts"))
                       hx-vals=(hx_vals)
                       hx-swap="none" {
                    (emoji) " " (count)
                }
            }
            button class="cf-boost-pill cf-boost-add"
                   type="button"
                   hx-post=(format!("/web/messages/{message_id}/boosts"))
                   hx-vals=r#"{"emoji":"🔥"}"#
                   hx-swap="none"
                   title="Boost with fire" { "+ 🔥" }
            button class="cf-boost-pill cf-boost-add"
                   type="button"
                   hx-post=(format!("/web/messages/{message_id}/boosts"))
                   hx-vals=r#"{"emoji":"👍"}"#
                   hx-swap="none"
                   title="Boost with thumbs up" { "+ 👍" }
        }
    }
}

/// Render a single ONCE Campfire conversational message row (shared by SSR, live SSE post, and FTS5 search).
#[must_use]
pub fn render_message(
    id: &str,
    author_name: &str,
    body: &str,
    created_at: &str,
    attachment_blob_id: Option<&str>,
    boosts: Option<&[(String, i64)]>,
) -> Markup {
    let av_cls = format!("cf-avatar {}", avatar_class(author_name));
    let av_text = initials(author_name);
    let time_label = format_time(created_at);

    maud! {
        article id=(format!("msg-{id}")) class="cf-msg" {
            div class=(av_cls) aria-hidden="true" { (av_text) }
            div class="min-w-0 flex-1" {
                div class="cf-msg-meta" {
                    strong class="cf-msg-author" { (author_name) }
                    time class="cf-msg-time" datetime=(created_at) title=(created_at) { (time_label) }
                }
                @if !body.is_empty() {
                    p class="cf-msg-body" { (body) }
                }
                @if let Some(blob_id) = attachment_blob_id {
                    @let short_id: String = blob_id.chars().take(12).collect();
                    a class="cf-attachment-chip"
                      href=(format!("/uploads/{blob_id}"))
                      target="_blank"
                      rel="noopener" {
                        svg class="h-3.5 w-3.5 shrink-0" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" {
                            path d="m21.44 11.05-9.19 9.19a6 6 0 0 1-8.49-8.49l8.57-8.57A4 4 0 1 1 18 8.84l-8.59 8.57a2 2 0 0 1-2.83-2.83l8.49-8.48" {}
                        }
                        span { "Attachment · " (short_id) }
                    }
                }
                @if let Some(msg_boosts) = boosts {
                    (render_boosts(id, msg_boosts, false))
                }
            }
        }
    }
}
