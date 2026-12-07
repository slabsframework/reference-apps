use slabs::prelude::*;

const DEFAULT_DESCRIPTION: &str = "Book publishing platform built on Slabs Transaction Scripts.";

/// Render a full Writebook HTML5 page with automatic OS light/dark theme and versioned assets.
pub fn page(ctx: &AppCtx, title: &str, description: Option<&str>, body: Markup) -> Markup {
    page_with_flash(ctx, title, description, None, body)
}

/// Render a full Writebook HTML5 page with an optional signed one-shot [`Flash`] banner.
pub fn page_with_flash(
    ctx: &AppCtx,
    title: &str,
    description: Option<&str>,
    flash: Option<&Flash>,
    body: Markup,
) -> Markup {
    let with_flash = match flash {
        Some(f) => maud! {
            div class="mx-auto w-full max-w-5xl px-4 pt-4" {
                (html::flash_banner(Some(f)))
            }
            (body)
        },
        None => body,
    };

    let wrapped = if crate::is_demo_mode() {
        maud! {
            div class="border-b border-border bg-muted px-4 py-2 text-center text-xs font-medium text-foreground" role="note" {
                "Public read-only demo · Locked example account (edits & sign-ups disabled) · "
                a class="underline underline-offset-2 font-semibold" href="https://github.com/slabsframework/reference-apps/tree/main/writebook" target="_blank" rel="noopener noreferrer" {
                    "Run your own copy"
                }
            }
            (with_flash)
        }
    } else {
        with_flash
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
            div class="wb-page items-center justify-center px-4 py-12" {
                main class="w-full flex justify-center" {
                    (body)
                }
            }
        },
    )
}

/// Original minimalist open-book emblem (non-trademarked replacement for upstream brand art).
pub fn brand_mark() -> Markup {
    maud! {
        span class="inline-flex h-7 w-7 items-center justify-center rounded-md border border-border bg-background text-foreground shrink-0" aria-hidden="true" {
            svg xmlns="http://www.w3.org/2000/svg"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                stroke-width="2"
                stroke-linecap="round"
                stroke-linejoin="round"
                class="h-4 w-4" {
                path d="M2 5.5A2.5 2.5 0 0 1 4.5 3H11a2 2 0 0 1 2 2v15.5a1.5 1.5 0 0 0-1.5-1.5H4.5A2.5 2.5 0 0 1 2 16.5Z" {}
                path d="M22 5.5A2.5 2.5 0 0 0 19.5 3H13a2 2 0 0 0-2 2v15.5a1.5 1.5 0 0 1 1.5-1.5h7a2.5 2.5 0 0 0 2.5-2.5Z" {}
            }
        }
    }
}

/// Map a book's theme to its exact upstream vibrant OKLCH cover theme class.
pub fn book_theme_class(theme: &str, slug: &str, id: &str) -> &'static str {
    match theme {
        "blue" => "wb-theme-blue",
        "orange" => "wb-theme-orange",
        "magenta" => "wb-theme-magenta",
        "green" => "wb-theme-green",
        "violet" => "wb-theme-violet",
        "white" => "wb-theme-white",
        "black" => "wb-theme-black",
        _ => {
            let mut hash: u64 = 14_695_981_039_346_656_037;
            for b in slug.bytes().chain(id.bytes()) {
                hash ^= u64::from(b);
                hash = hash.wrapping_mul(1_099_511_628_211);
            }
            match hash % 7 {
                0 => "wb-theme-blue",
                1 => "wb-theme-orange",
                2 => "wb-theme-magenta",
                3 => "wb-theme-green",
                4 => "wb-theme-violet",
                5 => "wb-theme-white",
                _ => "wb-theme-black",
            }
        }
    }
}

/// Count whitespace-delimited words for TOC word count badges.
pub fn word_count(text: &str) -> usize {
    text.split_whitespace().count()
}

/// Build a compact Markdown excerpt for miniature page thumbnail cards.
pub fn preview_excerpt(markdown: &str) -> String {
    markdown.chars().take(320).collect()
}

/// Render a single Table of Contents `<li>` item supporting both Grid thumbnails and List dotted leaders.
#[expect(
    clippy::too_many_arguments,
    reason = "renders self-contained TOC leaf item across full page and HTMX fragment"
)]
pub fn render_toc_leaf_item(
    book_id: &str,
    book_slug: &str,
    leaf_id: &str,
    leaf_kind: &str,
    leaf_title: &str,
    leaf_slug: &str,
    leaf_body: &str,
    leaf_blob_id: Option<&str>,
    section_theme: Option<&str>,
) -> Markup {
    let href = crate::routes::web::show_leaf_page(book_id, book_slug, leaf_id, leaf_slug);
    let kind_cls = match leaf_kind {
        "section" => "wb-toc-leaf wb-toc-leaf--section",
        "picture" => "wb-toc-leaf wb-toc-leaf--picture",
        _ => "wb-toc-leaf wb-toc-leaf--page",
    };
    let is_dark_section = leaf_kind == "section" && matches!(section_theme, Some("black" | "dark"));
    let thumb_cls = if is_dark_section {
        "wb-toc-thumbnail wb-toc-thumbnail--dark"
    } else {
        "wb-toc-thumbnail"
    };
    let words = word_count(leaf_body);

    maud! {
        li id=(format!("leaf-{leaf_id}")) class=(kind_cls) {
            a href=(href) class=(thumb_cls) tabindex="-1" aria-hidden="true" {
                @match leaf_kind {
                    "section" => {
                        span { (leaf_title) }
                    }
                    "picture" => {
                        @if let Some(blob_id) = leaf_blob_id {
                            img src=(crate::routes::uploads::serve_blob(blob_id)) alt=(leaf_title) loading="lazy";
                        } @else {
                            span class="text-xs opacity-60 p-3 block text-center" { (leaf_title) }
                        }
                    }
                    _ => {
                        div class="wb-toc-thumbnail-preview" {
                            @if leaf_body.trim().is_empty() {
                                p class="opacity-45" { (leaf_title) }
                            } @else {
                                (html::render_markdown(&preview_excerpt(leaf_body)))
                            }
                        }
                    }
                }
            }

            a href=(href) class="wb-toc-title" {
                span class="wb-toc-title-text" { (leaf_title) }
            }

            small class="wb-toc-wordcount" {
                @if leaf_kind == "page" {
                    (words) (if words == 1 { " word" } else { " words" })
                }
            }
        }
    }
}
