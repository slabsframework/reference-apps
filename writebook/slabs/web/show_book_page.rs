use axum::{
    extract::{Path, State},
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/b/{book_id}/{slug}", handle)
        .name("web.show_book_page")
        .summary("Book overview spread and Table of Contents with sections, pages, pictures, Markdown export, and native <dialog> creators")
        .public()
}

#[derive(sqlx::FromRow)]
struct BookRow {
    id: String,
    title: String,
    subtitle: String,
    author: String,
    slug: String,
    theme: String,
    cover_blob_id: Option<String>,
    published: bool,
    everyone_access: bool,
}

#[derive(sqlx::FromRow)]
struct LeafRow {
    id: String,
    kind: String,
    title: String,
    slug: String,
    caption: String,
    blob_id: Option<String>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path((book_id, _slug)): Path<(String, String)>,
) -> SlabResult<Response> {
    let session = ctx.auth.optional_session(&jar).await?;

    let book: BookRow = sqlx::query_as(
        "SELECT id, title, subtitle, author, slug, theme, cover_blob_id,
                (published != 0) AS published,
                (everyone_access != 0) AS everyone_access
         FROM books
         WHERE id = ?",
    )
    .bind(&book_id)
    .fetch_optional(ctx.db.reader())
    .await?
    .ok_or_else(|| SlabError::not_found("book not found"))?;

    let (can_read, can_edit) = match &session {
        Some(s) if s.role == "admin" => (true, true),
        Some(s) => {
            let level: Option<(String,)> =
                sqlx::query_as("SELECT level FROM accesses WHERE book_id = ? AND user_id = ?")
                    .bind(&book_id)
                    .bind(&s.user_id)
                    .fetch_optional(ctx.db.reader())
                    .await?;
            let read = book.published || book.everyone_access || level.is_some();
            let edit = level.as_ref().is_some_and(|(l,)| l == "editor");
            (read, edit)
        }
        None => (book.published, false),
    };

    if !can_read {
        return Err(SlabError::not_found("book not found"));
    }

    let leaves: Vec<LeafRow> = sqlx::query_as(
        "SELECT id, kind, title, slug, caption, blob_id
         FROM leaves
         WHERE book_id = ? AND status = 'active'
         ORDER BY position_score ASC, id ASC",
    )
    .bind(&book_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let cover_cls =
        crate::discovered_slabs::_layout::book_cover_class(&book.theme, &book.slug, &book.id);
    let first_leaf = leaves.first();

    let mut page_number: usize = 0;
    let numbered_leaves: Vec<(&LeafRow, Option<usize>)> = leaves
        .iter()
        .map(|leaf| {
            if leaf.kind == "section" {
                (leaf, None)
            } else {
                page_number += 1;
                (leaf, Some(page_number))
            }
        })
        .collect();

    let body = maud! {
        div class="wb-page" x-data {
            header class="wb-topbar" {
                div class="mx-auto w-full max-w-4xl flex flex-wrap items-center justify-between gap-3 px-5 sm:px-8 py-3.5" {
                    a href="/" class="inline-flex items-center gap-2 text-sm font-medium text-muted-foreground hover:text-foreground transition-colors" {
                        (crate::discovered_slabs::_layout::brand_mark())
                        span { "← Bookshelf" }
                    }
                    div class="flex items-center gap-2" {
                        span class="text-xs font-medium uppercase tracking-widest text-muted-foreground" {
                            @if book.published { "Published" } @else { "Private" }
                        }
                    }
                }
            }

            main class="mx-auto w-full max-w-4xl flex-1 px-5 sm:px-8 py-10 sm:py-14 space-y-12" {
                // Classic Writebook split spread: physical cover on left, editorial metadata & tactile pills on right
                section class="flex flex-col sm:flex-row items-center sm:items-start gap-8 sm:gap-11" {
                    div class="w-44 sm:w-52 shrink-0" {
                        div class=(format!("wb-book {cover_cls}")) {
                            @if let Some(blob_id) = &book.cover_blob_id {
                                img src=(format!("/uploads/{blob_id}"))
                                    alt=(book.title)
                                    class="wb-book-cover-img";
                                div class="wb-book-img-scrim" aria-hidden="true" {}
                                div class="wb-book-content justify-end" {
                                    div class="space-y-1" {
                                        p class="wb-book-title text-lg line-clamp-3" { (book.title) }
                                        @if !book.author.is_empty() {
                                            p class="wb-book-author truncate" { (book.author) }
                                        }
                                    }
                                }
                            } @else {
                                div class="wb-book-content" {
                                    div class="space-y-2 pt-1" {
                                        p class="wb-book-title text-lg sm:text-xl line-clamp-4" {
                                            (book.title)
                                        }
                                        @if !book.subtitle.is_empty() {
                                            p class="wb-book-subtitle line-clamp-3" {
                                                (book.subtitle)
                                            }
                                        }
                                    }
                                    div class="wb-book-author truncate" {
                                        @if book.author.is_empty() {
                                            "Writebook Edition"
                                        } @else {
                                            (book.author)
                                        }
                                    }
                                }
                            }
                        }
                    }

                    div class="flex-1 text-center sm:text-left space-y-5 pt-1" {
                        div class="space-y-2.5" {
                            p class="text-xs font-semibold uppercase tracking-widest text-muted-foreground" {
                                @if book.published { "Published Book" } @else { "Private Book" }
                                " · "
                                (leaves.len()) (if leaves.len() == 1 { " entry" } else { " entries" })
                            }
                            h1 class="wb-serif text-3xl sm:text-4xl font-bold tracking-tight leading-tight" {
                                (book.title)
                            }
                            @if !book.author.is_empty() {
                                p class="text-base font-medium text-muted-foreground" {
                                    "By " (book.author)
                                }
                            }
                            @if !book.subtitle.is_empty() {
                                p class="wb-serif text-base sm:text-lg leading-relaxed text-muted-foreground max-w-prose" {
                                    (book.subtitle)
                                }
                            }
                        }

                        div class="flex flex-wrap items-center justify-center sm:justify-start gap-2.5 pt-1" {
                            @if let Some(first) = first_leaf {
                                a class="wb-pill wb-pill-primary"
                                  href=(format!("/b/{}/{}/{}/{}", book.id, book.slug, first.id, first.slug)) {
                                    "Start reading →"
                                }
                            }
                            a class="wb-pill"
                              href=(format!("/api/books/{}/markdown", book.id)) {
                                "Export Markdown"
                            }
                            @if can_edit {
                                button class="wb-pill"
                                       type="button"
                                       "@click"="document.getElementById('new-page-dialog').showModal()" {
                                    "+ New page"
                                }
                                button class="wb-pill"
                                       type="button"
                                       "@click"="document.getElementById('new-section-dialog').showModal()" {
                                    "+ New section"
                                }
                            }
                        }
                    }
                }

                // Structured Table of Contents
                section class="wb-toc-sheet space-y-5" {
                    div class="flex items-baseline justify-between gap-4" {
                        h2 class="wb-serif text-xl sm:text-2xl font-bold tracking-tight" {
                            "Table of Contents"
                        }
                        span class="text-xs font-medium uppercase tracking-widest text-muted-foreground" {
                            (leaves.len()) (if leaves.len() == 1 { " entry" } else { " entries" })
                        }
                    }

                    @if leaves.is_empty() {
                        div class="card rounded-2xl p-10 text-center space-y-2" {
                            p class="wb-serif text-lg font-medium" { "This book has no pages yet." }
                            p class="text-sm text-muted-foreground" {
                                @if can_edit {
                                    "Add your first chapter or section divider using the actions above."
                                } @else {
                                    "Check back soon as the author publishes new chapters."
                                }
                            }
                        }
                    }

                    ul id="book-toc" class="space-y-1" {
                        @for (leaf, num) in &numbered_leaves {
                            @match leaf.kind.as_str() {
                                "section" => {
                                    li id=(format!("leaf-{}", leaf.id)) class="pt-6 first:pt-1 pb-1" {
                                        a href=(format!("/b/{}/{}/{}/{}", book.id, book.slug, leaf.id, leaf.slug))
                                          class="wb-toc-section" {
                                            span { (leaf.title) }
                                            span class="text-[11px] font-normal tracking-normal normal-case text-muted-foreground" {
                                                "Section"
                                            }
                                        }
                                    }
                                }
                                "picture" => {
                                    li id=(format!("leaf-{}", leaf.id)) {
                                        a href=(format!("/b/{}/{}/{}/{}", book.id, book.slug, leaf.id, leaf.slug))
                                          class="wb-toc-row group" {
                                            div class="flex items-center gap-3.5 min-w-0 flex-1" {
                                                @if let Some(n) = num {
                                                    span class="wb-toc-num shrink-0" { (format!("{n:02}")) }
                                                }
                                                @if let Some(blob_id) = &leaf.blob_id {
                                                    img src=(format!("/uploads/{blob_id}"))
                                                        alt=(leaf.title)
                                                        class="h-10 w-10 rounded-md object-cover border border-border shrink-0";
                                                }
                                                div class="min-w-0 flex-1" {
                                                    div class="wb-serif text-base font-semibold truncate group-hover:underline" {
                                                        (leaf.title)
                                                    }
                                                    @if !leaf.caption.is_empty() {
                                                        div class="text-xs text-muted-foreground truncate" { (leaf.caption) }
                                                    }
                                                }
                                            }
                                            span class="wb-photo-pill shrink-0" {
                                                svg xmlns="http://www.w3.org/2000/svg"
                                                    viewBox="0 0 24 24"
                                                    fill="none"
                                                    stroke="currentColor"
                                                    stroke-width="2"
                                                    stroke-linecap="round"
                                                    stroke-linejoin="round"
                                                    class="h-3 w-3"
                                                    aria-hidden="true" {
                                                    rect width="18" height="18" x="3" y="3" rx="2" ry="2" {}
                                                    circle cx="9" cy="9" r="2" {}
                                                    path d="m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21" {}
                                                }
                                                span { "Photo" }
                                            }
                                        }
                                    }
                                }
                                _ => {
                                    li id=(format!("leaf-{}", leaf.id)) {
                                        a href=(format!("/b/{}/{}/{}/{}", book.id, book.slug, leaf.id, leaf.slug))
                                          class="wb-toc-row group" {
                                            div class="flex items-baseline gap-3.5 min-w-0 flex-1" {
                                                @if let Some(n) = num {
                                                    span class="wb-toc-num shrink-0" { (format!("{n:02}")) }
                                                }
                                                span class="wb-serif text-base font-medium truncate group-hover:underline" {
                                                    (leaf.title)
                                                }
                                            }
                                            span class="text-xs text-muted-foreground group-hover:text-foreground transition-colors shrink-0" {
                                                "→"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            @if can_edit {
                dialog id="new-page-dialog" class="wb-dialog max-w-xl space-y-5" {
                    header class="flex items-center justify-between" {
                        h2 class="wb-serif text-xl font-bold tracking-tight" { "New Page" }
                        form method="dialog" {
                            button type="submit" class="wb-pill wb-pill-sm" aria-label="Close" { "✕" }
                        }
                    }
                    form id="close-new-page-dialog" method="dialog" {}
                    form class="form space-y-3.5"
                         hx-post=(format!("/b/{}/pages", book.id))
                         hx-target="#book-toc"
                         hx-swap="beforeend"
                         "hx-on::after-request"="if (event.detail.successful) { this.reset(); document.getElementById('new-page-dialog').close(); }" {
                        div class="space-y-1" {
                            label class="text-xs font-medium text-muted-foreground" { "Page Title" }
                            input class="input w-full" name="title" placeholder="Chapter 1: Getting Started" required;
                        }
                        div class="space-y-1" {
                            label class="text-xs font-medium text-muted-foreground" { "Markdown Body" }
                            textarea class="textarea w-full min-h-48 font-mono text-sm" name="body" placeholder="Write your chapter in GitHub-flavored Markdown..." {}
                        }
                        div class="flex justify-end gap-2 pt-2" {
                            button type="submit" form="close-new-page-dialog" class="wb-pill" { "Cancel" }
                            button type="submit" class="wb-pill wb-pill-primary" { "Add Page" }
                        }
                    }
                }

                dialog id="new-section-dialog" class="wb-dialog max-w-md space-y-5" {
                    header class="flex items-center justify-between" {
                        h2 class="wb-serif text-xl font-bold tracking-tight" { "New Section" }
                        form method="dialog" {
                            button type="submit" class="wb-pill wb-pill-sm" aria-label="Close" { "✕" }
                        }
                    }
                    form id="close-new-section-dialog" method="dialog" {}
                    form class="form space-y-3.5"
                         data-sections-url=(format!("/api/books/{}/sections", book.id))
                         x-data="{ title: '', body: '', error: '' }"
                         "@submit.prevent"="fetch($el.dataset.sectionsUrl, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ title, body }) }).then(async r => { if (r.ok) { window.location.reload(); } else { const j = await r.json(); error = j.message || 'Could not create section'; } })" {
                        div class="space-y-1" {
                            label class="text-xs font-medium text-muted-foreground" { "Section Heading" }
                            input class="input w-full" name="title" x-model="title" placeholder="Part I: Foundations" required;
                        }
                        div class="space-y-1" {
                            label class="text-xs font-medium text-muted-foreground" { "Optional Introduction" }
                            textarea class="textarea w-full min-h-24 text-sm" name="body" x-model="body" placeholder="A short note introducing this part of the book..." {}
                        }
                        p class="text-sm text-destructive" x-show="error" x-text="error" x-cloak {}
                        div class="flex justify-end gap-2 pt-2" {
                            button type="submit" form="close-new-section-dialog" class="wb-pill" { "Cancel" }
                            button type="submit" class="wb-pill wb-pill-primary" { "Add Section" }
                        }
                    }
                }
            }
        }
    };

    let description = if book.subtitle.is_empty() {
        format!("Read {} on Writebook.", book.title)
    } else {
        book.subtitle.clone()
    };
    Ok(crate::discovered_slabs::_layout::page(
        &ctx,
        &format!("{} · Writebook", book.title),
        Some(&description),
        body,
    )
    .into_response())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn renders_book_toc_with_editor_dialog_and_hides_private_books() {
        let app = crate::test_app().await;

        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Web Press",
                    "admin_name": "Ada",
                    "admin_email": "ada@example.com",
                    "password": "super-secret-password"
                }),
            )
            .await;
        let cookie = setup.session_cookie().unwrap();

        let pub_book: Value = app
            .post_json_with_cookie(
                "/api/books",
                &cookie,
                &json!({ "title": "Field Guide", "author": "Ada", "published": true }),
            )
            .await
            .json();
        let pub_id = pub_book["id"].as_str().unwrap();
        let pub_slug = pub_book["slug"].as_str().unwrap();

        app.post_json_with_cookie(
            &format!("/api/books/{pub_id}/pages"),
            &cookie,
            &json!({ "title": "Getting Started", "body": "Welcome" }),
        )
        .await;

        let guest = app.get(&format!("/b/{pub_id}/{pub_slug}")).await;
        assert_eq!(guest.status, StatusCode::OK);
        let guest_html = guest.text();
        assert!(guest_html.contains("Field Guide"));
        assert!(guest_html.contains("Getting Started"));
        assert!(!guest_html.contains("new-page-dialog"));

        let editor = app
            .get_with_cookie(&format!("/b/{pub_id}/{pub_slug}"), &cookie)
            .await;
        assert_eq!(editor.status, StatusCode::OK);
        assert!(editor.text().contains("new-page-dialog"));

        let priv_book: Value = app
            .post_json_with_cookie(
                "/api/books",
                &cookie,
                &json!({ "title": "Secret Notes", "published": false, "everyone_access": false }),
            )
            .await
            .json();
        assert_eq!(
            app.get(&format!(
                "/b/{}/{}",
                priv_book["id"].as_str().unwrap(),
                priv_book["slug"].as_str().unwrap()
            ))
            .await
            .status,
            StatusCode::NOT_FOUND
        );
    }
}
