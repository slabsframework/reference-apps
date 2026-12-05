use slabs::prelude::*;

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

pub fn shell(
    ctx: &AppCtx,
    brand: &Brand,
    session: Option<&Session>,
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

    html::Page::new(
        page_title,
        maud! {
            div class="min-h-screen flex flex-col beacon-canvas" {
                header class="border-b border-border bg-card/85 backdrop-blur-md sticky top-0 z-20" {
                    div class="mx-auto w-full max-w-5xl px-4 sm:px-6 py-3 flex flex-wrap items-center justify-between gap-3" {
                        a href=(crate::routes::status::show_status()) class="flex items-center gap-2.5 font-semibold tracking-tight text-foreground group" {
                            @if let Some(ref blob_id) = brand.logo_blob_id {
                                img src=(crate::routes::status::serve_logo(blob_id)) alt=(brand.site_name) class="h-8 w-8 rounded-lg object-cover border border-border shadow-xs";
                            } @else {
                                span class="beacon-mark inline-flex h-8 w-8 items-center justify-center rounded-lg text-sm font-bold" aria-hidden="true" { "◉" }
                            }
                            span class="text-base font-bold tracking-tight" { (brand.site_name) }
                        }

                        nav class="flex flex-wrap items-center gap-1.5 sm:gap-2 text-sm" {
                            a href=(crate::routes::status::show_status()) class=(nav_pill(title.is_empty())) { "Status" }
                            a href=(crate::routes::incidents::list_incidents()) class=(nav_pill(title == "Incidents")) { "Incidents" }
                            @if let Some(ses) = session {
                                a href=(crate::routes::monitors::list_monitors()) class=(nav_pill(title == "Monitors")) { "Monitors" }
                                @if ses.role == "admin" {
                                    a href=(crate::routes::settings::show_settings()) class=(nav_pill(title == "Settings")) { "Settings" }
                                }
                                form method="post" action=(crate::routes::auth::logout()) class="inline ml-1" {
                                    input type="hidden" name="csrf_token" value=(html::csrf_token(&ctx.auth, &ses.id));
                                    button type="submit" class="btn-outline btn-sm" { "Sign out" }
                                }
                            } @else {
                                a href=(crate::routes::auth::show_login()) class="btn btn-sm ml-1" { "Operator Sign in" }
                            }
                        }
                    }
                }

                main class="flex-1 mx-auto w-full max-w-5xl px-4 sm:px-6 py-6 sm:py-10 space-y-6" {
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
    .theme(ctx.config.default_theme)
    .description(brand.tagline.clone())
    .stylesheets(&ctx.assets.stylesheet_urls())
    .scripts(&ctx.assets.behavior_urls())
    .render()
}
