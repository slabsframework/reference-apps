use slabs::prelude::*;
use time::{
    format_description::{well_known::Rfc3339, FormatItem},
    macros::format_description,
    OffsetDateTime, UtcOffset,
};

use crate::discovered_slabs::_limits::ProbeType;
use crate::discovered_slabs::_seo::{seo_head_tags, PageSeo, BEACON_REPO_URL, SLABS_HOMEPAGE_URL};

const DISPLAY_TIMESTAMP_FORMAT: &[FormatItem<'static>] =
    format_description!("[month repr:short] [day padding:none], [year] · [hour]:[minute] UTC");
const SHORT_TIMESTAMP_FORMAT: &[FormatItem<'static>] =
    format_description!("[month repr:short] [day padding:none], [hour]:[minute] UTC");

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Brand {
    pub site_name: String,
    pub tagline: String,
    pub logo_blob_id: Option<String>,
}

impl Brand {
    #[must_use]
    pub fn app_default() -> Self {
        Self {
            site_name: "Beacon Probes".to_string(),
            tagline: "Live website checks and incident updates.".to_string(),
            logo_blob_id: None,
        }
    }
}

impl Default for Brand {
    fn default() -> Self {
        Self::app_default()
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
        _ => Brand::app_default(),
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
            "status-pill pill-resolved",
            "beacon-dot beacon-dot-resolved",
        ),
        "degraded" | "monitoring" | "identified" => (
            "Degraded",
            "status-pill pill-degraded",
            "beacon-dot beacon-dot-degraded",
        ),
        "maintenance" => (
            "Maintenance",
            "status-pill pill-info",
            "beacon-dot beacon-dot-monitoring",
        ),
        "down" | "investigating" | "critical" | "major" => (
            "Down",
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
pub fn icon_chevron_down(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            path d="m6 9 6 6 6-6" {}
        }
    }
}

#[must_use]
pub fn icon_chevron_left(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            path d="m15 18-6-6 6-6" {}
        }
    }
}

#[must_use]
pub fn icon_chevron_right(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            path d="m9 18 6-6-6-6" {}
        }
    }
}

#[must_use]
pub fn icon_plus(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            path d="M5 12h14" {}
            path d="M12 5v14" {}
        }
    }
}

#[must_use]
pub fn icon_minus(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            path d="M5 12h14" {}
        }
    }
}

#[must_use]
pub fn icon_bug(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            path d="m8 2 1.88 1.88" {}
            path d="M14.12 3.88 16 2" {}
            path d="M9 7.13v-1a3.003 3.003 0 1 1 6 0v1" {}
            path d="M12 20c-3.3 0-6-2.7-6-6v-3a4 4 0 0 1 4-4h4a4 4 0 0 1 4 4v3c0 3.3-2.7 6-6 6" {}
            path d="M12 20v-9" {}
            path d="M6.53 9C4.6 8.8 3 7.1 3 5" {}
            path d="M6 13H2" {}
            path d="M3 21c0-2.1 1.7-3.9 3.8-4" {}
            path d="M20.97 5c0 2.1-1.6 3.8-3.5 4" {}
            path d="M22 13h-4" {}
            path d="M17.2 17c2.1.1 3.8 1.9 3.8 4" {}
        }
    }
}

pub fn format_timestamp(raw: &str) -> Markup {
    let display = OffsetDateTime::parse(raw, &Rfc3339)
        .ok()
        .and_then(|dt| {
            dt.to_offset(UtcOffset::UTC)
                .format(DISPLAY_TIMESTAMP_FORMAT)
                .ok()
        })
        .unwrap_or_else(|| raw.to_string());
    maud! {
        time datetime=(raw) title=(raw) data-local-time="full" class="font-mono" { (display) }
    }
}

pub fn format_short_timestamp(raw: &str) -> Markup {
    let display = OffsetDateTime::parse(raw, &Rfc3339)
        .ok()
        .and_then(|dt| {
            dt.to_offset(UtcOffset::UTC)
                .format(SHORT_TIMESTAMP_FORMAT)
                .ok()
        })
        .unwrap_or_else(|| raw.to_string());
    maud! {
        time datetime=(raw) title=(raw) data-local-time="short" class="font-mono" { (display) }
    }
}

const AVATAR_TONES: u32 = 8;

/// The signed-in teammate, loaded once per page so the header can show who
/// is signed in.
#[derive(Debug, Clone)]
pub struct Viewer {
    pub name: String,
    pub initials: String,
    pub tone: u8,
}

impl Viewer {
    #[must_use]
    pub fn new(user_id: &str, name: &str) -> Self {
        let initials: String = name
            .split_whitespace()
            .filter_map(|word| word.chars().next())
            .take(2)
            .flat_map(char::to_uppercase)
            .collect();
        // Stable per person, so a teammate keeps the same color everywhere.
        let tone = user_id.bytes().fold(0u32, |acc, b| {
            acc.wrapping_mul(31).wrapping_add(u32::from(b))
        }) % AVATAR_TONES;
        Self {
            name: name.to_string(),
            initials: if initials.is_empty() {
                "?".to_string()
            } else {
                initials
            },
            tone: u8::try_from(tone).unwrap_or(0),
        }
    }
}

pub async fn load_viewer(ctx: &AppCtx, session: Option<&Session>) -> Option<Viewer> {
    let session = session?;
    let row: Option<(String,)> = sqlx::query_as("SELECT name FROM users WHERE id = ?")
        .bind(&session.user_id)
        .fetch_optional(ctx.db.reader())
        .await
        .ok()?;
    row.map(|(name,)| Viewer::new(&session.user_id, &name))
}

#[must_use]
pub fn avatar(viewer: &Viewer, size_class: &str) -> Markup {
    maud! {
        span
            class=(format!("bc-avatar bc-avatar-tone-{} {size_class}", viewer.tone))
            aria-hidden="true"
        { (viewer.initials) }
    }
}

#[derive(Clone, Copy)]
pub struct ShellNav<'a> {
    pub session: Option<&'a Session>,
    pub viewer: Option<&'a Viewer>,
    pub current_path: &'a str,
    pub active_section: &'a str,
}

impl<'a> ShellNav<'a> {
    #[must_use]
    pub fn new(session: Option<&'a Session>, current_path: &'a str) -> Self {
        Self {
            session,
            viewer: None,
            current_path,
            active_section: "",
        }
    }

    #[must_use]
    pub const fn viewer(mut self, viewer: Option<&'a Viewer>) -> Self {
        self.viewer = viewer;
        self
    }

    #[must_use]
    pub const fn section(mut self, section: &'a str) -> Self {
        self.active_section = section;
        self
    }
}

pub fn shell(
    ctx: &AppCtx,
    brand: &Brand,
    nav: &ShellNav<'_>,
    title: &str,
    flash: Option<&Flash>,
    body: Markup,
) -> Markup {
    let page_title = if title.is_empty() {
        brand.site_name.clone()
    } else {
        format!("{title} · {}", brand.site_name)
    };
    let seo = PageSeo::private_default(page_title, brand.tagline.clone(), brand.site_name.clone());
    shell_with_seo(ctx, brand, &nav.section(title), &seo, flash, body)
}

pub fn shell_with_seo(
    ctx: &AppCtx,
    brand: &Brand,
    nav: &ShellNav<'_>,
    seo: &PageSeo,
    flash: Option<&Flash>,
    body: Markup,
) -> Markup {
    let session = nav.session;
    let title = nav.active_section;
    let page_title = seo.full_title.clone();

    let nav_pill = |active: bool| -> &'static str {
        if active {
            "bc-nav-link bc-nav-link-active"
        } else {
            "bc-nav-link"
        }
    };

    let page = html::Page::new(
        page_title,
        maud! {
            a href="#main-content" class="skip-link" { "Skip to content" }
            div class="min-h-screen flex flex-col beacon-canvas" {
                header class="bc-header" {
                    nav aria-label="Primary" class="bc-nav mx-auto w-full max-w-4xl px-4 sm:px-6 text-sm" {
                        a href=(crate::routes::status::show_status()) class="bc-brand flex items-center gap-2.5 font-semibold tracking-tight text-foreground min-w-0" {
                            @if let Some(ref blob_id) = brand.logo_blob_id {
                                img src=(crate::routes::status::serve_logo(blob_id)) alt=(brand.site_name) width="32" height="32" class="h-8 w-8 rounded-lg object-cover border border-border shrink-0";
                            } @else {
                                img src=(ctx.assets.url("icon.svg")) alt="" width="32" height="32" class="h-8 w-8 shrink-0";
                            }
                            span class="bc-brand-name truncate" translate="no" { (brand.site_name) }
                        }

                        div class="bc-nav-links" {
                            // Visitors reach the status page from the logo; teammates get it as a tab.
                            @if session.is_some() {
                                a
                                    href=(crate::routes::status::show_status())
                                    class=(nav_pill(title == "Status"))
                                    aria-current=[if title == "Status" { Some("page") } else { None }]
                                { "Status" }
                            }
                            a
                                href=(crate::routes::incidents::list_incidents())
                                class=(nav_pill(title == "Incidents"))
                                aria-current=[if title == "Incidents" { Some("page") } else { None }]
                            { "Incidents" }
                            @if session.is_some() {
                                a
                                    href=(crate::routes::monitors::list_monitors())
                                    class=(nav_pill(title == "Monitors"))
                                    aria-current=[if title == "Monitors" { Some("page") } else { None }]
                                { "Monitors" }
                                a
                                    href=(crate::routes::settings::show_settings())
                                    class=(nav_pill(title == "Settings"))
                                    aria-current=[if title == "Settings" { Some("page") } else { None }]
                                { "Settings" }
                            }
                        }

                        span class="bc-nav-sep" aria-hidden="true" {}

                        div class="bc-nav-actions" {
                            @if session.is_some() {
                                a
                                    href=(crate::routes::account::show_account())
                                    class=(if title == "Account" { "bc-account-link bc-account-link-active" } else { "bc-account-link" })
                                    aria-label=(nav.viewer.map_or_else(|| "Your account".to_string(), |v| format!("Your account, signed in as {}", v.name)))
                                    title=(nav.viewer.map_or("Your account", |v| v.name.as_str()))
                                    aria-current=[if title == "Account" { Some("page") } else { None }]
                                {
                                    @if let Some(viewer) = nav.viewer {
                                        (avatar(viewer, "bc-avatar-sm"))
                                    } @else {
                                        svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" {
                                            circle cx="12" cy="8" r="4" {}
                                            path d="M4 21c0-4.4 3.6-7 8-7s8 2.6 8 7" {}
                                        }
                                    }
                                }
                            } @else {
                                // Visitors come to follow outages, so the one button subscribes them.
                                // Teammates sign in at /login directly.
                                a href=(format!("{}#subscribe", crate::routes::status::show_status())) class="btn-outline btn-sm" { "Get updates" }
                            }
                        }
                    }
                }

                main id="main-content" tabindex="-1" class="flex-1 mx-auto w-full max-w-4xl px-4 sm:px-6 py-8 sm:py-10 space-y-7" {
                    (body)
                }

                (flash_toast(flash))

                footer class="bc-footer" {
                    div class="bc-footer-inner mx-auto w-full max-w-4xl px-4 sm:px-6 text-xs text-muted-foreground" {
                        div class="bc-footer-brand" {
                            a href="https://beaconprobes.com/" class="bc-footer-site" {
                                img src=(ctx.assets.url("icon.svg")) alt="" width="22" height="22";
                                "Powered by Beacon Probes"
                            }
                            span class="bc-footer-sep" aria-hidden="true" { "·" }
                            p class="bc-footer-tagline" { (brand.tagline) }
                        }
                        div class="bc-footer-meta" {
                            p class="bc-footer-credits" {
                                a href=(BEACON_REPO_URL) class="bc-footer-link" { "Open source" }
                                ", built with "
                                a href=(SLABS_HOMEPAGE_URL) class="bc-footer-link" { "Slabs" }
                            }
                            @if session.is_some() {
                                (bug_report_widget("slabs/_layout.rs"))
                            }
                        }
                    }
                }
            }
        },
    )
    .theme(Theme::System)
    .description(seo.description.clone())
    .with_idiomorph(false)
    .stylesheets(ctx.assets.stylesheet_urls_slice())
    .scripts(ctx.assets.behavior_urls_slice())
    .robots(seo.robots)
    .icon(crate::routes::pwa::favicon())
    .icon(ctx.assets.url("icon.svg"))
    .apple_touch_icon(ctx.assets.url("apple-touch-icon.png"))
    .head(maud! {
        (seo_head_tags(seo))
        link
            rel="alternate"
            type="application/rss+xml"
            title=(format!("{} Status Feed", brand.site_name))
            href=(crate::routes::status::feed_rss());
    });
    let page = match &seo.canonical_url {
        Some(canonical) => page.canonical(canonical.clone()),
        None => page,
    };
    page.render()
}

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

pub struct SeedProbe<'a> {
    pub name: &'a str,
    pub probe_type: &'a str,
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

/// Render the calm Live Check Log streamed over Server-Sent Events (no fake OS chrome).
#[must_use]
pub fn render_probe_terminal(seeded: &[SeedProbe<'_>]) -> Markup {
    maud! {
        section
            id="probe-terminal"
            class="probe-terminal"
            data-probe-terminal=""
            data-sse-url=(crate::routes::realtime::status_sse())
            aria-label="Live check log"
        {
            div class="probe-terminal-header" {
                div class="probe-terminal-title" {
                    span class="probe-terminal-cmd" {
                        strong { "Live check log" }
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
                aria-label="Live check results"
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
                        span class="probe-tag probe-tag-probe" { "CHECK" }
                        span class="probe-name" { (probe.name) }
                        span class=(code_cls) {
                            @if let Some(code) = probe.status_code {
                                (ProbeType::parse(probe.probe_type).code_prefix()) " " (code)
                            } @else {
                                "N/A"
                            }
                        }
                        span class=(lat_cls) {
                            @if let Some(ms) = probe.latency_ms {
                                (ms) " ms"
                            } @else {
                                "--"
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
                        span data-waiting-text="" { "Waiting for next check" }
                    }
                }
                span class="probe-waiting-meta" data-waiting-elapsed="" { "0s" }
            }
        }
    }
}

/// Render the closing subscribe band shown to public visitors.
#[must_use]
pub fn render_subscribe_cta() -> Markup {
    maud! {
        section id="subscribe" class="bc-cta-band" {
            div class="space-y-1.5 max-w-md" {
                h2 class="text-foreground" {
                    "Get outage emails"
                }
                p class="text-xs leading-relaxed text-muted-foreground" {
                    "Receive an email when a service goes down and one recovery email when it comes back up."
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
                p class="bc-cta-alt text-xs text-muted-foreground" {
                    "Prefer a feed reader? "
                    a href=(crate::routes::status::feed_rss()) class="underline underline-offset-2 hover:text-foreground" { "Follow the RSS feed" }
                    "."
                }
            }
        }
    }
}

/// Render the built-in Slabs bug-report widget for signed-in teammates.
#[must_use]
pub fn bug_report_widget(source_file: &str) -> Markup {
    maud! {
        div class="bc-bug-widget" data-bug-widget="" {
            div
                id="bug-report-dialog"
                class="bc-bug-dialog"
                role="dialog"
                aria-modal="false"
                aria-labelledby="bug-report-dialog-title"
                aria-describedby="bug-report-dialog-desc"
                data-bug-dialog=""
                hidden
            {
                header class="bc-bug-dialog-header" {
                    div class="space-y-1 min-w-0" {
                        h2 id="bug-report-dialog-title" class="text-base font-semibold tracking-[-0.015em]" {
                            "Report a bug"
                        }
                        p id="bug-report-dialog-desc" class="text-xs leading-relaxed text-muted-foreground" {
                            "Send a short note and optional screenshots to the issue log."
                        }
                    }
                    button
                        type="button"
                        class="bc-bug-dialog-close"
                        aria-label="Close bug report form"
                        data-bug-close=""
                    {
                        (icon_close("h-4 w-4"))
                    }
                }
                div class="bc-bug-dialog-body" {
                    (bug_report_form(source_file))
                }
            }

            button
                type="button"
                class="bc-bug-trigger"
                aria-haspopup="dialog"
                aria-expanded="false"
                aria-controls="bug-report-dialog"
                data-bug-trigger=""
            {
                (icon_bug("h-4 w-4"))
                span class="bc-bug-label" { "Report a bug" }
            }
        }
    }
}

#[must_use]
pub fn bug_report_form(source_file: &str) -> Markup {
    maud! {
        form
            method="post"
            action=(crate::routes::support::report_bug())
            enctype="multipart/form-data"
            class="space-y-3.5"
            data-bug-report-form=""
        {
            input type="hidden" name="source_file" value=(source_file);

            div class="space-y-1.5" {
                label for="bug-report-title" class="label" { "Summary" }
                input
                    id="bug-report-title"
                    name="title"
                    type="text"
                    maxlength="200"
                    placeholder="Optional summary"
                    class="input w-full";
            }

            div class="space-y-1.5" {
                label for="bug-report-description" class="label" { "What happened?" }
                textarea
                    id="bug-report-description"
                    name="description"
                    rows="4"
                    required
                    minlength="3"
                    maxlength="4000"
                    placeholder="Describe what you saw and what you expected."
                    class="textarea w-full"
                {}
            }

            div class="space-y-1.5" {
                label for="bug-report-attachments" class="label" { "Screenshots or logs" }
                input
                    id="bug-report-attachments"
                    name="attachments"
                    type="file"
                    multiple
                    accept="image/png,image/jpeg,image/webp,image/gif,text/plain,application/json,application/pdf"
                    class="input w-full";
                p class="text-xs text-muted-foreground" {
                    "Up to 3 files, 5 MB each."
                }
            }

            div class="bc-bug-error" role="alert" data-bug-error="" hidden {}

            div class="flex items-center justify-end gap-2 pt-1" {
                button type="button" class="btn-outline btn-sm" data-bug-close="" { "Cancel" }
                button type="submit" class="btn btn-sm" data-bug-submit="" { "Send report" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Viewer;

    #[test]
    fn viewer_initials_use_the_first_two_words_and_keep_a_stable_color() {
        assert_eq!(Viewer::new("usr_1", "alex morgan smith").initials, "AM");
        assert_eq!(Viewer::new("usr_1", "Cher").initials, "C");
        assert_eq!(Viewer::new("usr_1", "   ").initials, "?");
        assert_eq!(
            Viewer::new("usr_1", "A").tone,
            Viewer::new("usr_1", "B").tone
        );
    }

    #[tokio::test]
    async fn footer_links_to_beacon_even_with_a_custom_site_name() {
        let app = crate::empty_test_app().await;
        app.post_plain_form(
            "/setup",
            "site_name=Acme+Status&name=Alex&email=alex@example.test",
        )
        .await
        .assert_redirect("/");

        let html = app.get("/").await.assert_ok().text();
        let (header, footer) = html.split_once("<footer").unwrap();
        assert!(header.contains("Acme Status"));
        assert!(!footer.contains("Acme Status"));
        for removed in [">Status<", ">Incidents<", ">RSS<"] {
            assert!(!footer.contains(removed), "footer still links {removed}");
        }
        assert_eq!(footer.matches("<a ").count(), 3);
        for (href, label) in [
            ("https://beaconprobes.com/", "Powered by Beacon Probes"),
            (super::BEACON_REPO_URL, "Open source"),
            (super::SLABS_HOMEPAGE_URL, "Slabs"),
        ] {
            let link = footer
                .split("<a ")
                .filter_map(|a| a.split_once("</a>"))
                .find(|(a, _)| a.ends_with(label))
                .unwrap()
                .0;
            if label == "Powered by Beacon Probes" {
                assert!(link.contains(&app.ctx.assets.url("icon.svg")));
            }
            assert!(link.contains(&format!(r#"href="{href}""#)));
            // Readers decide where a link opens.
            assert!(!link.contains("target="));
        }
    }

    #[tokio::test]
    async fn visitors_get_a_subscribe_button_and_teammates_get_the_status_tab() {
        let app = crate::test_app().await;
        let visitor = app.get("/incidents").await.assert_ok().text();
        let (header, _) = visitor.split_once("<main").unwrap();
        assert!(header.contains(r##"href="/#subscribe""##));
        assert!(header.contains("Get updates"));
        assert!(!header.contains(r#"href="/login""#));
        assert!(!header.contains(">Status<"));

        let cookie = app.acting_as("usr_1", "member").await;
        let teammate = app
            .get_with_cookie("/incidents", &cookie)
            .await
            .assert_ok()
            .text();
        let (header, _) = teammate.split_once("<main").unwrap();
        assert!(header.contains(">Status<"));
        assert!(!header.contains("Get updates"));
    }

    #[tokio::test]
    async fn styles_reference_current_homepage_assets() {
        let app = crate::test_app().await;
        let css = include_str!("../assets/input.css");
        for asset in ["fraunces.woff2", "coast.webp"] {
            let url = app.ctx.assets.url(asset);
            assert!(css.contains(&url), "Update the CSS asset URL to {url}");
            app.get(&url).await.assert_ok();
        }

        let font = app.ctx.assets.url("fraunces.woff2");
        for page in [
            include_str!("../public/403.html"),
            include_str!("../public/404.html"),
            include_str!("../public/422.html"),
            include_str!("../public/500.html"),
        ] {
            assert!(page.contains(&font), "Update the error page font to {font}");
        }
    }
}
