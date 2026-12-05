use axum_extra::extract::cookie::{Cookie, SameSite};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub const THEME_COOKIE_NAME: &str = "beacon_theme";
const HEARTBEAT_SECRET_COOKIE_NAME: &str = "beacon_hb_secret";

pub fn resolve_theme(ctx: &AppCtx, jar: &CookieJar) -> Theme {
    match ctx.auth.verify_cookie(jar, THEME_COOKIE_NAME).as_deref() {
        Some("light") => Theme::Light,
        Some("dark") => Theme::Dark,
        Some("system") => Theme::System,
        _ => ctx.config.default_theme,
    }
}

/// Store a one-time encrypted heartbeat secret in a signed HttpOnly cookie scoped to `monitor_id`
/// so the detail page can show a persistent copyable callout instead of a 4.5s toast.
pub fn set_one_time_heartbeat_secret(
    ctx: &AppCtx,
    jar: CookieJar,
    monitor_id: &str,
    secret: &str,
) -> CookieJar {
    let payload = format!("{monitor_id}|{secret}");
    let Ok(encrypted) = ctx.auth.encrypt_str("hb_flash_v1", &payload) else {
        return jar;
    };
    let Ok(cookie) = ctx.auth.sign_cookie(
        HEARTBEAT_SECRET_COOKIE_NAME,
        &encrypted,
        std::time::Duration::from_secs(180),
    ) else {
        return jar;
    };
    jar.add(cookie)
}

/// Read and clear the one-time encrypted heartbeat secret cookie if it matches `monitor_id`.
pub fn take_one_time_heartbeat_secret(
    ctx: &AppCtx,
    jar: CookieJar,
    monitor_id: &str,
) -> (CookieJar, Option<String>) {
    let Some(raw) = ctx.auth.verify_cookie(&jar, HEARTBEAT_SECRET_COOKIE_NAME) else {
        return (jar, None);
    };

    let Ok(decrypted) = ctx.auth.decrypt_str("hb_flash_v1", &raw) else {
        let removal = Cookie::build((HEARTBEAT_SECRET_COOKIE_NAME, ""))
            .path("/")
            .http_only(true)
            .same_site(SameSite::Lax)
            .secure(ctx.auth.cookie_secure())
            .build();
        return (jar.remove(removal), None);
    };

    let Some((stored_monitor_id, secret)) = decrypted.split_once('|') else {
        return (jar, None);
    };

    if stored_monitor_id != monitor_id {
        return (jar, None);
    }

    let removal = Cookie::build((HEARTBEAT_SECRET_COOKIE_NAME, ""))
        .path("/")
        .http_only(true)
        .same_site(SameSite::Lax)
        .secure(ctx.auth.cookie_secure())
        .build();
    (jar.remove(removal), Some(secret.to_string()))
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Brand {
    pub site_name: String,
    pub tagline: String,
    pub logo_blob_id: Option<String>,
}

impl Default for Brand {
    fn default() -> Self {
        Self {
            site_name: "Beacon Status".to_string(),
            tagline: "Live endpoint checks and incident updates.".to_string(),
            logo_blob_id: None,
        }
    }
}

pub async fn load_brand(ctx: &AppCtx) -> Brand {
    match sqlx::query_as::<_, Brand>(
        "SELECT site_name, tagline, logo_blob_id FROM settings WHERE id = 'default'",
    )
    .fetch_optional(ctx.db.reader())
    .await
    {
        Ok(Some(brand)) => brand,
        _ => Brand::default(),
    }
}

pub fn status_badge(status: &str) -> Markup {
    let (label, pill_cls, dot_cls) = match status {
        "up" => (
            "Operational",
            "status-pill pill-up",
            "beacon-dot beacon-dot-up",
        ),
        "resolved" => (
            "Resolved",
            "status-pill pill-up",
            "beacon-dot beacon-dot-up",
        ),
        "degraded" => (
            "Degraded",
            "status-pill pill-degraded",
            "beacon-dot beacon-dot-degraded",
        ),
        "monitoring" => (
            "Monitoring",
            "status-pill pill-degraded",
            "beacon-dot beacon-dot-degraded",
        ),
        "identified" => (
            "Identified",
            "status-pill pill-degraded",
            "beacon-dot beacon-dot-degraded",
        ),
        "down" => (
            "Outage",
            "status-pill pill-down",
            "beacon-dot beacon-dot-down",
        ),
        "investigating" => (
            "Investigating",
            "status-pill pill-down",
            "beacon-dot beacon-dot-down",
        ),
        "critical" | "major" => (
            "Outage",
            "status-pill pill-down",
            "beacon-dot beacon-dot-down",
        ),
        _ => (
            "Pending",
            "status-pill pill-pending",
            "beacon-dot beacon-dot-pending",
        ),
    };
    maud! {
        span class=(pill_cls) {
            span class=(dot_cls) aria-hidden="true" {}
            span { (label) }
        }
    }
}

pub fn severity_badge(severity: &str) -> Markup {
    let (label, pill_cls) = match severity {
        "critical" => ("Critical", "status-pill pill-down"),
        "major" => ("Major", "status-pill pill-degraded"),
        "minor" => ("Minor", "status-pill pill-info"),
        _ => (severity, "status-pill pill-pending"),
    };
    maud! {
        span class=(pill_cls) { (label) }
    }
}

/// Unified 24x24 Lucide-style stroke icons (`stroke-width="1.9"`).
#[must_use]
pub fn icon_check_circle(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            circle cx="12" cy="12" r="9.5" {}
            path d="m8.5 12.2 2.4 2.4 4.8-5" {}
        }
    }
}

#[must_use]
pub fn icon_info_circle(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            circle cx="12" cy="12" r="9.5" {}
            path d="M12 16v-4" {}
            path d="M12 8h.01" {}
        }
    }
}

#[must_use]
pub fn icon_alert_triangle(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3Z" {}
            path d="M12 9v4" {}
            path d="M12 17h.01" {}
        }
    }
}

#[must_use]
pub fn icon_x_circle(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            circle cx="12" cy="12" r="9.5" {}
            path d="m15 9-6 6" {}
            path d="m9 9 6 6" {}
        }
    }
}

#[must_use]
pub fn icon_close(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            path d="M18 6 6 18" {}
            path d="m6 6 12 12" {}
        }
    }
}

#[must_use]
pub fn icon_check(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            path d="M20 6 9 17l-5-5" {}
        }
    }
}

#[must_use]
pub fn icon_arrow_right(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            path d="M5 12h14" {}
            path d="m13 6 6 6-6 6" {}
        }
    }
}

#[must_use]
pub fn icon_chevron_up(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            path d="m18 15-6-6-6 6" {}
        }
    }
}

#[must_use]
pub fn icon_chevron_down(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            path d="m6 9 6 6 6-6" {}
        }
    }
}

pub fn format_timestamp(raw: &str) -> Markup {
    let display = chrono::DateTime::parse_from_rfc3339(raw)
        .map(|dt| {
            dt.with_timezone(&chrono::Utc)
                .format("%b %-d, %Y · %H:%M UTC")
                .to_string()
        })
        .unwrap_or_else(|_| raw.to_string());
    maud! {
        time datetime=(raw) title=(raw) class="font-mono" { (display) }
    }
}

pub fn shell_themed(
    ctx: &AppCtx,
    brand: &Brand,
    session: Option<&Session>,
    theme: Theme,
    title: &str,
    flash: Option<&Flash>,
    body: Markup,
) -> Markup {
    let page_title = if title.is_empty() {
        brand.site_name.clone()
    } else {
        format!("{title} · {}", brand.site_name)
    };

    let nav_pill = |active: bool| -> &'static str {
        if active {
            "bc-nav-link bc-nav-link-active"
        } else {
            "bc-nav-link"
        }
    };

    let (theme_pref, next_theme, theme_label) = match theme {
        Theme::Light => ("light", "dark", "Switch theme to dark"),
        Theme::Dark => ("dark", "system", "Switch theme to system"),
        Theme::System => ("system", "light", "Switch theme to light"),
    };

    html::Page::new(
        page_title,
        maud! {
            a href="#main-content" class="skip-link" { "Skip to content" }
            div class="min-h-screen flex flex-col beacon-canvas" {
                header class="bc-header" {
                    div class="mx-auto w-full max-w-4xl px-4 sm:px-6 min-h-14 py-2 flex flex-wrap items-center justify-between gap-x-3 gap-y-2" {
                        a href=(crate::routes::status::show_status()) class="flex items-center gap-2.5 font-semibold tracking-tight text-foreground shrink-0" {
                            @if let Some(ref blob_id) = brand.logo_blob_id {
                                img src=(crate::routes::status::serve_logo(blob_id)) alt=(brand.site_name) width="32" height="32" class="h-8 w-8 rounded-lg object-cover border border-border";
                            } @else {
                                span class="bc-brand-mark" aria-hidden="true" {
                                    svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" {
                                        circle cx="12" cy="12" r="2.5" fill="currentColor" stroke="none" {}
                                        path d="M16.24 7.76a6 6 0 0 1 0 8.49" {}
                                        path d="M7.76 16.24a6 6 0 0 1 0-8.49" {}
                                        path d="M19.07 4.93a10 10 0 0 1 0 14.14" opacity="0.55" {}
                                        path d="M4.93 19.07a10 10 0 0 1 0-14.14" opacity="0.55" {}
                                    }
                                }
                            }
                            span class="text-[0.95rem] font-semibold tracking-[-0.02em]" translate="no" { (brand.site_name) }
                        }

                        nav aria-label="Primary" class="flex flex-wrap items-center gap-1 text-sm" {
                            a
                                href=(crate::routes::status::show_status())
                                class=(nav_pill(title.is_empty()))
                                aria-current=[if title.is_empty() { Some("page") } else { None }]
                            { "Status" }
                            a
                                href=(crate::routes::incidents::list_incidents())
                                class=(nav_pill(title == "Incidents"))
                                aria-current=[if title == "Incidents" { Some("page") } else { None }]
                            { "Incidents" }
                            @if let Some(ses) = session {
                                a
                                    href=(crate::routes::monitors::list_monitors())
                                    class=(nav_pill(title == "Monitors"))
                                    aria-current=[if title == "Monitors" { Some("page") } else { None }]
                                { "Monitors" }
                                @if ses.role == "admin" {
                                    a
                                        href=(crate::routes::settings::show_settings())
                                        class=(nav_pill(title == "Settings"))
                                        aria-current=[if title == "Settings" { Some("page") } else { None }]
                                    { "Settings" }
                                }
                            }

                            span class="bc-nav-sep hidden sm:inline-block" aria-hidden="true" {}

                            form method="post" action=(crate::routes::status::set_prefs()) class="inline-flex" aria-label="Theme preference" {
                                button
                                    id="theme-toggle"
                                    type="submit"
                                    name="theme"
                                    value=(next_theme)
                                    class="theme-toggle"
                                    data-theme-pref=(theme_pref)
                                    aria-label=(theme_label)
                                    title=(theme_label)
                                {
                                    svg class="icon-system" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" {
                                        rect x="2" y="3" width="20" height="14" rx="2.5" {}
                                        line x1="2.5" y1="13.5" x2="21.5" y2="13.5" {}
                                        path d="M9.5 17L8 21h8l-1.5-4" {}
                                    }
                                    svg class="icon-sun" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" {
                                        circle cx="12" cy="12" r="4" {}
                                        path d="M12 2v2" {}
                                        path d="M12 20v2" {}
                                        path d="m4.93 4.93 1.41 1.41" {}
                                        path d="m17.66 17.66 1.41 1.41" {}
                                        path d="M2 12h2" {}
                                        path d="M20 12h2" {}
                                        path d="m6.34 17.66-1.41 1.41" {}
                                        path d="m19.07 4.93-1.41 1.41" {}
                                    }
                                    svg class="icon-moon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" {
                                        path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z" {}
                                    }
                                }
                            }

                            @if let Some(ses) = session {
                                form method="post" action=(crate::routes::auth::logout()) class="inline ml-1" {
                                    input type="hidden" name="csrf_token" value=(html::csrf_token(&ctx.auth, &ses.id));
                                    button type="submit" class="btn-outline btn-sm" { "Sign out" }
                                }
                            } @else {
                                a href=(crate::routes::auth::show_login()) class="btn-outline btn-sm ml-1" { "Sign in" }
                            }
                        }
                    }
                }

                main id="main-content" class="flex-1 mx-auto w-full max-w-4xl px-4 sm:px-6 py-8 sm:py-10 space-y-7" {
                    (body)
                }

                (flash_toast(flash))

                footer class="bc-footer" {
                    div class="mx-auto w-full max-w-4xl px-4 sm:px-6 py-5 flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground" {
                        div class="flex items-center gap-2" {
                            span class="beacon-dot beacon-dot-up" aria-hidden="true" {}
                            span { (brand.site_name) " · " (brand.tagline) }
                        }
                        span class="font-mono" { "Powered by Slabs v0.14.1" }
                    }
                }
            }
        },
    )
    .theme(theme)
    .description(brand.tagline.clone())
    .stylesheets(&ctx.assets.stylesheet_urls())
    .scripts(&ctx.assets.behavior_urls())
    .render()
}

/// Render a floating, dismissible, auto-hiding toast for one-shot [`Flash`] messages.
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
                        FlashKind::Success => { (icon_check_circle("h-4 w-4")) }
                        FlashKind::Info => { (icon_info_circle("h-4 w-4")) }
                        FlashKind::Warning => { (icon_alert_triangle("h-4 w-4")) }
                        FlashKind::Error => { (icon_x_circle("h-4 w-4")) }
                    }
                }
                p class="flash-toast-message" { (flash.message) }
                button
                    type="button"
                    class="flash-toast-close"
                    aria-label="Dismiss notification"
                    data-toast-close=""
                {
                    (icon_close("h-3.5 w-3.5"))
                }
                span class="flash-toast-progress" aria-hidden="true" {}
            }
        }
    }
}

/// Minimal probe seed row rendered in the Live Probe Stream terminal on first paint.
pub struct SeedProbe<'a> {
    pub name: &'a str,
    pub status: &'a str,
    pub status_code: Option<i64>,
    pub latency_ms: Option<i64>,
    pub checked_at: &'a str,
}

fn format_clock_time(iso: &str) -> String {
    if let Some((_date, rest)) = iso.split_once('T') {
        let hhmmss: String = rest.chars().take(8).collect();
        if hhmmss.len() == 8 {
            return hhmmss;
        }
    }
    "--:--:--".to_string()
}

/// Render the Live Probe Stream terminal seeded with the latest checks and an animated waiting row.
#[must_use]
pub fn render_probe_terminal(seeded: &[SeedProbe<'_>]) -> Markup {
    maud! {
        section
            id="probe-terminal"
            class="probe-terminal"
            data-probe-terminal=""
            data-sse-url=(crate::routes::realtime::status_sse())
            aria-label="Live probe stream"
        {
            div class="probe-terminal-header" {
                div class="probe-terminal-title" {
                    span class="probe-window-dots" aria-hidden="true" {
                        span class="probe-window-dot probe-window-dot-red" {}
                        span class="probe-window-dot probe-window-dot-amber" {}
                        span class="probe-window-dot probe-window-dot-green" {}
                    }
                    span class="probe-terminal-cmd" {
                        strong { "Live probe stream" }
                        span class="probe-terminal-subcmd" {
                            "  ·  tail -f "
                            (crate::routes::realtime::status_sse())
                        }
                    }
                }
                div class="probe-terminal-controls" {
                    span class="probe-conn" data-terminal-conn="" data-state="connected" {
                        span class="probe-conn-dot" aria-hidden="true" {}
                        span data-terminal-conn-label="" { "Connected" }
                    }
                    button
                        type="button"
                        class="probe-ctrl-btn"
                        data-terminal-pause=""
                        aria-pressed="false"
                    {
                        "Pause"
                    }
                    button
                        type="button"
                        class="probe-ctrl-btn"
                        data-terminal-clear=""
                    {
                        "Clear"
                    }
                }
            }

            div
                class="probe-terminal-body"
                data-terminal-body=""
                role="log"
                aria-live="polite"
                aria-relevant="additions"
                aria-label="Live probe results"
            {
                @for probe in seeded {
                    @let tone = match probe.status {
                        "up" => "up",
                        "degraded" => "degraded",
                        "down" => "down",
                        _ => "pending",
                    };
                    @let label = match probe.status {
                        "up" => "UP",
                        "degraded" => "DEGRADED",
                        "down" => "DOWN",
                        _ => "PENDING",
                    };
                    @let code_cls = match probe.status_code {
                        Some(200..=299) => "probe-code probe-code-ok",
                        Some(300..=499) => "probe-code probe-code-warn",
                        Some(_) => "probe-code probe-code-err",
                        None => "probe-code probe-code-muted",
                    };
                    @let lat_cls = match probe.latency_ms {
                        Some(ms) if ms >= 800 => "probe-latency probe-latency-slow",
                        Some(ms) if ms >= 300 => "probe-latency probe-latency-warn",
                        _ => "probe-latency probe-latency-fast",
                    };
                    div class=(format!("probe-line probe-line-{tone}")) {
                        time class="probe-ts" datetime=(probe.checked_at) title=(probe.checked_at) {
                            (format_clock_time(probe.checked_at))
                        }
                        span class="probe-tag probe-tag-probe" { "PROBE" }
                        span class="probe-name" { (probe.name) }
                        span class=(code_cls) {
                            @if let Some(code) = probe.status_code {
                                "HTTP " (code)
                            } @else {
                                "PENDING"
                            }
                        }
                        span class=(lat_cls) {
                            @if let Some(ms) = probe.latency_ms {
                                (ms) " ms"
                            } @else {
                                "N/A"
                            }
                        }
                        span class=(format!("probe-status probe-status-{tone}")) { (label) }
                    }
                }
            }

            div class="probe-waiting" data-terminal-waiting="" {
                div class="probe-waiting-left" {
                    span class="probe-radar" aria-hidden="true" {
                        span class="probe-radar-ring" {}
                        span class="probe-radar-pulse" {}
                    }
                    span {
                        span data-waiting-text="" { "Listening for next probe" }
                        span class="probe-cursor" aria-hidden="true" {}
                    }
                }
                span class="probe-waiting-meta" data-waiting-elapsed="" { "0s" }
            }
        }
    }
}

/// Render the public logged-out marketing hero anchored with real live telemetry.
#[must_use]
pub fn render_marketing_hero(
    overall_status: &str,
    overall_label: &str,
    up_count: usize,
    total_count: usize,
    avg_latency: Option<i64>,
) -> Markup {
    let pill_cls = match overall_status {
        "major_outage" => "status-pill pill-down",
        "degraded" => "status-pill pill-degraded",
        _ => "status-pill pill-up",
    };
    let dot_cls = match overall_status {
        "major_outage" => "beacon-dot beacon-dot-down",
        "degraded" => "beacon-dot beacon-dot-degraded",
        _ => "beacon-dot beacon-dot-up",
    };

    maud! {
        section class="bc-mkt-hero" data-overall-status=(overall_status) {
            div class="bc-mkt-hero-inner" {
                a href="#live-status" class=(pill_cls) {
                    span class=(dot_cls) aria-hidden="true" {}
                    span { (overall_label) }
                    @if total_count > 0 {
                        span class="opacity-60" aria-hidden="true" { "·" }
                        span class="font-mono" { (up_count) "/" (total_count) " healthy" }
                    }
                    @if let Some(ms) = avg_latency {
                        span class="opacity-60" aria-hidden="true" { "·" }
                        span class="font-mono" { (ms) " ms" }
                    }
                }

                h1 class="bc-mkt-headline" {
                    "Monitor HTTP endpoints every 60 seconds."
                    br;
                    span class="bc-mkt-headline-muted" { "Publish live status from one Rust binary." }
                }

                p class="bc-mkt-subhead" {
                    "Beacon checks your URLs from SQLite, sends email and webhook alerts on failure, and streams probe results over Server-Sent Events. No external broker or JavaScript build step."
                }

                div class="bc-mkt-actions" {
                    a href=(format!("{}#create-account", crate::routes::auth::show_login())) class="btn btn-lg" {
                        "Create an account"
                        (icon_arrow_right("h-4 w-4"))
                    }
                    a href="#subscribe" class="btn-outline btn-lg" {
                        "Subscribe to alerts"
                    }
                }

                ul class="bc-mkt-proof" aria-label="Product highlights" {
                    li { "Checks every 60 seconds" }
                    li { "Email and webhook alerts" }
                    li { "Self-hosted with SQLite" }
                }
            }
        }
    }
}

/// Render the 3-card product feature bento grid shown only to logged-out visitors.
#[must_use]
pub fn render_marketing_bento() -> Markup {
    maud! {
        section class="space-y-3" aria-label="How Beacon runs" {
            div class="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1" {
                h2 class="text-base font-semibold tracking-[-0.015em]" { "How Beacon runs" }
                span class="text-xs text-muted-foreground" { "One binary, backed by SQLite" }
            }
            div class="bc-bento-grid" {
                article class="bc-bento-card" {
                    span class="bc-bento-icon" aria-hidden="true" {
                        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" {
                            path d="M22 12h-4l-3 9L9 3l-3 9H2" {}
                        }
                    }
                    h3 class="text-sm font-semibold text-foreground" { "Scheduled HTTP checks" }
                    p class="text-xs leading-relaxed text-muted-foreground" {
                        "Beacon probes each endpoint every 60 seconds and blocks private network targets. It encrypts authorization headers with AES-256-GCM and accepts signed HMAC heartbeats."
                    }
                }
                article class="bc-bento-card" {
                    span class="bc-bento-icon" aria-hidden="true" {
                        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" {
                            path d="M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9" {}
                            path d="M10.3 21a1.94 1.94 0 0 0 3.4 0" {}
                        }
                    }
                    h3 class="text-sm font-semibold text-foreground" { "Email and webhook alerts" }
                    p class="text-xs leading-relaxed text-muted-foreground" {
                        "Two failed checks open an incident and send signed webhook payloads. Subscribers confirm by email, and responders track active presence over WebSockets."
                    }
                }
                article class="bc-bento-card" {
                    span class="bc-bento-icon" aria-hidden="true" {
                        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" {
                            rect width="18" height="18" x="3" y="3" rx="2" {}
                            path d="m10 9-3 3 3 3" {}
                            path d="m14 15 3-3-3-3" {}
                        }
                    }
                    h3 class="text-sm font-semibold text-foreground" { "Single-binary deployment" }
                    p class="text-xs leading-relaxed text-muted-foreground" {
                        "The server compiles to one 44 MB Rust binary with embedded SQLite and Litestream backups. It runs without Redis, Postgres, or a Node.js runtime."
                    }
                }
            }
        }
    }
}

/// Render the closing subscribe and sign-up band shown only to logged-out visitors.
#[must_use]
pub fn render_subscribe_cta() -> Markup {
    maud! {
        section id="subscribe" class="bc-cta-band" {
            div class="space-y-1.5 max-w-md" {
                h2 class="text-base font-semibold tracking-[-0.015em] text-foreground" {
                    "Subscribe to incident emails"
                }
                p class="text-xs leading-relaxed text-muted-foreground" {
                    "Enter your email to get notified when an incident opens or resolves. You can also "
                    a href=(format!("{}#create-account", crate::routes::auth::show_login())) class="font-medium text-foreground underline underline-offset-4 hover:opacity-80" {
                        "create an account"
                    }
                    " to manage monitors and receive alerts right away."
                }
            }
            div id="subscribe-slot" class="w-full sm:w-auto sm:min-w-[340px]" {
                form
                    method="post"
                    action=(crate::routes::subscribers::subscribe())
                    hx-post=(crate::routes::subscribers::subscribe())
                    hx-target="#subscribe-slot"
                    hx-swap="innerHTML"
                    class="flex flex-col sm:flex-row items-stretch sm:items-center gap-2 w-full"
                {
                    label for="subscriber-email" class="sr-only" { "Email address" }
                    input
                        id="subscriber-email"
                        type="email"
                        name="email"
                        autocomplete="email"
                        spellcheck="false"
                        required
                        placeholder="you@company.com"
                        class="input flex-1 min-w-0";
                    button type="submit" class="btn" { "Subscribe" }
                }
            }
        }
    }
}

/// Render a zero-JS, responsive Basecoat bug-report form posting multipart data to `/support/report_bug`.
pub fn bug_report_form(source_file: &str) -> Markup {
    maud! {
        form
            method="post"
            action=(crate::routes::support::report_bug())
            enctype="multipart/form-data"
            class="form grid gap-4 w-full max-w-2xl"
        {
            input type="hidden" name="source_file" value=(source_file);
            div class="grid gap-1.5" {
                label for="bug-report-title" class="label" { "Summary, optional" }
                input
                    id="bug-report-title"
                    name="title"
                    type="text"
                    maxlength="200"
                    placeholder="Short summary of what went wrong"
                    class="input w-full";
            }
            div class="grid gap-1.5" {
                label for="bug-report-description" class="label" { "What happened?" }
                textarea
                    id="bug-report-description"
                    name="description"
                    required
                    minlength="3"
                    maxlength="4000"
                    rows="5"
                    placeholder="Describe what you expected and what happened instead."
                    class="textarea w-full" {}
            }
            div class="grid gap-1.5" {
                label for="bug-report-attachments" class="label" {
                    "Attachments, up to 3 files"
                }
                input
                    id="bug-report-attachments"
                    name="attachments"
                    type="file"
                    multiple
                    accept="image/png,image/jpeg,image/webp,image/gif,video/mp4,video/webm,text/plain,.txt,.log"
                    aria-describedby="bug-report-attachments-hint"
                    class="input w-full";
                p id="bug-report-attachments-hint" class="text-xs text-muted-foreground" {
                    "Accepted formats: PNG, JPEG, WebP, GIF, MP4, WebM, TXT, and LOG."
                }
            }
            button type="submit" class="btn w-full sm:w-auto justify-self-start" { "Submit bug report" }
        }
    }
}
