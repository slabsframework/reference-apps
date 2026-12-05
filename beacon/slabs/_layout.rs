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
            "badge cursor-pointer"
        } else {
            "badge-outline hover:bg-accent transition-colors"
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
                header class="border-b border-border bg-card/85 backdrop-blur-md sticky top-0 z-20" {
                    div class="mx-auto w-full max-w-5xl px-4 sm:px-6 py-3 flex flex-wrap items-center justify-between gap-3" {
                        a href=(crate::routes::status::show_status()) class="flex items-center gap-2.5 font-semibold tracking-tight text-foreground group" {
                            @if let Some(ref blob_id) = brand.logo_blob_id {
                                img src=(crate::routes::status::serve_logo(blob_id)) alt=(brand.site_name) width="32" height="32" class="h-8 w-8 rounded-lg object-cover border border-border shadow-xs";
                            } @else {
                                span class="beacon-mark inline-flex h-8 w-8 items-center justify-center rounded-lg text-sm font-bold" aria-hidden="true" { "◉" }
                            }
                            span class="text-base font-bold tracking-tight" translate="no" { (brand.site_name) }
                        }

                        nav aria-label="Primary" class="flex flex-wrap items-center gap-1.5 sm:gap-2 text-sm" {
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

                            form method="post" action=(crate::routes::status::set_prefs()) class="theme-toggle ml-1" aria-label="Theme preference" {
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
                                a href=(crate::routes::auth::show_login()) class="btn btn-sm ml-1" { "Sign in" }
                            }
                        }
                    }
                }

                main id="main-content" class="flex-1 mx-auto w-full max-w-5xl px-4 sm:px-6 py-6 sm:py-10 space-y-6" {
                    (html::flash_banner(flash))
                    (body)
                }

                footer class="border-t border-border bg-card/60 mt-12" {
                    div class="mx-auto w-full max-w-5xl px-4 sm:px-6 py-5 flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground" {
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
