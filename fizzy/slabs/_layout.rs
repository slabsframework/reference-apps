use slabs::prelude::*;

const THEME_COLOR: &str = "#1a1b26";
const DEFAULT_DESCRIPTION: &str = "Kanban issue tracker built on Slabs Transaction Scripts.";

/// Render a full Fizzy HTML5 page with shared metadata, dark theme, and versioned assets.
pub fn page(ctx: &AppCtx, title: &str, description: Option<&str>, body: Markup) -> Markup {
    html::Page::new(title, body)
        .theme(html::Theme::Dark)
        .theme_color(THEME_COLOR)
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
            main class="mx-auto max-w-md px-4 py-16" {
                (body)
            }
        },
    )
}
