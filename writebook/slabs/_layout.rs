use slabs::prelude::*;

const THEME_COLOR: &str = "#1a1b26";
const DEFAULT_DESCRIPTION: &str = "Book publishing platform built on Slabs Transaction Scripts.";

/// Render a full Writebook HTML5 page with shared metadata, dark theme, and versioned assets.
pub fn page(ctx: &AppCtx, title: &str, description: Option<&str>, body: Markup) -> Markup {
    html::Page::new(title, body)
        .theme(html::Theme::Dark)
        .theme_color(THEME_COLOR)
        .description(description.unwrap_or(DEFAULT_DESCRIPTION))
        .stylesheets(&ctx.assets.stylesheet_urls())
        .scripts(&ctx.assets.behavior_urls())
        .render()
}

/// Render the centered first-run setup shell before a library account exists.
pub fn setup(ctx: &AppCtx, title: &str, body: Markup) -> Markup {
    page(
        ctx,
        title,
        Some("Initialize your self-hosted Writebook library."),
        maud! {
            main class="mx-auto max-w-lg px-4 py-16" {
                (body)
            }
        },
    )
}
