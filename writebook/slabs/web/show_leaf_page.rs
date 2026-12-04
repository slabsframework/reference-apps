use axum::{
    extract::{Path, State},
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/b/{book_id}/{book_slug}/{leaf_id}/{leaf_slug}", handle)
        .name("web.show_leaf_page")
        .summary("Book reader page rendering safe Markdown HTML, prev/next navigation, and edit history count")
        .public()
}

#[derive(sqlx::FromRow)]
struct BookRow {
    id: String,
    title: String,
    slug: String,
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
        "SELECT id, title, slug,
                (published != 0) AS published,
                (everyone_access != 0) AS everyone_access
         FROM books
         WHERE id = ?",
    )
    .bind(&book_id)
    .fetch_optional(ctx.db.reader())
    .await?
    .ok_or_else(|| SlabError::not_found("book not found"))?;

    let can_read = match &session {
        Some(s) if s.role == "admin" => true,
        Some(_) if book.published || book.everyone_access => true,
        Some(s) => {
            let access: Option<(String,)> =
                sqlx::query_as("SELECT level FROM accesses WHERE book_id = ? AND user_id = ?")
                    .bind(&book_id)
                    .bind(&s.user_id)
                    .fetch_optional(ctx.db.reader())
                    .await?;
            access.is_some()
        }
        None => book.published,
    };

    if !can_read {
        return Err(SlabError::not_found("book not found"));
    }

    let leaf: LeafRow = sqlx::query_as(
        "SELECT id, kind, title, body, caption, blob_id, updated_at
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

    let body = maud! {
        div class="min-h-screen flex flex-col bg-background text-foreground" {
            header class="border-b border-border bg-card/80 backdrop-blur" {
                div class="mx-auto max-w-3xl flex items-center justify-between gap-3 px-6 py-3.5 text-sm" {
                    nav class="flex items-center gap-2 text-muted-foreground min-w-0" {
                        a href="/" class="hover:text-foreground shrink-0" { "Bookshelf" }
                        span { "/" }
                        a href=(format!("/b/{}/{}", book.id, book.slug))
                          class="font-medium text-foreground hover:underline truncate" {
                            (book.title)
                        }
                    }
                    span class="badge-outline shrink-0 text-xs" {
                        (edit_count) (if edit_count == 1 { " edit" } else { " edits" })
                    }
                }
            }

            main class="mx-auto w-full max-w-3xl flex-1 px-6 py-12 space-y-8" {
                @match leaf.kind.as_str() {
                    "section" => {
                        section class="rounded-xl border border-border bg-card p-10 text-center space-y-4" {
                            p class="text-xs font-semibold uppercase tracking-widest text-muted-foreground" { "Section" }
                            h1 class="text-3xl font-bold tracking-tight" { (leaf.title) }
                            @if !leaf.body.trim().is_empty() {
                                div class="prose mx-auto text-left pt-2" {
                                    (html::render_markdown(&leaf.body))
                                }
                            }
                        }
                    }
                    "picture" => {
                        article class="space-y-6" {
                            h1 class="text-3xl font-bold tracking-tight" { (leaf.title) }
                            @if let Some(blob_id) = &leaf.blob_id {
                                figure class="space-y-3" {
                                    img src=(format!("/uploads/{blob_id}"))
                                        alt=(if leaf.caption.is_empty() { &leaf.title } else { &leaf.caption })
                                        class="w-full rounded-xl border border-border shadow-sm";
                                    @if !leaf.caption.is_empty() {
                                        figcaption class="text-center text-sm text-muted-foreground italic" {
                                            (leaf.caption)
                                        }
                                    }
                                }
                            }
                        }
                    }
                    _ => {
                        article class="space-y-6" {
                            header class="space-y-2 border-b border-border pb-6" {
                                h1 class="text-3xl font-bold tracking-tight" { (leaf.title) }
                                p class="text-xs text-muted-foreground" {
                                    "Updated " (leaf.updated_at) " · " (edit_count) (if edit_count == 1 { " edit" } else { " edits" })
                                }
                            }
                            div class="prose max-w-none" {
                                (html::render_markdown(&leaf.body))
                            }
                        }
                    }
                }

                nav class="flex items-center justify-between gap-4 border-t border-border pt-6 text-sm" {
                    @if let Some(prev) = prev_leaf {
                        a href=(format!("/b/{}/{}/{}/{}", book.id, book.slug, prev.id, prev.slug))
                          class="btn-outline" {
                            "← " (prev.title)
                        }
                    } @else {
                        span {}
                    }
                    a href=(format!("/b/{}/{}", book.id, book.slug))
                      class="text-muted-foreground hover:text-foreground" {
                        "Contents"
                    }
                    @if let Some(next) = next_leaf {
                        a href=(format!("/b/{}/{}/{}/{}", book.id, book.slug, next.id, next.slug))
                          class="btn-outline" {
                            (next.title) " →"
                        }
                    } @else {
                        span {}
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
