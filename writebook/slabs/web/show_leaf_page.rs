use axum::{
    extract::{Path, State},
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/b/{book_id}/{book_slug}/{leaf_id}/{leaf_slug}", handle)
        .name("web.show_leaf_page")
        .summary("Distraction-free reading room with collapsible TOC sidebar, floating pill toolbar, inverted dark sections, blurred picture lightbox, and pill navigation")
        .public()
}

#[derive(sqlx::FromRow)]
struct BookRow {
    id: String,
    title: String,
    slug: String,
    author: String,
    published: bool,
    everyone_access: bool,
}

#[derive(sqlx::FromRow)]
struct LeafRow {
    id: String,
    kind: String,
    title: String,
    slug: String,
    body: String,
    caption: String,
    blob_id: Option<String>,
    section_theme: Option<String>,
    fingerprint: String,
    updated_at: String,
}

#[derive(sqlx::FromRow)]
struct NavLeaf {
    id: String,
    kind: String,
    title: String,
    slug: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path((book_id, book_slug, leaf_id, leaf_slug)): Path<(String, String, String, String)>,
) -> SlabResult<Response> {
    use crate::discovered_slabs::{_icons as icons, _layout as layout};

    let session = ctx.auth.optional_session(&jar).await?;

    let book: BookRow = sqlx::query_as(
        "SELECT id, title, slug, author,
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

    let leaf: LeafRow = sqlx::query_as(
        "SELECT id, kind, title, slug, body, caption, blob_id, section_theme, fingerprint,
                updated_at
         FROM leaves
         WHERE id = ? AND book_id = ? AND status = 'active'",
    )
    .bind(&leaf_id)
    .bind(&book_id)
    .fetch_optional(ctx.db.reader())
    .await?
    .ok_or_else(|| SlabError::not_found("leaf not found"))?;

    if book_slug != book.slug || leaf_slug != leaf.slug {
        return Ok(Redirect::permanent(&crate::routes::web::show_leaf_page(
            &book.id, &book.slug, &leaf.id, &leaf.slug,
        ))
        .into_response());
    }

    let nav_leaves: Vec<NavLeaf> = sqlx::query_as(
        "SELECT id, kind, title, slug
         FROM leaves
         WHERE book_id = ? AND status = 'active'
         ORDER BY position_score ASC, id ASC",
    )
    .bind(&book_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let idx = nav_leaves.iter().position(|n| n.id == leaf.id);
    let prev_leaf = idx
        .and_then(|i| i.checked_sub(1))
        .and_then(|i| nav_leaves.get(i));
    let next_leaf = idx.and_then(|i| nav_leaves.get(i + 1));

    let (edit_count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM edits WHERE leaf_id = ?")
        .bind(&leaf.id)
        .fetch_one(ctx.db.reader())
        .await?;

    let is_inverted_section =
        leaf.kind == "section" && matches!(leaf.section_theme.as_deref(), Some("black" | "dark"));

    let shell_cls = if is_inverted_section {
        "wb-reader-shell wb-section-inverted"
    } else {
        "wb-reader-shell"
    };

    let main_cls = match leaf.kind.as_str() {
        "section" => "wb-reader-main wb-reader-main--section",
        "picture" => "wb-reader-main wb-reader-main--picture",
        _ => "wb-reader-main",
    };

    let back_href = match prev_leaf {
        Some(prev) => {
            crate::routes::web::show_leaf_page(&book.id, &book.slug, &prev.id, &prev.slug)
        }
        None => crate::routes::web::show_book_page(&book.id, &book.slug),
    };
    let book_href = crate::routes::web::show_book_page(&book.id, &book.slug);
    let edit_label = if edit_count == 1 {
        "1 edit".to_string()
    } else {
        format!("{edit_count} edits")
    };

    let body = maud! {
        div class=(shell_cls)
            x-data="{ sidebarOpen: false, editing: false, showHistory: false, historyLoaded: false, historyError: '', edits: [], saveError: '', saving: false }" {
            aside id="sidebar"
                  class="wb-sidebar"
                  aria-label="Table of Contents"
                  x-show="sidebarOpen"
                  x-cloak {
                menu class="wb-sidebar-content" {
                    header class="flex items-center justify-between gap-2 pb-3 mb-1 border-b border-border" {
                        a href=(book_href) class="text-base font-extrabold tracking-tight hover:underline truncate" {
                            (book.title)
                        }
                        button type="button"
                               class="wb-btn wb-btn-circle wb-btn-small wb-btn-borderless"
                               aria-label="Close table of contents"
                               "@click"="sidebarOpen = false" {
                            (icons::remove())
                        }
                    }

                    @for item in &nav_leaves {
                        @let is_current = item.id == leaf.id;
                        @let link_cls = match (item.kind == "section", is_current) {
                            (true, true) => "wb-sidebar-link wb-sidebar-link--section wb-sidebar-link--active",
                            (true, false) => "wb-sidebar-link wb-sidebar-link--section",
                            (false, true) => "wb-sidebar-link wb-sidebar-link--active",
                            (false, false) => "wb-sidebar-link",
                        };
                        li {
                            a href=(crate::routes::web::show_leaf_page(&book.id, &book.slug, &item.id, &item.slug))
                              class=(link_cls)
                              aria-current=[is_current.then_some("page")] {
                                span class="truncate" { (item.title) }
                            }
                        }
                    }
                }
            }

            header id="header" class="wb-reader-header" {
                nav class="wb-header-nav" {
                    button type="button"
                           class="wb-btn wb-btn-circle wb-btn-small"
                           ":class"="sidebarOpen ? 'wb-btn-active' : ''"
                           aria-label="Toggle table of contents"
                           title="Table of contents"
                           "@click"="sidebarOpen = !sidebarOpen" {
                        (icons::sidebar())
                        span class="wb-sr-only" { "Table of contents" }
                    }

                    a href=(back_href)
                      class="wb-btn wb-btn-circle wb-btn-small"
                      aria-label="Previous"
                      title="Go back" {
                        (icons::arrow_left())
                        span class="wb-sr-only" { "Previous" }
                    }

                    div class="wb-breadcrumbs" {
                        a href=(crate::routes::web::show_bookshelf()) class="wb-btn wb-btn-plain" aria-label="All books" title="All books" {
                            (icons::books())
                            span class="wb-sr-only" { "All books" }
                        }
                        span class="wb-breadcrumbs-sep" aria-hidden="true" { "▸" }
                        a href=(book_href) { (book.title) }
                        span class="wb-breadcrumbs-sep" aria-hidden="true" { "▸" }
                        strong { (leaf.title) }
                    }

                    button type="button"
                           class="wb-btn wb-btn-circle wb-btn-small"
                           aria-label="Toggle fullscreen"
                           title="Fullscreen"
                           "@click"="if (!document.fullscreenElement) { document.documentElement.requestFullscreen?.(); } else { document.exitFullscreen?.(); }" {
                        (icons::expand())
                        span class="wb-sr-only" { "Toggle fullscreen" }
                    }
                }
            }

            div id="toolbar" class="wb-reader-toolbar" {
                @if can_edit {
                    div class="wb-page-toolbar"
                        ":class"="editing ? 'wb-fill-selected' : 'wb-fill-shade'" {
                        @if leaf.kind == "page" {
                            button type="button"
                                   class="wb-btn wb-btn-small"
                                   ":class"="editing ? 'wb-btn-active' : ''"
                                   "@click"="editing = !editing; showHistory = false" {
                                (icons::pencil())
                                span x-text="editing ? 'Reading' : 'Edit'" { "Edit" }
                            }
                            button type="button"
                                   class="wb-btn wb-btn-circle wb-btn-small wb-btn-positive"
                                   x-show="editing"
                                   x-cloak
                                   ":disabled"="saving"
                                   aria-label="Save changes"
                                   title="Save changes"
                                   "@click"="$refs.editForm.requestSubmit()" {
                                (icons::check())
                                span class="wb-sr-only" { "Save" }
                            }
                        }
                        button type="button"
                               class="wb-btn wb-btn-small"
                               ":class"="showHistory ? 'wb-btn-active' : ''"
                               data-edits-url=(crate::routes::leaves::list_edits(&book.id, &leaf.id))
                               "@click"="showHistory = !showHistory; editing = false; if (showHistory && !historyLoaded) { historyError = ''; fetch($el.dataset.editsUrl).then(r => { if (!r.ok) throw new Error('Could not load revision history'); return r.json(); }).then(d => { edits = d.edits || []; historyLoaded = true; }).catch(() => { historyError = 'Could not load revision history.'; historyLoaded = true; }); }" {
                            (icons::history())
                            span { (edit_label) }
                        }
                    }
                } @else {
                    div class="wb-page-toolbar wb-fill-shade text-xs font-medium text-muted-foreground" {
                        (icons::history())
                        span { (edit_label) }
                    }
                }
            }

            main id="main" class=(main_cls) {
                @if can_edit && leaf.kind == "page" {
                    section x-show="editing" x-cloak class="wb-panel wb-shadow w-full max-w-none mb-8 text-left" {
                        div class="flex items-center justify-between pb-3 mb-4 border-b border-border" {
                            h2 class="text-lg font-extrabold tracking-tight m-0" { "Edit Page" }
                            button type="button" class="wb-btn wb-btn-small" "@click"="editing = false" { "Cancel" }
                        }
                        form class="flex flex-col gap-4"
                             x-ref="editForm"
                             data-patch-url=(crate::routes::leaves::update_page(&book.id, &leaf.id))
                             data-book-base=(format!("/b/{}/{}/{}", book.id, book.slug, leaf.id))
                             data-fingerprint=(leaf.fingerprint)
                             "@submit.prevent"="saving = true; saveError = ''; fetch($el.dataset.patchUrl, { method: 'PATCH', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ title: $refs.editTitle.value, body: $refs.editBody.value, expected_fingerprint: $el.dataset.fingerprint }) }).then(async r => { saving = false; if (r.ok) { const u = await r.json(); window.location.href = $el.dataset.bookBase + '/' + u.slug; } else { const j = await r.json().catch(() => ({})); const firstField = j.fields && Object.values(j.fields).flat()[0]; saveError = firstField || j.message || 'Could not save changes'; } }).catch(() => { saving = false; saveError = 'Could not save changes. Check your connection and try again.'; })" {
                            div class="flex flex-col gap-1" {
                                label class="text-xs font-semibold text-muted-foreground" { "Page Title" }
                                input class="wb-input font-bold" name="title" x-ref="editTitle" value=(leaf.title) required;
                            }
                            div class="flex flex-col gap-1" {
                                label class="text-xs font-semibold text-muted-foreground" { "Markdown Body" }
                                textarea class="wb-input wb-textarea min-h-72 font-mono text-sm" name="body" x-ref="editBody" { (leaf.body) }
                            }
                            p class="text-sm text-destructive m-0" x-show="saveError" x-text="saveError" x-cloak {}
                            div class="flex justify-end gap-2 pt-1" {
                                button type="button" class="wb-btn" "@click"="editing = false" { "Cancel" }
                                button type="submit" class="wb-btn wb-btn-positive" ":disabled"="saving" {
                                    (icons::check())
                                    span x-text="saving ? 'Saving...' : 'Save'" { "Save" }
                                }
                            }
                        }
                    }
                }

                @if can_edit {
                    section x-show="showHistory" x-cloak class="wb-panel wb-shadow w-full max-w-none mb-8 text-left" {
                        div class="flex items-center justify-between pb-3 mb-3 border-b border-border" {
                            h2 class="text-lg font-extrabold tracking-tight m-0" { "Revision History" }
                            button type="button" class="wb-btn wb-btn-small" "@click"="showHistory = false" { "Close" }
                        }
                        template x-if="!historyLoaded" {
                            p class="text-sm text-muted-foreground" { "Loading revision history..." }
                        }
                        p class="text-sm text-destructive m-0" x-show="historyError" x-text="historyError" x-cloak {}
                        template x-if="historyLoaded && !historyError && edits.length === 0" {
                            p class="text-sm text-muted-foreground" { "No revisions recorded yet." }
                        }
                        ul class="divide-y divide-border" {
                            template x-for="rev in edits" ":key"="rev.id" {
                                li class="py-3 flex flex-wrap items-baseline justify-between gap-2 text-sm" {
                                    div class="space-y-0.5 min-w-0" {
                                        p class="font-bold truncate m-0" x-text="rev.title_snapshot" {}
                                        p class="text-xs text-muted-foreground m-0" x-text="(rev.editor_name || 'Author') + ' · ' + rev.action" {}
                                    }
                                    span class="font-mono text-xs text-muted-foreground shrink-0" x-text="rev.created_at" {}
                                }
                            }
                        }
                    }
                }

                @match leaf.kind.as_str() {
                    "section" => {
                        div class="wb-page-section" {
                            h1 { (leaf.title) }
                            @if !leaf.body.trim().is_empty() {
                                div class="wb-prose mt-8 text-center" {
                                    (html::render_markdown(&leaf.body))
                                }
                            }
                        }
                    }
                    "picture" => {
                        figure class="wb-page-picture" {
                            @if let Some(blob_id) = &leaf.blob_id {
                                button type="button"
                                       class="wb-page-picture-trigger"
                                       aria-label="Open full-size image"
                                       "@click"="document.getElementById('picture-lightbox').showModal()" {
                                    img src=(crate::routes::uploads::serve_blob(blob_id))
                                        alt=(if leaf.caption.is_empty() { &leaf.title } else { &leaf.caption })
                                        class="wb-page-picture-img";
                                }
                                dialog id="picture-lightbox"
                                       class="wb-lightbox"
                                       "@click"="if ($event.target === $el) { $el.close(); }" {
                                    form method="dialog" class="wb-lightbox-btn" {
                                        button type="submit" class="wb-btn wb-btn-circle wb-btn-reversed" aria-label="Close lightbox" {
                                            (icons::remove())
                                        }
                                    }
                                    img src=(crate::routes::uploads::serve_blob(blob_id))
                                        alt=(if leaf.caption.is_empty() { &leaf.title } else { &leaf.caption })
                                        class="wb-lightbox-image";
                                }
                            }
                            @if !leaf.caption.is_empty() {
                                figcaption { (leaf.caption) }
                            } @else {
                                figcaption class="font-bold" { (leaf.title) }
                            }
                        }
                    }
                    _ => {
                        article class="wb-prose" {
                            h1 { (leaf.title) }
                            (html::render_markdown(&leaf.body))
                        }
                    }
                }
            }

            footer id="footer" class="wb-reader-footer" {
                nav class="wb-book-nav" aria-label="Chapter navigation" {
                    @if let Some(prev) = prev_leaf {
                        a href=(crate::routes::web::show_leaf_page(&book.id, &book.slug, &prev.id, &prev.slug))
                          class="wb-btn wb-btn-small" {
                            (icons::arrow_left())
                            span class="truncate" { (prev.title) }
                        }
                    }

                    @if let Some(next) = next_leaf {
                        a href=(crate::routes::web::show_leaf_page(&book.id, &book.slug, &next.id, &next.slug))
                          class="wb-btn" {
                            span class="truncate" {
                                span class="font-normal opacity-75" { "Next: " }
                                (next.title)
                            }
                            (icons::arrow_right())
                        }
                    } @else {
                        a href=(book_href) class="wb-btn" {
                            span class="truncate" {
                                span class="font-normal opacity-75" { "Table of contents: " }
                                (book.title)
                            }
                            (icons::arrow_reverse())
                        }
                    }
                }
            }
        }
    };

    let title = format!("{} · {}", leaf.title, book.title);
    let source_text = if leaf.kind == "picture" {
        &leaf.caption
    } else {
        &leaf.body
    };
    let excerpt = html::markdown_excerpt(source_text, 155);
    let description = if excerpt.is_empty() {
        format!("{} in {}.", leaf.title, book.title)
    } else {
        excerpt
    };
    // Mirrors the book page: only a published book's leaves are public and indexable, and
    // absolute URLs come only from a pinned SLABS_PUBLIC_URL.
    let seo = if book.published && ctx.has_pinned_public_url() {
        let canonical = ctx.public_url(
            None,
            &crate::routes::web::show_leaf_page(&book.id, &book.slug, &leaf.id, &leaf.slug),
        );
        let book_url = ctx.public_url(
            None,
            &crate::routes::web::show_book_page(&book.id, &book.slug),
        );
        let image = leaf
            .blob_id
            .as_deref()
            .filter(|_| leaf.kind == "picture")
            .map(|blob_id| ctx.public_url(None, &crate::routes::uploads::serve_blob(blob_id)));
        let mut book_data = serde_json::json!({
            "@type": "Book",
            "name": book.title,
            "url": book_url,
        });
        if let (Some(map), false) = (book_data.as_object_mut(), book.author.is_empty()) {
            map.insert(
                "author".into(),
                serde_json::json!({ "@type": "Person", "name": book.author }),
            );
        }
        let mut data = serde_json::json!({
            "@context": "https://schema.org",
            "@type": "Chapter",
            "name": leaf.title,
            "url": canonical,
            "dateModified": leaf.updated_at,
            "isPartOf": book_data,
        });
        if let (Some(map), Some(image)) = (data.as_object_mut(), &image) {
            map.insert("image".into(), image.clone().into());
        }
        layout::Seo::indexable(
            &canonical,
            &title,
            &description,
            "article",
            image.as_deref(),
            &data,
        )?
    } else if book.published {
        layout::Seo::index()
    } else {
        layout::Seo::noindex()
    };
    Ok(layout::page_with_seo(&ctx, &title, Some(&description), None, seo, body).into_response())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn renders_leaf_html_with_nav_and_guards_private_book() {
        let app = crate::test_app().await;

        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Reader Press",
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
                &json!({ "title": "Handbook", "published": true }),
            )
            .await
            .json();
        let pub_id = pub_book["id"].as_str().unwrap();
        let pub_slug = pub_book["slug"].as_str().unwrap();

        let p1: Value = app
            .post_json_with_cookie(
                &format!("/api/books/{pub_id}/pages"),
                &cookie,
                &json!({ "title": "Intro", "body": "Start **here**" }),
            )
            .await
            .json();
        app.post_json_with_cookie(
            &format!("/api/books/{pub_id}/pages"),
            &cookie,
            &json!({ "title": "Next Steps", "body": "Continue" }),
        )
        .await;

        let res = app
            .get(&format!(
                "/b/{pub_id}/{pub_slug}/{}/{}",
                p1["id"].as_str().unwrap(),
                p1["slug"].as_str().unwrap()
            ))
            .await;
        assert_eq!(res.status, StatusCode::OK);
        let html = res.text();
        assert!(html.contains("<strong>here</strong>"));
        assert!(html.contains("Next Steps"));
        assert!(html.contains("1 edit"));
        assert!(html.contains("name=\"description\" content=\"Start here\""));
        assert!(!html.contains("— from"));

        // Stale leaf or book slug redirects permanently to canonical URL
        let stale = app
            .get(&format!(
                "/b/{pub_id}/old-book-slug/{}/old-page-slug",
                p1["id"].as_str().unwrap()
            ))
            .await;
        assert_eq!(stale.status, StatusCode::PERMANENT_REDIRECT);
        assert_eq!(
            stale
                .headers
                .get(axum::http::header::LOCATION)
                .and_then(|v| v.to_str().ok()),
            Some(
                format!(
                    "/b/{pub_id}/{pub_slug}/{}/{}",
                    p1["id"].as_str().unwrap(),
                    p1["slug"].as_str().unwrap()
                )
                .as_str()
            )
        );

        let priv_book: Value = app
            .post_json_with_cookie(
                "/api/books",
                &cookie,
                &json!({ "title": "Private", "published": false, "everyone_access": false }),
            )
            .await
            .json();
        let priv_id = priv_book["id"].as_str().unwrap();
        let priv_page: Value = app
            .post_json_with_cookie(
                &format!("/api/books/{priv_id}/pages"),
                &cookie,
                &json!({ "title": "Secret" }),
            )
            .await
            .json();
        assert_eq!(
            app.get(&format!(
                "/b/{priv_id}/private/{}/secret",
                priv_page["id"].as_str().unwrap()
            ))
            .await
            .status,
            StatusCode::NOT_FOUND
        );
        // Stale slug on private book leaf still returns 404 (never leaks canonical slug)
        assert_eq!(
            app.get(&format!(
                "/b/{priv_id}/wrong/{}/wrong",
                priv_page["id"].as_str().unwrap()
            ))
            .await
            .status,
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn published_leaf_is_indexable_and_draft_leaf_is_noindex() {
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

        let mut urls = Vec::new();
        for (title, published) in [("Open Book", true), ("Draft Book", false)] {
            let book: Value = app
                .post_json_with_cookie(
                    "/api/books",
                    &cookie,
                    &json!({ "title": title, "published": published, "everyone_access": true }),
                )
                .await
                .json();
            let book_id = book["id"].as_str().unwrap();
            let page: Value = app
                .post_json_with_cookie(
                    &format!("/api/books/{book_id}/pages"),
                    &cookie,
                    &json!({ "title": "Chapter One", "body": "Hello" }),
                )
                .await
                .json();
            urls.push(format!(
                "/b/{book_id}/{}/{}/chapter-one",
                book["slug"].as_str().unwrap(),
                page["id"].as_str().unwrap()
            ));
        }

        let public_html = app.get(&urls[0]).await.text();
        assert!(public_html.contains(&format!(
            "rel=\"canonical\" href=\"https://books.example.com{}\"",
            urls[0]
        )));
        assert!(public_html.contains("content=\"index, follow"));
        assert!(public_html.contains("\"isPartOf\""));

        let draft_html = app.get_with_cookie(&urls[1], &cookie).await.text();
        assert!(draft_html.contains("content=\"noindex, follow\""));
        assert!(!draft_html.contains("rel=\"canonical\""));
    }
}
