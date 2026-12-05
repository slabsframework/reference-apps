use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/books/{book_id}/markdown", handle)
        .name("books.export_markdown")
        .summary("Export an entire book and all its active leaves as text/markdown")
        .public()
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
        return Err(SlabError::not_found("book not found"));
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
    out.push_str(&format!("# {}\n", book.title));
    if !book.subtitle.is_empty() {
        out.push_str(&format!("\n_{}_\n", book.subtitle));
    }
    if !book.author.is_empty() {
        out.push_str(&format!("\nBy {}\n", book.author));
    }

    for leaf in &leaves {
        match leaf.kind.as_str() {
            "section" => {
                out.push_str(&format!("\n---\n\n# {}\n", leaf.title));
                if !leaf.body.trim().is_empty() {
                    out.push_str(&format!("\n{}\n", leaf.body.trim()));
                }
            }
            "picture" => {
                out.push_str(&format!("\n## {}\n", leaf.title));
                if let Some(blob_id) = &leaf.blob_id {
                    let alt = if leaf.caption.is_empty() {
                        &leaf.title
                    } else {
                        &leaf.caption
                    };
                    let upload_url = crate::routes::uploads::serve_blob(blob_id);
                    out.push_str(&format!("\n![{alt}]({upload_url})\n"));
                }
                if !leaf.caption.is_empty() {
                    out.push_str(&format!("\n_{}_\n", leaf.caption));
                }
            }
            _ => {
                out.push_str(&format!("\n## {}\n", leaf.title));
                if !leaf.body.trim().is_empty() {
                    out.push_str(&format!("\n{}\n", leaf.body.trim()));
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

#[cfg(test)]
mod tests {
    use axum::http::{header, StatusCode};
    use serde_json::{json, Value};

    #[tokio::test]
    async fn exports_markdown_and_hides_private_books_from_guests() {
        let app = crate::test_app().await;

        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Export Press",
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
                &json!({
                    "title": "Handbook",
                    "subtitle": "Ops Guide",
                    "author": "Ada",
                    "published": true
                }),
            )
            .await
            .json();
        let pub_id = pub_book["id"].as_str().unwrap();

        app.post_json_with_cookie(
            &format!("/api/books/{pub_id}/sections"),
            &cookie,
            &json!({ "title": "Part One" }),
        )
        .await;
        app.post_json_with_cookie(
            &format!("/api/books/{pub_id}/pages"),
            &cookie,
            &json!({ "title": "Chapter 1", "body": "Hello **world**." }),
        )
        .await;

        let exported = app.get(&format!("/api/books/{pub_id}/markdown")).await;
        assert_eq!(exported.status, StatusCode::OK);
        assert_eq!(
            exported
                .headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("text/markdown; charset=utf-8")
        );
        let md = exported.text();
        assert!(md.contains("# Handbook"));
        assert!(md.contains("---\n\n# Part One"));
        assert!(md.contains("## Chapter 1\n\nHello **world**."));

        let priv_book: Value = app
            .post_json_with_cookie(
                "/api/books",
                &cookie,
                &json!({ "title": "Secret", "published": false, "everyone_access": false }),
            )
            .await
            .json();
        let priv_id = priv_book["id"].as_str().unwrap();
        assert_eq!(
            app.get(&format!("/api/books/{priv_id}/markdown"))
                .await
                .status,
            StatusCode::NOT_FOUND
        );
    }
}
