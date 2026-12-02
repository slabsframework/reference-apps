use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;
use std::fmt::Write as _;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/books/{book_id}/markdown", handle)
        .name("books.export_markdown")
        .summary("Export an entire book and all its active leaves as text/markdown")
}

#[derive(sqlx::FromRow)]
struct BookRow {
    title: String,
    subtitle: String,
    author: String,
    slug: String,
    published: bool,
    everyone_access: bool,
}

#[derive(sqlx::FromRow)]
struct LeafRow {
    kind: String,
    title: String,
    body: String,
    caption: String,
    blob_id: Option<String>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(book_id): Path<String>,
) -> SlabResult<Response> {
    let principal = ctx.auth.optional_auth(&jar, &headers).await?;

    let book: BookRow = sqlx::query_as(
        "SELECT title, subtitle, author, slug,
                (published != 0) AS published,
                (everyone_access != 0) AS everyone_access
         FROM books
         WHERE id = ?",
    )
    .bind(&book_id)
    .fetch_optional(ctx.db.reader())
    .await?
    .ok_or_else(|| SlabError::not_found("book not found"))?;

    let can_read = match &principal {
        Some(p) if p.role == "admin" => true,
        Some(_) if book.published || book.everyone_access => true,
        Some(p) => {
            let access: Option<(String,)> =
                sqlx::query_as("SELECT level FROM accesses WHERE book_id = ? AND user_id = ?")
                    .bind(&book_id)
                    .bind(&p.user_id)
                    .fetch_optional(ctx.db.reader())
                    .await?;
            access.is_some()
        }
        None => book.published,
    };

    if !can_read {
        return Err(SlabError::forbidden("you do not have access to this book"));
    }

    let leaves: Vec<LeafRow> = sqlx::query_as(
        "SELECT kind, title, body, caption, blob_id
         FROM leaves
         WHERE book_id = ? AND status = 'active'
         ORDER BY position_score ASC, id ASC",
    )
    .bind(&book_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let mut out = String::new();
    let _ = writeln!(out, "# {}", book.title);
    if !book.subtitle.is_empty() {
        let _ = writeln!(out, "\n_{}_", book.subtitle);
    }
    if !book.author.is_empty() {
        let _ = writeln!(out, "\nBy {}", book.author);
    }

    for leaf in &leaves {
        match leaf.kind.as_str() {
            "section" => {
                let _ = writeln!(out, "\n---\n\n# {}", leaf.title);
                if !leaf.body.trim().is_empty() {
                    let _ = writeln!(out, "\n{}", leaf.body.trim());
                }
            }
            "picture" => {
                let _ = writeln!(out, "\n## {}", leaf.title);
                if let Some(blob_id) = &leaf.blob_id {
                    let alt = if leaf.caption.is_empty() {
                        &leaf.title
                    } else {
                        &leaf.caption
                    };
                    let _ = writeln!(out, "\n![{alt}](/uploads/{blob_id})");
                }
                if !leaf.caption.is_empty() {
                    let _ = writeln!(out, "\n_{}_", leaf.caption);
                }
            }
            _ => {
                let _ = writeln!(out, "\n## {}", leaf.title);
                if !leaf.body.trim().is_empty() {
                    let _ = writeln!(out, "\n{}", leaf.body.trim());
                }
            }
        }
    }

    let disp = HeaderValue::from_str(&format!(
        "attachment; filename=\"{}.md\"",
        book.slug.replace('"', "")
    ))
    .unwrap_or_else(|_| HeaderValue::from_static("attachment; filename=\"book.md\""));

    Ok((
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/markdown; charset=utf-8"),
            ),
            (header::CONTENT_DISPOSITION, disp),
        ],
        out,
    )
        .into_response())
}
