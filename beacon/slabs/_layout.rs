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

pub fn status_badge(status: &str) -> Markup {
    let (label, variant) = match status {
        "up" | "resolved" => ("Operational", Some("secondary")),
        "degraded" | "monitoring" | "identified" => ("Degraded", Some("outline")),
        "down" | "investigating" | "critical" | "major" => ("Outage", Some("destructive")),
        _ => ("Pending", Some("outline")),
    };
    maud! {
        span class="badge" data-variant=[variant] { (label) }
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
        format!("{title} - {}", brand.site_name)
    };

    html::Page::new(
        page_title,
        maud! {
            header class="border-b border-border bg-card/60 backdrop-blur-sm sticky top-0 z-20" {
                div class="mx-auto w-full max-w-5xl px-4 sm:px-6 py-3 flex flex-wrap items-center justify-between gap-3" {
                    a href=(crate::routes::status::show_status()) class="flex items-center gap-2.5 font-semibold tracking-tight text-foreground" {
                        @if let Some(ref blob_id) = brand.logo_blob_id {
                            img src=(crate::routes::status::serve_logo(blob_id)) alt=(brand.site_name) class="h-7 w-7 rounded object-cover border border-border";
                        } @else {
                            span class="inline-flex h-7 w-7 items-center justify-center rounded-md bg-primary text-primary-foreground text-xs font-bold" { "B" }
                        }
                        span { (brand.site_name) }
                    }

                    nav class="flex flex-wrap items-center gap-2 sm:gap-4 text-sm" {
                        a href=(crate::routes::status::show_status()) class="text-muted-foreground hover:text-foreground transition-colors" { "Status" }
                        a href=(crate::routes::incidents::list_incidents()) class="text-muted-foreground hover:text-foreground transition-colors" { "Incidents" }
                        @if let Some(ses) = session {
                            a href=(crate::routes::monitors::list_monitors()) class="text-muted-foreground hover:text-foreground transition-colors" { "Monitors" }
                            @if ses.role == "admin" {
                                a href=(crate::routes::settings::show_settings()) class="text-muted-foreground hover:text-foreground transition-colors" { "Settings" }
                            }
                            form method="post" action=(crate::routes::auth::logout()) class="inline" {
                                input type="hidden" name="csrf_token" value=(html::csrf_token(&ctx.auth, &ses.id));
                                button type="submit" class="btn-outline btn-sm" { "Sign out" }
                            }
                        } @else {
                            a href=(crate::routes::auth::show_login()) class="btn-outline btn-sm" { "Sign in" }
                        }
                    }
                }
            }

            main class="mx-auto w-full max-w-5xl px-4 sm:px-6 py-6 sm:py-10 space-y-6" {
                (html::flash_banner(flash))
                (body)
            }

            footer class="border-t border-border mt-12" {
                div class="mx-auto w-full max-w-5xl px-4 sm:px-6 py-6 flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground" {
                    span { (brand.site_name) " - " (brand.tagline) }
                    span { "Powered by Slabs v0.14.1" }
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
