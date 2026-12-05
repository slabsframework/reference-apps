use slabs::prelude::*;

const DEFAULT_DESCRIPTION: &str = "Book publishing platform built on Slabs Transaction Scripts.";

/// Render a full Writebook HTML5 page with automatic OS light/dark theme and versioned assets.
pub fn page(ctx: &AppCtx, title: &str, description: Option<&str>, body: Markup) -> Markup {
    let wrapped = if crate::is_demo_mode() {
        maud! {
            div class="border-b border-amber-500/30 bg-amber-500/10 px-4 py-2 text-center text-xs font-medium text-amber-900 dark:text-amber-200" role="note" {
                "Public read-only demo · Locked example account (edits & sign-ups disabled) · "
                a class="underline underline-offset-2 font-semibold" href="https://github.com/sogamoso/slabs-reference-apps/tree/main/writebook" target="_blank" rel="noopener noreferrer" {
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

/// Render the centered first-run setup shell before a library account exists.
pub fn setup(ctx: &AppCtx, title: &str, body: Markup) -> Markup {
    page(
        ctx,
        title,
        Some("Initialize your self-hosted Writebook library."),
        maud! {
            div class="wb-page justify-center" {
                main class="mx-auto w-full max-w-lg px-5 py-16" {
                    (body)
                }
            }
        },
    )
}

/// Minimalist open-book emblem inspired by ONCE Writebook.
pub fn brand_mark() -> Markup {
    maud! {
        span class="inline-flex h-8 w-8 items-center justify-center rounded-lg border border-border bg-card text-foreground shadow-xs shrink-0" aria-hidden="true" {
            svg xmlns="http://www.w3.org/2000/svg"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                stroke-width="1.8"
                stroke-linecap="round"
                stroke-linejoin="round"
                class="h-4 w-4" {
                path d="M2 5.5A2.5 2.5 0 0 1 4.5 3H11a2 2 0 0 1 2 2v15.5a1.5 1.5 0 0 0-1.5-1.5H4.5A2.5 2.5 0 0 1 2 16.5Z" {}
                path d="M22 5.5A2.5 2.5 0 0 0 19.5 3H13a2 2 0 0 0-2 2v15.5a1.5 1.5 0 0 1 1.5-1.5h7a2.5 2.5 0 0 0 2.5-2.5Z" {}
            }
        }
    }
}

/// Deterministic editorial book-cloth palette class from book theme, slug, and id.
pub fn book_cover_class(theme: &str, slug: &str, id: &str) -> &'static str {
    match theme {
        "green" => "wb-cover-forest",
        "blue" => "wb-cover-navy",
        "orange" => "wb-cover-terracotta",
        "white" => "wb-cover-ochre",
        "violet" => "wb-cover-plum",
        "black" => "wb-cover-ink",
        "magenta" => "wb-cover-teal",
        _ => {
            let mut hash: u64 = 14_695_981_039_346_656_037;
            for b in slug.bytes().chain(id.bytes()) {
                hash ^= u64::from(b);
                hash = hash.wrapping_mul(1_099_511_628_211);
            }
            match hash % 7 {
                0 => "wb-cover-forest",
                1 => "wb-cover-navy",
                2 => "wb-cover-terracotta",
                3 => "wb-cover-ochre",
                4 => "wb-cover-plum",
                5 => "wb-cover-ink",
                _ => "wb-cover-teal",
            }
        }
    }
}
