use serde_json::json;
use slabs::prelude::*;
use time::{format_description::FormatItem, macros::format_description, Date};

const DAY_KEY_FORMAT: &[FormatItem<'static>] = format_description!("[year]-[month]-[day]");
const DAY_LABEL_FORMAT: &[FormatItem<'static>] =
    format_description!("[month repr:short] [day padding:none], [year]");

use crate::discovered_slabs::_icons;

const DEFAULT_DESCRIPTION: &str = "Real-time group chat built on Slabs Transaction Scripts.";

/// Render a full Campfire HTML5 page with shared metadata, automatic OS light/dark theme, and versioned assets.
pub fn page(ctx: &AppCtx, title: &str, description: Option<&str>, body: Markup) -> Markup {
    let wrapped = if crate::is_demo_mode() {
        maud! {
            div class="cf-demo-banner" role="note" {
                "Public read-only demo · Locked example account (posting & sign-ups disabled) · "
                a class="cf-link font-semibold" href="https://github.com/slabsframework/reference-apps/tree/main/campfire" target="_blank" rel="noopener noreferrer" {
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
        // Every page is a sign-in screen or a private workspace, so none belongs in a search index.
        .robots(Robots::NoIndexNoFollow)
        .icon(ctx.assets.url("icon.svg"))
        .apple_touch_icon(ctx.assets.url("icon-512.png"))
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
                        FlashKind::Success | FlashKind::Info => {
                            (_icons::check("h-3.5 w-3.5"))
                        }
                        FlashKind::Warning | FlashKind::Error => {
                            (_icons::alert("h-3.5 w-3.5"))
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
                    (_icons::remove("h-3 w-3"))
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

/// Extract the `YYYY-MM-DD` day prefix from an ISO-8601 timestamp without slicing.
#[must_use]
pub fn day_key(iso: &str) -> Option<&str> {
    let date_part = iso
        .split_once('T')
        .map(|(d, _)| d)
        .or_else(|| iso.split_once(' ').map(|(d, _)| d))
        .unwrap_or(iso);
    (date_part.len() == 10).then_some(date_part)
}

/// Format a `YYYY-MM-DD` date key into a readable day divider label (e.g. `Dec 5, 2026`).
#[must_use]
pub fn format_day_label(day: &str) -> String {
    Date::parse(day, DAY_KEY_FORMAT)
        .ok()
        .and_then(|d| d.format(DAY_LABEL_FORMAT).ok())
        .unwrap_or_else(|| day.to_string())
}

/// Format an ISO-8601 UTC timestamp (`YYYY-MM-DDTHH:MM:...` or `YYYY-MM-DD HH:MM:...`) into a compact `HH:MM` label.
#[must_use]
pub fn format_time(iso: &str) -> String {
    if let Some((_date, time_part)) = iso.split_once('T').or_else(|| iso.split_once(' ')) {
        let hhmm: String = time_part.chars().take(5).collect();
        if hhmm.len() == 5 {
            return hhmm;
        }
    }
    iso.to_string()
}

/// Original geometric flame emblem badge for Slabs Campfire.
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

/// Render a message's nested emoji boost pills (used identically for SSR, SSE `message-created`, and SSE `boost-updated`).
#[must_use]
pub fn render_boosts(message_id: &str, boosts: &[(String, i64)], oob: bool) -> Markup {
    let boost_url = crate::routes::web::toggle_boost_form(message_id);
    maud! {
        div id=(format!("boosts-{message_id}"))
            hx-swap-oob=[oob.then_some("outerHTML")]
            class="cf-boosts" {
            @for (emoji, count) in boosts {
                @let hx_vals = serde_json::to_string(&json!({ "emoji": emoji }))
                    .unwrap_or_else(|_| "{}".to_string());
                button class="cf-boost-pill cf-boost-active"
                       type="button"
                       hx-post=(boost_url)
                       hx-vals=(hx_vals)
                       hx-swap="none" {
                    (emoji) " " (count)
                }
            }
            button class="cf-boost-pill cf-boost-add"
                   type="button"
                   hx-post=(boost_url)
                   hx-vals=r#"{"emoji":"🔥"}"#
                   hx-swap="none"
                   title="Boost with fire" {
                (_icons::boost("h-3 w-3"))
                span { "+ 🔥" }
            }
            button class="cf-boost-pill cf-boost-add"
                   type="button"
                   hx-post=(boost_url)
                   hx-vals=r#"{"emoji":"👍"}"#
                   hx-swap="none"
                   title="Boost with thumbs up" { "+ 👍" }
        }
    }
}

/// View model for rendering a Campfire message bubble.
pub struct MessageView<'a> {
    pub id: &'a str,
    pub author_id: Option<&'a str>,
    pub author_name: &'a str,
    pub body: &'a str,
    pub created_at: &'a str,
    pub attachment_blob_id: Option<&'a str>,
    pub boosts: Option<&'a [(String, i64)]>,
    pub is_me: bool,
    pub is_threaded: bool,
    pub day_separator: Option<&'a str>,
}

/// Render a single ONCE Campfire message bubble with overlapping avatar, optional day separator, and nested boosts.
#[must_use]
pub fn render_message(msg: &MessageView<'_>) -> Markup {
    let av_cls = format!("cf-avatar cf-msg-avatar {}", avatar_class(msg.author_name));
    let av_text = initials(msg.author_name);
    let time_label = format_time(msg.created_at);
    let msg_day = day_key(msg.created_at);

    let mut article_cls = String::from("cf-msg");
    if msg.is_me {
        article_cls.push_str(" cf-msg-me");
    }
    if msg.is_threaded {
        article_cls.push_str(" cf-msg-threaded");
    }

    maud! {
        article id=(format!("msg-{}", msg.id))
                class=(article_cls)
                data-author-id=[msg.author_id]
                data-msg-day=[msg_day] {
            @if let Some(day_label) = msg.day_separator {
                h2 class="cf-day-sep" {
                    span { (day_label) }
                }
            }
            figure class=(av_cls) aria-hidden="true" { (av_text) }
            div class="cf-msg-body-wrap" {
                div class="cf-msg-bubble" {
                    div class="cf-msg-meta" {
                        strong class="cf-msg-author" { (msg.author_name) }
                        time class="cf-msg-time" datetime=(msg.created_at) title=(msg.created_at) { (time_label) }
                    }
                    @if !msg.body.is_empty() {
                        p class="cf-msg-body" { (msg.body) }
                    }
                    @if let Some(blob_id) = msg.attachment_blob_id {
                        @let short_id: String = blob_id.chars().take(12).collect();
                        a class="cf-attachment-chip"
                          href=(crate::routes::uploads::download_file(blob_id))
                          target="_blank"
                          rel="noopener" {
                            (_icons::common_file_text("cf-icon-sm"))
                            span { "Attachment · " (short_id) }
                            (_icons::download("cf-icon-sm"))
                        }
                    }
                    @if let Some(msg_boosts) = msg.boosts {
                        (render_boosts(msg.id, msg_boosts, false))
                    }
                }
            }
        }
    }
}
