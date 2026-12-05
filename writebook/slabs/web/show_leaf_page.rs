use axum::{
    extract::{Path, State},
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/b/{book_id}/{book_slug}/{leaf_id}/{leaf_slug}", handle)
        .name("web.show_leaf_page")
        .summary("Distraction-free book reader page with editorial prose, gallery picture frames, edit/history drawers, and chapter navigation")
        .public()
}

#[derive(sqlx::FromRow)]
struct BookRow {
    id: String,
    title: String,
    slug: String,
    theme: String,
    published: bool,
    everyone_access: bool,
}

#[derive(sqlx::FromRow)]
struct LeafRow {
    id: String,
    kind: String,
    title: String,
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
    title: String,
    slug: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path((book_id, _book_slug, leaf_id, _leaf_slug)): Path<(String, String, String, String)>,
) -> SlabResult<Response> {
    let session = ctx.auth.optional_session(&jar).await?;

    let book: BookRow = sqlx::query_as(
        "SELECT id, title, slug, theme,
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
        "SELECT id, kind, title, body, caption, blob_id, section_theme, fingerprint, updated_at
         FROM leaves
         WHERE id = ? AND book_id = ? AND status = 'active'",
    )
    .bind(&leaf_id)
    .bind(&book_id)
    .fetch_optional(ctx.db.reader())
    .await?
    .ok_or_else(|| SlabError::not_found("leaf not found"))?;

    let nav_leaves: Vec<NavLeaf> = sqlx::query_as(
        "SELECT id, title, slug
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

    let section_cover_cls = crate::discovered_slabs::_layout::book_cover_class(
        leaf.section_theme.as_deref().unwrap_or(&book.theme),
        &book.slug,
        &leaf.id,
    );
    let container_width = if leaf.kind == "picture" {
        "max-w-4xl"
    } else {
        "max-w-3xl"
    };

    let body = maud! {
        div class="wb-page"
            x-data="{ editing: false, showHistory: false, historyLoaded: false, edits: [], saveError: '', saving: false }" {
            header class="wb-topbar" {
                div class="mx-auto w-full max-w-4xl flex flex-wrap items-center justify-between gap-3 px-5 sm:px-8 py-3 text-sm" {
                    nav class="flex items-center gap-2.5 text-muted-foreground min-w-0" {
                        a href=(format!("/b/{}/{}", book.id, book.slug))
                          class="wb-pill wb-pill-sm shrink-0" {
                            "← Table of Contents"
                        }
                        span class="hidden sm:inline opacity-40" aria-hidden="true" { "/" }
                        a href=(format!("/b/{}/{}", book.id, book.slug))
                          class="hidden sm:inline wb-serif font-semibold text-foreground hover:underline truncate" {
                            (book.title)
                        }
                    }

                    div class="flex items-center gap-2 shrink-0" {
                        span class="text-xs text-muted-foreground tabular-nums px-1" {
                            (edit_count) (if edit_count == 1 { " edit" } else { " edits" })
                        }
                        @if can_edit {
                            @if leaf.kind == "page" {
                                button type="button"
                                       class="wb-pill wb-pill-sm"
                                       "@click"="editing = !editing; showHistory = false" {
                                    span x-text="editing ? 'Close editor' : 'Edit'" { "Edit" }
                                }
                            }
                            button type="button"
                                   class="wb-pill wb-pill-sm"
                                   data-edits-url=(format!("/api/books/{}/leaves/{}/edits", book.id, leaf.id))
                                   "@click"="showHistory = !showHistory; editing = false; if (showHistory && !historyLoaded) { fetch($el.dataset.editsUrl).then(r => r.json()).then(d => { edits = d.edits || []; historyLoaded = true; }); }" {
                                "History"
                            }
                        }
                    }
                }
            }

            main class=(format!("mx-auto w-full {container_width} flex-1 px-5 sm:px-8 py-12 sm:py-16 space-y-10")) {
                @if can_edit && leaf.kind == "page" {
                    section x-show="editing" x-cloak class="card rounded-2xl p-6 sm:p-8 space-y-4 shadow-xs" {
                        div class="flex items-center justify-between border-b border-border pb-3" {
                            h2 class="wb-serif text-lg font-bold tracking-tight" { "Edit Page" }
                            button type="button" class="wb-pill wb-pill-sm" "@click"="editing = false" { "Cancel" }
                        }
                        form class="form space-y-4"
                             data-patch-url=(format!("/api/books/{}/pages/{}", book.id, leaf.id))
                             data-book-base=(format!("/b/{}/{}/{}", book.id, book.slug, leaf.id))
                             data-fingerprint=(leaf.fingerprint)
                             "@submit.prevent"="saving = true; saveError = ''; fetch($el.dataset.patchUrl, { method: 'PATCH', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ title: $refs.editTitle.value, body: $refs.editBody.value, expected_fingerprint: $el.dataset.fingerprint }) }).then(async r => { saving = false; if (r.ok) { const u = await r.json(); window.location.href = $el.dataset.bookBase + '/' + u.slug; } else { const j = await r.json(); saveError = j.message || 'Could not save changes'; } })" {
                            div class="space-y-1" {
                                label class="text-xs font-medium text-muted-foreground" { "Page Title" }
                                input class="input w-full" name="title" x-ref="editTitle" value=(leaf.title) required;
                            }
                            div class="space-y-1" {
                                label class="text-xs font-medium text-muted-foreground" { "Markdown Body" }
                                textarea class="textarea w-full min-h-64 font-mono text-sm leading-relaxed" name="body" x-ref="editBody" { (leaf.body) }
                            }
                            p class="text-sm text-destructive" x-show="saveError" x-text="saveError" x-cloak {}
                            div class="flex justify-end gap-2 pt-1" {
                                button type="button" class="wb-pill" "@click"="editing = false" { "Cancel" }
                                button type="submit" class="wb-pill wb-pill-primary" ":disabled"="saving" {
                                    span x-text="saving ? 'Saving...' : 'Save changes'" { "Save changes" }
                                }
                            }
                        }
                    }
                }

                @if can_edit {
                    section x-show="showHistory" x-cloak class="card rounded-2xl p-6 space-y-4 shadow-xs" {
                        div class="flex items-center justify-between border-b border-border pb-3" {
                            h2 class="wb-serif text-lg font-bold tracking-tight" { "Revision History" }
                            button type="button" class="wb-pill wb-pill-sm" "@click"="showHistory = false" { "Close" }
                        }
                        template x-if="!historyLoaded" {
                            p class="text-sm text-muted-foreground" { "Loading revision history..." }
                        }
                        template x-if="historyLoaded && edits.length === 0" {
                            p class="text-sm text-muted-foreground" { "No revisions recorded yet." }
                        }
                        ul class="divide-y divide-border" {
                            template x-for="rev in edits" ":key"="rev.id" {
                                li class="py-3 flex flex-wrap items-baseline justify-between gap-2 text-sm" {
                                    div class="space-y-0.5 min-w-0" {
                                        p class="font-medium truncate" x-text="rev.title_snapshot" {}
                                        p class="text-xs text-muted-foreground" x-text="(rev.editor_name || 'Author') + ' · ' + rev.action" {}
                                    }
                                    span class="font-mono text-xs text-muted-foreground shrink-0" x-text="rev.created_at" {}
                                }
                            }
                        }
                    }
                }

                @match leaf.kind.as_str() {
                    "section" => {
                        section class="space-y-8" {
                            div class=(format!("rounded-2xl p-10 sm:p-14 text-center space-y-4 shadow-sm {section_cover_cls}")) {
                                p class="text-xs font-semibold uppercase tracking-widest opacity-80" { "Section" }
                                h1 class="wb-serif text-3xl sm:text-5xl font-bold tracking-tight leading-tight" {
                                    (leaf.title)
                                }
                            }
                            @if !leaf.body.trim().is_empty() {
                                div class="wb-prose mx-auto pt-2" {
                                    (html::render_markdown(&leaf.body))
                                }
                            }
                        }
                    }
                    "picture" => {
                        article class="space-y-8" {
                            header class="text-center space-y-2 max-w-2xl mx-auto" {
                                p class="text-xs font-semibold uppercase tracking-widest text-muted-foreground" {
                                    "Picture Page"
                                }
                                h1 class="wb-serif text-3xl sm:text-4xl font-bold tracking-tight" {
                                    (leaf.title)
                                }
                            }
                            @if let Some(blob_id) = &leaf.blob_id {
                                figure class="space-y-4" {
                                    div class="wb-picture-frame" {
                                        img src=(format!("/uploads/{blob_id}"))
                                            alt=(if leaf.caption.is_empty() { &leaf.title } else { &leaf.caption });
                                    }
                                    @if !leaf.caption.is_empty() {
                                        figcaption class="wb-serif text-center text-base text-muted-foreground italic max-w-2xl mx-auto" {
                                            (leaf.caption)
                                        }
                                    }
                                }
                            }
                        }
                    }
                    _ => {
                        article class="mx-auto max-w-[65ch] space-y-8" {
                            header class="space-y-3 border-b border-border pb-7" {
                                h1 class="wb-serif text-3xl sm:text-4xl font-bold tracking-tight leading-tight" {
                                    (leaf.title)
                                }
                                p class="text-xs text-muted-foreground" {
                                    "Updated " (leaf.updated_at) " · " (edit_count) (if edit_count == 1 { " edit" } else { " edits" })
                                }
                            }
                            div class="wb-prose" {
                                (html::render_markdown(&leaf.body))
                            }
                        }
                    }
                }

                // Tactile bottom Previous / Next chapter navigation cards
                nav class="mx-auto max-w-[65ch] border-t border-border pt-10 space-y-5" aria-label="Chapter navigation" {
                    div class="grid grid-cols-1 sm:grid-cols-2 gap-4" {
                        @if let Some(prev) = prev_leaf {
                            a href=(format!("/b/{}/{}/{}/{}", book.id, book.slug, prev.id, prev.slug))
                              class="wb-nav-card text-left group" {
                                span class="text-xs font-medium uppercase tracking-widest text-muted-foreground" {
                                    "← Previous"
                                }
                                span class="wb-serif text-base font-bold group-hover:underline truncate" {
                                    (prev.title)
                                }
                            }
                        } @else {
                            div class="hidden sm:block" {}
                        }

                        @if let Some(next) = next_leaf {
                            a href=(format!("/b/{}/{}/{}/{}", book.id, book.slug, next.id, next.slug))
                              class="wb-nav-card text-left sm:text-right group" {
                                span class="text-xs font-medium uppercase tracking-widest text-muted-foreground" {
                                    "Next →"
                                }
                                span class="wb-serif text-base font-bold group-hover:underline truncate" {
                                    (next.title)
                                }
                            }
                        } @else {
                            div class="hidden sm:block" {}
                        }
                    }

                    div class="flex items-center justify-center gap-4 text-xs text-muted-foreground pt-1" {
                        a href=(format!("/b/{}/{}", book.id, book.slug))
                          class="hover:text-foreground hover:underline" {
                            "Table of Contents"
                        }
                        span aria-hidden="true" { "·" }
                        a href="/"
                          class="hover:text-foreground hover:underline" {
                            "Bookshelf"
                        }
                    }
                }
            }
        }
    };

    let description = format!("{} — from {}.", leaf.title, book.title);
    Ok(crate::discovered_slabs::_layout::page(
        &ctx,
        &format!("{} · {}", leaf.title, book.title),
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
    }
}
