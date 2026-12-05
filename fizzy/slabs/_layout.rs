use slabs::prelude::*;

const DEFAULT_DESCRIPTION: &str = "Kanban issue tracker built on Slabs Transaction Scripts.";

/// Render a full Fizzy HTML5 page with shared metadata, automatic OS light/dark theme, and versioned assets.
pub fn page(ctx: &AppCtx, title: &str, description: Option<&str>, body: Markup) -> Markup {
    let wrapped = if crate::is_demo_mode() {
        maud! {
            div class="border-b border-amber-500/30 bg-amber-500/10 px-4 py-2 text-center text-xs font-medium text-amber-900 dark:text-amber-200" role="note" {
                "Public read-only demo · Locked example account (edits & sign-ups disabled) · "
                a class="underline underline-offset-2 font-semibold" href="https://github.com/sogamoso/slabs-reference-apps/tree/main/fizzy" target="_blank" rel="noopener noreferrer" {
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
