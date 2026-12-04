use axum::{
    extract::{Path, State},
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/b/{book_id}/{slug}", handle)
        .name("web.show_book_page")
        .summary("Book Table of Contents HTML page with sections, pages, pictures, Markdown export, and native <dialog> page creator")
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

fn theme_accent(theme: &str) -> &'static str {
    match theme {
        "black" => "border-zinc-700 bg-zinc-900 text-zinc-50",
        "green" => "border-emerald-500 bg-emerald-700 text-emerald-50",
        "magenta" => "border-fuchsia-500 bg-fuchsia-700 text-fuchsia-50",
        "orange" => "border-orange-500 bg-orange-600 text-orange-50",
        "violet" => "border-violet-500 bg-violet-700 text-violet-50",
        "white" => "border-zinc-300 bg-zinc-100 text-zinc-900",
        _ => "border-blue-500 bg-blue-700 text-blue-50",
    }
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path((book_id, _slug)): Path<(String, String)>,
) -> SlabResult<Response> {
    let session = ctx.auth.optional_session(&jar).await?;

    let book: BookRow = sqlx::query_as(
        "SELECT id, title, subtitle, author, slug, theme,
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

    let body = maud! {
        div class="min-h-screen flex flex-col bg-background text-foreground" x-data {
            header class="border-b border-border bg-card/80 backdrop-blur" {
                div class="mx-auto max-w-4xl flex flex-wrap items-center justify-between gap-3 px-6 py-3.5" {
                    a href="/" class="text-sm font-medium text-muted-foreground hover:text-foreground" {
                        "← Bookshelf"
                    }
                    div class="flex items-center gap-2" {
                        a class="btn-outline"
                          href=(format!("/api/books/{}/markdown", book.id)) {
                            "Export Markdown"
                        }
                        @if can_edit {
                            button class="btn"
                                   type="button"
                                   "@click"="document.getElementById('new-page-dialog').showModal()" {
                                "+ New Page"
                            }
                        }
                    }
                }
            }

            main class="mx-auto w-full max-w-4xl flex-1 px-6 py-10 space-y-8" {
                section class=(format!("rounded-xl border-l-8 border p-8 space-y-2 {}", theme_accent(&book.theme))) {
                    div class="text-xs uppercase tracking-widest opacity-80" {
                        @if book.published { "Published Book" } @else { "Private Book" }
                    }
                    h1 class="text-3xl font-bold tracking-tight" { (book.title) }
                    @if !book.subtitle.is_empty() {
                        p class="text-base opacity-90" { (book.subtitle) }
                    }
                    @if !book.author.is_empty() {
                        p class="text-sm opacity-80 pt-1" { "By " (book.author) }
                    }
                }

                section class="card p-6 space-y-4" {
                    div class="flex items-center justify-between border-b border-border pb-3" {
                        h2 class="text-base font-semibold tracking-tight" { "Table of Contents" }
                        span class="text-xs text-muted-foreground" { (leaves.len()) " entries" }
                    }

                    ul id="book-toc" class="space-y-2" {
                        @for leaf in &leaves {
                            @match leaf.kind.as_str() {
                                "section" => {
                                    li id=(format!("leaf-{}", leaf.id)) class="pt-4 first:pt-0" {
                                        a href=(format!("/b/{}/{}/{}/{}", book.id, book.slug, leaf.id, leaf.slug))
                                          class="block rounded-md bg-muted/60 px-3 py-2 text-xs font-bold uppercase tracking-wider text-muted-foreground hover:text-foreground" {
                                            (leaf.title)
                                        }
                                    }
                                }
                                "picture" => {
                                    li id=(format!("leaf-{}", leaf.id)) {
                                        a href=(format!("/b/{}/{}/{}/{}", book.id, book.slug, leaf.id, leaf.slug))
                                          class="flex items-center gap-3 rounded-lg border border-transparent px-3 py-2 hover:border-border hover:bg-accent/50" {
                                            @if let Some(blob_id) = &leaf.blob_id {
                                                img src=(format!("/uploads/{blob_id}"))
                                                    alt=(leaf.title)
                                                    class="h-10 w-10 rounded object-cover border border-border";
                                            }
                                            div class="min-w-0 flex-1" {
                                                div class="font-medium truncate" { "🖼 " (leaf.title) }
                                                @if !leaf.caption.is_empty() {
                                                    div class="text-xs text-muted-foreground truncate" { (leaf.caption) }
                                                }
                                            }
                                        }
                                    }
                                }
                                _ => {
                                    li id=(format!("leaf-{}", leaf.id)) {
                                        a href=(format!("/b/{}/{}/{}/{}", book.id, book.slug, leaf.id, leaf.slug))
                                          class="flex items-center justify-between rounded-lg border border-transparent px-3 py-2 hover:border-border hover:bg-accent/50" {
                                            span class="font-medium" { (leaf.title) }
                                            span class="text-xs text-muted-foreground" { "Read →" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            @if can_edit {
                dialog id="new-page-dialog" class="card m-auto w-full max-w-xl p-6 space-y-4 backdrop:bg-black/60" {
                    header class="flex items-center justify-between" {
                        h2 class="text-lg font-semibold" { "Add Markdown Page" }
                        form method="dialog" {
                            button type="submit" class="btn-sm-ghost" aria-label="Close" { "✕" }
                        }
                    }
                    form id="close-new-page-dialog" method="dialog" {}
                    form class="form space-y-3"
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
                            textarea class="textarea w-full min-h-40 font-mono text-sm" name="body" placeholder="Write your chapter in GitHub-flavored Markdown..." {}
                        }
                        div class="flex justify-end gap-2 pt-2" {
                            button type="submit" form="close-new-page-dialog" class="btn-outline" { "Cancel" }
                            button type="submit" class="btn" { "Add Page" }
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
