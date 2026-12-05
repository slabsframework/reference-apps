use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub const THEME_COOKIE_NAME: &str = "beacon_theme";

pub fn resolve_theme(ctx: &AppCtx, jar: &CookieJar) -> Theme {
    match ctx.auth.verify_cookie(jar, THEME_COOKIE_NAME).as_deref() {
        Some("light") => Theme::Light,
        Some("dark") => Theme::Dark,
        Some("system") => Theme::System,
        _ => ctx.config.default_theme,
    }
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
            tagline: "Real-time service health and incident updates.".to_string(),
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

pub fn status_accent_class(status: &str) -> &'static str {
    match status {
        "up" | "resolved" | "operational" => "accent-emerald",
        "degraded" | "monitoring" | "identified" => "accent-amber",
        "down" | "investigating" | "critical" | "major" | "major_outage" => "accent-rose",
        _ => "accent-slate",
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

pub fn shell(
    ctx: &AppCtx,
    brand: &Brand,
    session: Option<&Session>,
    title: &str,
    flash: Option<&Flash>,
    body: Markup,
) -> Markup {
    shell_themed(
        ctx,
        brand,
        session,
        ctx.config.default_theme,
        title,
        flash,
        body,
    )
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

    let theme_btn = |target: Theme| -> &'static str {
        if theme == target {
            "theme-toggle-btn theme-toggle-btn-active"
        } else {
            "theme-toggle-btn"
        }
    };

    html::Page::new(
        page_title,
        maud! {
            a href="#main-content" class="skip-link" { "Skip to content" }
            div class="min-h-screen flex flex-col beacon-canvas" {
                header class="bc-header" {
                    div class="mx-auto w-full max-w-4xl px-4 sm:px-6 h-14 flex items-center justify-between gap-3" {
                        a href=(crate::routes::status::show_status()) class="flex items-center gap-2.5 font-semibold tracking-tight text-foreground" {
                            @if let Some(ref blob_id) = brand.logo_blob_id {
                                img src=(crate::routes::status::serve_logo(blob_id)) alt=(brand.site_name) width="32" height="32" class="h-8 w-8 rounded-lg object-cover border border-border";
                            } @else {
                                span class="bc-brand-mark" aria-hidden="true" {
                                    svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" {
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

                            form method="post" action=(crate::routes::status::set_prefs()) class="theme-toggle" aria-label="Theme preference" {
                                button
                                    type="submit"
                                    name="theme"
                                    value="light"
                                    aria-pressed=(if theme == Theme::Light { "true" } else { "false" })
                                    class=(theme_btn(Theme::Light))
                                { "Light" }
                                button
                                    type="submit"
                                    name="theme"
                                    value="dark"
                                    aria-pressed=(if theme == Theme::Dark { "true" } else { "false" })
                                    class=(theme_btn(Theme::Dark))
                                { "Dark" }
                                button
                                    type="submit"
                                    name="theme"
                                    value="system"
                                    aria-pressed=(if theme == Theme::System { "true" } else { "false" })
                                    class=(theme_btn(Theme::System))
                                { "System" }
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
            aria-label="Live Probe Stream"
        {
            div class="probe-terminal-header" {
                div class="probe-terminal-title" {
                    span class="probe-window-dots" aria-hidden="true" {
                        span class="probe-window-dot probe-window-dot-red" {}
                        span class="probe-window-dot probe-window-dot-amber" {}
                        span class="probe-window-dot probe-window-dot-green" {}
                    }
                    span class="probe-terminal-cmd" {
                        strong { "Live Probe Stream" }
                        "  ·  tail -f "
                        (crate::routes::realtime::status_sse())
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
                                "—"
                            }
                        }
                        span class=(format!("probe-status probe-status-{tone}")) { (label) }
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
}
