use slabs::prelude::*;

const DEFAULT_DESCRIPTION: &str = "Kanban issue tracker built on Slabs Transaction Scripts.";

/// Render a full Fizzy HTML5 page with shared metadata, automatic OS light/dark theme, and versioned assets.
pub fn page(ctx: &AppCtx, title: &str, description: Option<&str>, body: Markup) -> Markup {
    html::Page::new(title, body)
        .theme(ctx.config.default_theme)
        .description(description.unwrap_or(DEFAULT_DESCRIPTION))
        .stylesheets(&ctx.assets.stylesheet_urls())
        .scripts(&ctx.assets.behavior_urls())
        .render()
}

/// Render a centered sign-in shell for passwordless magic-link authentication.
pub fn auth(ctx: &AppCtx, title: &str, body: Markup) -> Markup {
    page(
        ctx,
        title,
        None,
        maud! {
            main class="fz-canvas min-h-screen flex items-center justify-center px-4 py-12" {
                div class="w-full max-w-md" {
                    (body)
                }
            }
        },
    )
}
