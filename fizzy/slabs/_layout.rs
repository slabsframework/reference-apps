use slabs::prelude::*;

const DEFAULT_DESCRIPTION: &str = "Kanban issue tracker built on Slabs Transaction Scripts.";

/// Render a one-shot signed [`Flash`] banner using Fizzy's OKLCH design tokens.
#[must_use]
pub fn flash_banner(flash: Option<&Flash>) -> Markup {
    let Some(flash) = flash else {
        return maud! {};
    };

    let (kind_str, role, live, accent_style) = match flash.kind {
        FlashKind::Success => (
            "success",
            "status",
            "polite",
            "background-color:color-mix(in oklch, var(--color-positive) 12%, var(--color-canvas));border-bottom:1px solid color-mix(in oklch, var(--color-positive) 35%, transparent);color:var(--color-ink);",
        ),
        FlashKind::Info => (
            "info",
            "status",
            "polite",
            "background-color:var(--color-selected-light);border-bottom:1px solid var(--color-selected-dark);color:var(--color-ink);",
        ),
        FlashKind::Warning => (
            "warning",
            "status",
            "polite",
            "background-color:var(--color-highlight);border-bottom:1px solid var(--color-ink-lighter);color:var(--color-ink);",
        ),
        FlashKind::Error => (
            "error",
            "alert",
            "assertive",
            "background-color:color-mix(in oklch, var(--color-negative) 12%, var(--color-canvas));border-bottom:1px solid color-mix(in oklch, var(--color-negative) 40%, transparent);color:var(--color-negative);",
        ),
    };

    maud! {
        div
            class="px-4 py-2 text-center text-xs font-semibold"
            style=(accent_style)
            role=(role)
            aria-live=(live)
            data-flash-banner=""
            data-flash-kind=(kind_str)
        {
            (flash.message)
        }
    }
}

/// Render a full Fizzy HTML5 page with shared metadata, automatic OS light/dark theme, and versioned assets.
///
/// Every page behind a sign-in is private, so it carries `noindex, nofollow`.
pub fn page(
    ctx: &AppCtx,
    title: &str,
    description: Option<&str>,
    flash: Option<&Flash>,
    body: Markup,
) -> Markup {
    render(
        ctx,
        title,
        description,
        flash,
        body,
        Robots::NoIndexNoFollow,
    )
}

fn render(
    ctx: &AppCtx,
    title: &str,
    description: Option<&str>,
    flash: Option<&Flash>,
    body: Markup,
    robots: Robots,
) -> Markup {
    let wrapped = maud! {
        @if crate::is_demo_mode() {
            div class="fz-demo-banner" role="note" {
                "Public read-only demo · Locked example account (edits & sign-ups disabled) · "
                a href="https://github.com/slabsframework/reference-apps/tree/main/fizzy" target="_blank" rel="noopener noreferrer" {
                    "Run your own copy"
                }
            }
        }
        (flash_banner(flash))
        (body)
    };

    html::Page::new(title, wrapped)
        .theme(ctx.config.default_theme)
        .description(description.unwrap_or(DEFAULT_DESCRIPTION))
        .robots(robots)
        .icon(ctx.assets.url("icon.svg"))
        .apple_touch_icon(ctx.assets.url("icon-512.png"))
        .head(maud! {
            link rel="manifest" href=(crate::routes::pwa::manifest());
            meta name="theme-color" content="#ffffff" media="(prefers-color-scheme: light)";
            meta name="theme-color" content="#0f1b24" media="(prefers-color-scheme: dark)";
        })
        .stylesheets(&ctx.assets.stylesheet_urls())
        .scripts(&ctx.assets.behavior_urls())
        .render()
}

/// Render a centered sign-in shell on Fizzy's crisp canvas for passwordless magic-link authentication.
///
/// Sign-in pages carry `noindex, follow` and no canonical link.
pub fn auth(ctx: &AppCtx, title: &str, flash: Option<&Flash>, body: Markup) -> Markup {
    render(
        ctx,
        title,
        None,
        flash,
        maud! {
            main class="fz-canvas min-h-screen flex items-center justify-center px-4 py-12" {
                div class="w-full max-w-md" {
                    (body)
                }
            }
        },
        Robots::NoIndex,
    )
}
