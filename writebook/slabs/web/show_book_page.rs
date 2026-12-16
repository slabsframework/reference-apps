use axum::{
    extract::{Path, State},
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/b/{book_id}/{slug}", handle)
        .name("web.show_book_page")
        .summary("Book overview and Grid/List Table of Contents with page thumbnails, dotted leaders, publish switch, Markdown export, and native <dialog> creators")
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
    updated_at: String,
}

#[derive(sqlx::FromRow)]
struct LeafRow {
    id: String,
    kind: String,
    title: String,
    slug: String,
    body: String,
    blob_id: Option<String>,
    section_theme: Option<String>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path((book_id, slug)): Path<(String, String)>,
) -> SlabResult<Response> {
    use crate::discovered_slabs::{_icons as icons, _layout as layout};

    let session = ctx.auth.optional_session(&jar).await?;

    let book: BookRow = sqlx::query_as(
        "SELECT id, title, subtitle, author, slug, theme, cover_blob_id,
                (published != 0) AS published,
                (everyone_access != 0) AS everyone_access, updated_at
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

    if slug != book.slug {
        return Ok(
            Redirect::permanent(&crate::routes::web::show_book_page(&book.id, &book.slug))
                .into_response(),
        );
    }

    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);

    let leaves: Vec<LeafRow> = sqlx::query_as(
        "SELECT id, kind, title, slug, body, blob_id, section_theme
         FROM leaves
         WHERE book_id = ? AND status = 'active'
         ORDER BY position_score ASC, id ASC",
    )
    .bind(&book_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let theme_cls = layout::book_theme_class(&book.theme, &book.slug, &book.id);
    let first_leaf = leaves.first();
    let published_js = if book.published { "true" } else { "false" };

    let body = maud! {
        div class="wb-page"
            x-data=(format!("{{ published: {published_js}, q: '', hits: [], searched: false }}")) {
            header class="wb-header" {
                nav class="wb-header-nav" {
                    a href=(crate::routes::web::show_bookshelf()) class="wb-btn wb-btn-circle" aria-label="Go back to library" title="Back to library" {
                        (icons::arrow_left())
                        span class="wb-sr-only" { "Go back" }
                    }

                    div class="wb-breadcrumbs" {
                        a href=(crate::routes::web::show_bookshelf()) class="wb-btn wb-btn-plain" aria-label="All books" title="All books" {
                            (icons::books())
                            span class="wb-sr-only" { "All books" }
                        }
                        span class="wb-breadcrumbs-sep" aria-hidden="true" { "▸" }
                        strong { (book.title) }
                    }

                    div class="flex items-center gap-2" {
                        @if let Some(first) = first_leaf {
                            a href=(crate::routes::web::show_leaf_page(&book.id, &book.slug, &first.id, &first.slug))
                              class="wb-btn wb-btn-circle"
                              aria-label="Start reading"
                              title="Start reading" {
                                (icons::arrow_right())
                                span class="wb-sr-only" { "Start reading" }
                            }
                        }
                        button type="button"
                               class="wb-btn wb-btn-circle"
                               aria-label="Search this book"
                               title="Search this book"
                               "@click"="document.getElementById('book-search-dialog').showModal()" {
                            (icons::search())
                            span class="wb-sr-only" { "Search this book" }
                        }
                    }
                }
            }

            main class="wb-book-layout flex-1" {
                aside class="wb-book-sidebar" {
                    div class=(format!("wb-cover {theme_cls}")) {
                        @if let Some(blob_id) = &book.cover_blob_id {
                            img src=(crate::routes::uploads::serve_blob(blob_id))
                                alt=(format!("Cover for {}", book.title))
                                class="wb-cover-img";
                        } @else {
                            span class="wb-cover-title" aria-hidden="true" {
                                (book.title)
                            }
                        }
                    }

                    div class="wb-pub-box"
                        ":class"="published ? 'wb-fill-selected' : 'wb-fill-shade'" {
                        @if can_edit {
                            div class="flex items-center justify-center gap-3" {
                                span class="opacity-80" title="Private" { (icons::lock()) }
                                label class="wb-switch" {
                                    input type="checkbox"
                                          class="wb-switch-input"
                                          ":checked"="published"
                                          data-update-url=(crate::routes::books::update_book(&book.id))
                                          "@change"="const next = $event.target.checked; fetch($el.dataset.updateUrl, { method: 'PATCH', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ published: next }) }).then(r => { if (r.ok) { published = next; } else { $event.target.checked = published; } }).catch(() => { $event.target.checked = published; })";
                                    span class="wb-switch-btn" {}
                                    span class="wb-sr-only" { "Publish this book" }
                                }
                                span class="opacity-80" title="Published" { (icons::world()) }
                            }
                            span class="text-xs font-semibold" x-text="published ? 'Published on the web' : 'Private book'" {
                                @if book.published { "Published on the web" } @else { "Private book" }
                            }
                        } @else {
                            div class="flex items-center justify-center gap-2 text-xs font-semibold" {
                                @if book.published {
                                    (icons::world())
                                    span { "Published book" }
                                } @else {
                                    (icons::lock())
                                    span { "Private book" }
                                }
                            }
                        }

                        a class="wb-btn wb-btn-small"
                          href=(crate::routes::books::export_markdown(&book.id)) {
                            (icons::download())
                            span { "Export Markdown" }
                        }
                    }
                }

                section class="wb-toc-container"
                        x-data="{ tocView: 'grid' }"
                        ":class"="tocView === 'list' ? 'wb-toc-mode-list' : 'wb-toc-mode-grid'" {
                    h1 class="wb-book-heading" {
                        strong class="wb-book-heading-title" { (book.title) }
                        @if !book.subtitle.is_empty() {
                            span class="wb-book-heading-sub" { (book.subtitle) }
                        }
                        @if !book.author.is_empty() {
                            span class="wb-book-heading-author" { (book.author) }
                        }
                    }

                    div class="wb-book-toolbar" {
                        label for="toc-list" class="wb-btn wb-btn-circle wb-btn-small" title="List view" {
                            input type="radio"
                                  name="view"
                                  id="toc-list"
                                  value="list"
                                  x-model="tocView";
                            (icons::view_list())
                            span class="wb-sr-only" { "List view" }
                        }

                        label for="toc-grid" class="wb-btn wb-btn-circle wb-btn-small" title="Page view" {
                            input type="radio"
                                  name="view"
                                  id="toc-grid"
                                  value="grid"
                                  checked
                                  x-model="tocView";
                            (icons::view_grid())
                            span class="wb-sr-only" { "Page view" }
                        }

                        span class="text-xs font-semibold uppercase tracking-wider text-muted-foreground ms-2 me-auto" {
                            "Table of Contents"
                        }

                        @if can_edit {
                            button type="button"
                                   class="wb-btn wb-btn-circle wb-btn-small"
                                   title="Add a new text page"
                                   aria-label="Add a new text page"
                                   "@click"="document.getElementById('new-page-dialog').showModal()" {
                                (icons::page_text_add())
                                span class="wb-sr-only" { "Add a new text page" }
                            }
                            button type="button"
                                   class="wb-btn wb-btn-circle wb-btn-small"
                                   title="Add a new picture page"
                                   aria-label="Add a new picture page"
                                   "@click"="document.getElementById('new-picture-dialog').showModal()" {
                                (icons::page_picture_add())
                                span class="wb-sr-only" { "Add a new picture page" }
                            }
                            button type="button"
                                   class="wb-btn wb-btn-circle wb-btn-small"
                                   title="Add a new section page"
                                   aria-label="Add a new section page"
                                   "@click"="document.getElementById('new-section-dialog').showModal()" {
                                (icons::page_section_add())
                                span class="wb-sr-only" { "Add a new section page" }
                            }
                        }
                    }

                    @if leaves.is_empty() {
                        div id="book-empty-state" class="py-12 text-center space-y-2 border border-dashed border-border rounded-xl" {
                            p class="font-bold text-base m-0" { "This book has no pages yet." }
                            p class="text-sm text-muted-foreground m-0" {
                                @if can_edit {
                                    "Pick a page type from the toolbar above to get started."
                                } @else {
                                    "Check back soon as new chapters are published."
                                }
                            }
                        }
                    }

                    ul id="book-toc" class="wb-toc" {
                        @for leaf in &leaves {
                            (layout::render_toc_leaf_item(
                                &book.id,
                                &book.slug,
                                &leaf.id,
                                &leaf.kind,
                                &leaf.title,
                                &leaf.slug,
                                &leaf.body,
                                leaf.blob_id.as_deref(),
                                leaf.section_theme.as_deref(),
                            ))
                        }
                    }
                }
            }

            footer class="py-8 text-center text-xs text-muted-foreground" {
                a href=(crate::routes::web::show_bookshelf()) class="inline-flex items-center gap-2 hover:text-foreground" {
                    (layout::brand_mark())
                    span { "Made with Writebook" }
                }
            }

            dialog id="book-search-dialog" class="wb-dialog wb-shadow" {
                div class="flex flex-col gap-4" {
                    div class="flex items-center justify-between gap-3" {
                        h2 class="text-lg font-extrabold tracking-tight m-0" {
                            "Search " (book.title)
                        }
                        form method="dialog" {
                            button type="submit" class="wb-btn wb-btn-circle wb-btn-small wb-btn-borderless" aria-label="Close" {
                                (icons::remove())
                            }
                        }
                    }
                    form class="flex items-center gap-2"
                         data-book-id=(book.id)
                         data-search-url=(crate::routes::search::search_books())
                         "@submit.prevent"="if (q.trim()) { fetch($el.dataset.searchUrl + '?book_id=' + encodeURIComponent($el.dataset.bookId) + '&q=' + encodeURIComponent(q)).then(r => { if (!r.ok) throw new Error('Search failed'); return r.json(); }).then(d => { hits = d.results || []; searched = true; }).catch(() => { hits = []; searched = true; }); } else { searched = false; hits = []; }" {
                        label class="wb-input-actor flex-1" {
                            input class="wb-input"
                                  type="search"
                                  name="q"
                                  x-model="q"
                                  placeholder="Search pages in this book..."
                                  aria-label="Search this book";
                            (icons::search())
                        }
                        button class="wb-btn wb-btn-reversed" type="submit" { "Search" }
                    }
                    div x-show="searched" x-cloak class="flex flex-col gap-1 max-h-80 overflow-y-auto" {
                        template x-if="hits.length === 0" {
                            p class="text-sm text-muted-foreground py-2 text-center" {
                                "No matching pages in this book."
                            }
                        }
                        template x-for="hit in hits" ":key"="hit.leaf_id" {
                            a class="wb-search-result"
                              ":href"="'/b/' + hit.book_id + '/' + hit.book_slug + '/' + hit.leaf_id + '/' + hit.slug" {
                                strong class="text-sm font-bold" x-text="hit.title" {}
                                span class="text-xs text-muted-foreground" x-text="hit.snippet" {}
                            }
                        }
                    }
                }
            }

            @if can_edit {
                dialog id="new-page-dialog" class="wb-dialog wb-shadow" {
                    div class="flex flex-col gap-5" {
                        header class="flex items-center justify-between" {
                            h2 class="text-xl font-extrabold tracking-tight m-0" { "New Page" }
                            form method="dialog" {
                                button type="submit" class="wb-btn wb-btn-circle wb-btn-small wb-btn-borderless" aria-label="Close" {
                                    (icons::remove())
                                }
                            }
                        }
                        form id="close-new-page-dialog" method="dialog" {}
                        form class="flex flex-col gap-3.5"
                             method="post"
                             action=(crate::routes::web::create_page_form(&book.id))
                             hx-post=(crate::routes::web::create_page_form(&book.id))
                             hx-target="#book-toc"
                             hx-swap="beforeend"
                             "hx-on::after-request"="if (event.detail.successful) { this.reset(); document.getElementById('new-page-errors').innerHTML = ''; document.getElementById('book-empty-state')?.remove(); document.getElementById('new-page-dialog').close(); }" {
                            div id="new-page-errors" {}
                            div class="flex flex-col gap-1" {
                                label class="text-xs font-semibold text-muted-foreground" { "Page Title" }
                                input class="wb-input" name="title" placeholder="Chapter 1: Getting Started" required;
                            }
                            div class="flex flex-col gap-1" {
                                label class="text-xs font-semibold text-muted-foreground" { "Markdown Body" }
                                textarea class="wb-input wb-textarea font-mono text-sm" name="body" placeholder="Write your chapter in GitHub-flavored Markdown..." {}
                            }
                            div class="flex justify-end gap-2 pt-2" {
                                button type="submit" form="close-new-page-dialog" class="wb-btn" { "Cancel" }
                                button type="submit" class="wb-btn wb-btn-positive" { "Add Page" }
                            }
                        }
                    }
                }

                dialog id="new-section-dialog" class="wb-dialog wb-shadow" {
                    div class="flex flex-col gap-5" {
                        header class="flex items-center justify-between" {
                            h2 class="text-xl font-extrabold tracking-tight m-0" { "New Section" }
                            form method="dialog" {
                                button type="submit" class="wb-btn wb-btn-circle wb-btn-small wb-btn-borderless" aria-label="Close" {
                                    (icons::remove())
                                }
                            }
                        }
                        form id="close-new-section-dialog" method="dialog" {}
                        form class="flex flex-col gap-3.5"
                             data-sections-url=(crate::routes::leaves::create_section(&book.id))
                             x-data="{ title: '', body: '', section_theme: 'white', error: '' }"
                             "@submit.prevent"="error = ''; fetch($el.dataset.sectionsUrl, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ title, body, section_theme }) }).then(async r => { if (r.ok) { window.location.reload(); } else { const j = await r.json().catch(() => ({})); const firstField = j.fields && Object.values(j.fields).flat()[0]; error = firstField || j.message || 'Could not create section'; } }).catch(() => { error = 'Could not create section. Check your connection and try again.'; })" {
                            div class="flex flex-col gap-1" {
                                label class="text-xs font-semibold text-muted-foreground" { "Section Title" }
                                input class="wb-input" name="title" x-model="title" placeholder="Part I: Foundations" required;
                            }
                            div class="flex flex-col gap-1" {
                                label class="text-xs font-semibold text-muted-foreground" { "Optional Introduction" }
                                textarea class="wb-input wb-textarea text-sm" name="body" x-model="body" placeholder="A short note introducing this section..." {}
                            }
                            div class="flex flex-col gap-1.5" {
                                span class="text-xs font-semibold text-muted-foreground" { "Section Style" }
                                div class="flex items-center gap-3 text-sm" {
                                    label class="flex items-center gap-2 cursor-pointer" {
                                        input type="radio" name="section_theme" value="white" x-model="section_theme";
                                        span { "Light page" }
                                    }
                                    label class="flex items-center gap-2 cursor-pointer" {
                                        input type="radio" name="section_theme" value="black" x-model="section_theme";
                                        span { "Inverted dark page" }
                                    }
                                }
                            }
                            p class="text-sm text-destructive m-0" x-show="error" x-text="error" x-cloak {}
                            div class="flex justify-end gap-2 pt-2" {
                                button type="submit" form="close-new-section-dialog" class="wb-btn" { "Cancel" }
                                button type="submit" class="wb-btn wb-btn-positive" { "Add Section" }
                            }
                        }
                    }
                }

                dialog id="new-picture-dialog" class="wb-dialog wb-shadow" {
                    div class="flex flex-col gap-5" {
                        header class="flex items-center justify-between" {
                            h2 class="text-xl font-extrabold tracking-tight m-0" { "New Picture" }
                            form method="dialog" {
                                button type="submit" class="wb-btn wb-btn-circle wb-btn-small wb-btn-borderless" aria-label="Close" {
                                    (icons::remove())
                                }
                            }
                        }
                        form id="close-new-picture-dialog" method="dialog" {}
                        form class="flex flex-col gap-3.5"
                             data-pictures-url=(crate::routes::leaves::create_picture(&book.id))
                             x-data="{ uploading: false, error: '' }"
                             "@submit.prevent"="uploading = true; error = ''; const fd = new FormData($el); fetch($el.dataset.picturesUrl, { method: 'POST', body: fd }).then(async r => { uploading = false; if (r.ok) { window.location.reload(); } else { const j = await r.json().catch(() => ({})); const firstField = j.fields && Object.values(j.fields).flat()[0]; error = firstField || j.message || 'Could not upload picture'; } }).catch(() => { uploading = false; error = 'Upload failed. Check your connection and try again.'; })" {
                            div class="flex flex-col gap-1" {
                                label class="text-xs font-semibold text-muted-foreground" { "Image (PNG, JPEG, WebP, GIF)" }
                                input class="wb-input" type="file" name="file" accept="image/png,image/jpeg,image/webp,image/gif" required;
                            }
                            div class="flex flex-col gap-1" {
                                label class="text-xs font-semibold text-muted-foreground" { "Title (optional)" }
                                input class="wb-input" name="title" placeholder="Breadboard Sketch";
                            }
                            div class="flex flex-col gap-1" {
                                label class="text-xs font-semibold text-muted-foreground" { "Caption" }
                                textarea class="wb-input wb-textarea text-sm" name="caption" placeholder="Describe this picture..." {}
                            }
                            p class="text-sm text-destructive m-0" x-show="error" x-text="error" x-cloak {}
                            div class="flex justify-end gap-2 pt-2" {
                                button type="submit" form="close-new-picture-dialog" class="wb-btn" { "Cancel" }
                                button type="submit" class="wb-btn wb-btn-positive" ":disabled"="uploading" {
                                    span x-text="uploading ? 'Uploading...' : 'Add Picture'" { "Add Picture" }
                                }
                            }
                        }
                    }
                }
            }
        }
    };

    let title = format!("{} · Writebook", book.title);
    let description = if book.subtitle.is_empty() {
        format!("Read {} on Writebook.", book.title)
    } else {
        book.subtitle.clone()
    };
    // Only a published book is public. Drafts shared with members stay noindex, and the
    // robots tag depends on the book rather than the viewer, so a crawler and a member who
    // open the same published URL see the same directive. Canonical, Open Graph, and JSON-LD
    // URLs come only from a pinned SLABS_PUBLIC_URL, never from the request's Host header.
    let seo = if book.published && ctx.has_pinned_public_url() {
        let canonical = ctx.public_url(
            None,
            &crate::routes::web::show_book_page(&book.id, &book.slug),
        );
        let image = book
            .cover_blob_id
            .as_deref()
            .map(|blob_id| ctx.public_url(None, &crate::routes::uploads::serve_blob(blob_id)));
        let mut data = serde_json::json!({
            "@context": "https://schema.org",
            "@type": "Book",
            "name": book.title,
            "url": canonical,
            "dateModified": book.updated_at,
            "hasPart": leaves
                .iter()
                .map(|leaf| serde_json::json!({
                    "@type": "Chapter",
                    "name": leaf.title,
                    "url": ctx.public_url(
                        None,
                        &crate::routes::web::show_leaf_page(&book.id, &book.slug, &leaf.id, &leaf.slug),
                    ),
                }))
                .collect::<Vec<_>>(),
        });
        if let Some(map) = data.as_object_mut() {
            if !book.subtitle.is_empty() {
                map.insert("description".into(), book.subtitle.clone().into());
            }
            if !book.author.is_empty() {
                map.insert(
                    "author".into(),
                    serde_json::json!({ "@type": "Person", "name": book.author }),
                );
            }
            if let Some(image) = &image {
                map.insert("image".into(), image.clone().into());
            }
        }
        layout::Seo::indexable(
            &canonical,
            &title,
            &description,
            "book",
            image.as_deref(),
            &data,
        )?
    } else if book.published {
        layout::Seo::index()
    } else {
        layout::Seo::noindex()
    };
    Ok((
        jar,
        layout::page_with_seo(&ctx, &title, Some(&description), flash.as_ref(), seo, body),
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
        let editor_html = editor.text();
        assert!(editor_html.contains("new-page-dialog"));
        assert!(editor_html.contains("id=\"new-page-errors\""));
        assert!(editor_html.contains("for=\"toc-list\""));
        assert!(editor_html.contains("for=\"toc-grid\""));

        // Stale book slug redirects permanently to canonical slug
        let stale = app.get(&format!("/b/{pub_id}/old-slug")).await;
        assert_eq!(stale.status, StatusCode::PERMANENT_REDIRECT);
        assert_eq!(
            stale
                .headers
                .get(axum::http::header::LOCATION)
                .and_then(|v| v.to_str().ok()),
            Some(format!("/b/{pub_id}/{pub_slug}").as_str())
        );

        let priv_book: Value = app
            .post_json_with_cookie(
                "/api/books",
                &cookie,
                &json!({ "title": "Secret Notes", "published": false, "everyone_access": false }),
            )
            .await
            .json();
        let priv_id = priv_book["id"].as_str().unwrap();
        assert_eq!(
            app.get(&format!(
                "/b/{priv_id}/{}",
                priv_book["slug"].as_str().unwrap()
            ))
            .await
            .status,
            StatusCode::NOT_FOUND
        );
        // Stale slug on private book still returns 404 (never leaks canonical slug via redirect)
        assert_eq!(
            app.get(&format!("/b/{priv_id}/wrong-slug")).await.status,
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn published_book_is_indexable_and_draft_is_noindex() {
        let app = crate::test_app_with_public_url("https://books.example.com").await;
        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Seo Press",
                    "admin_name": "Ada",
                    "admin_email": "ada@example.com",
                    "password": "super-secret-password"
                }),
            )
            .await;
        let cookie = setup.session_cookie().unwrap();

        let public: Value = app
            .post_json_with_cookie(
                "/api/books",
                &cookie,
                &json!({ "title": "Open Book", "author": "Ada", "published": true }),
            )
            .await
            .json();
        let public_id = public["id"].as_str().unwrap();
        let public_slug = public["slug"].as_str().unwrap();
        app.post_json_with_cookie(
            &format!("/api/books/{public_id}/pages"),
            &cookie,
            &json!({ "title": "Chapter One", "body": "Hello" }),
        )
        .await;

        let html = app
            .get(&format!("/b/{public_id}/{public_slug}"))
            .await
            .text();
        assert!(html.contains(&format!(
            "rel=\"canonical\" href=\"https://books.example.com/b/{public_id}/{public_slug}\""
        )));
        assert!(html.contains("content=\"index, follow"));
        assert!(html.contains("property=\"og:title\""));
        assert!(html.contains("\"@type\":\"Book\""));
        assert!(html.contains("\"@type\":\"Chapter\""));

        // A signed-in editor opening the same published URL gets the same directive.
        let editor_html = app
            .get_with_cookie(&format!("/b/{public_id}/{public_slug}"), &cookie)
            .await
            .text();
        assert!(editor_html.contains("content=\"index, follow"));

        let draft: Value = app
            .post_json_with_cookie(
                "/api/books",
                &cookie,
                &json!({ "title": "Draft Book", "published": false, "everyone_access": true }),
            )
            .await
            .json();
        let draft_html = app
            .get_with_cookie(
                &format!(
                    "/b/{}/{}",
                    draft["id"].as_str().unwrap(),
                    draft["slug"].as_str().unwrap()
                ),
                &cookie,
            )
            .await
            .text();
        assert!(draft_html.contains("content=\"noindex, follow\""));
        assert!(!draft_html.contains("rel=\"canonical\""));
        assert!(!draft_html.contains("application/ld+json"));
    }
}
