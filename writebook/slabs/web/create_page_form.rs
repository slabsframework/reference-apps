use axum::{
    extract::{Path, State},
    Form,
};
use axum_extra::extract::CookieJar;
use chrono::Utc;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/b/{book_id}/pages", handle)
        .name("web.create_page_form")
        .summary("HTMX form handler: create a Markdown page and return the new TOC row fragment")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub title: String,
    #[serde(default)]
    pub body: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(book_id): Path<String>,
    Form(input): Form<Input>,
) -> SlabResult<Markup> {
    let session = ctx.auth.require_session(&jar).await?;
    let title = input.title.trim();
    let mut v = Validate::new();
    v.required("title", title)
        .max_len("title", title, 200)
        .max_len("body", &input.body, 200_000);
    v.finish()?;

    let mut tx = ctx.db.begin().await?;

    let book: Option<(String, bool, bool)> = sqlx::query_as(
        "SELECT slug, (published != 0) AS published, (everyone_access != 0) AS everyone_access
         FROM books
         WHERE id = ?",
    )
    .bind(&book_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((book_slug, published, everyone_access)) = book else {
        return Err(SlabError::not_found("book not found"));
    };

    let (can_read, can_edit) = if session.role == "admin" {
        (true, true)
    } else {
        let level: Option<(String,)> =
            sqlx::query_as("SELECT level FROM accesses WHERE book_id = ? AND user_id = ?")
                .bind(&book_id)
                .bind(&session.user_id)
                .fetch_optional(&mut *tx)
                .await?;
        let read = published || everyone_access || level.is_some();
        let edit = level.as_ref().is_some_and(|(l,)| l == "editor");
        (read, edit)
    };

    if !can_read {
        return Err(SlabError::not_found("book not found"));
    }
    if !can_edit {
        return Err(SlabError::forbidden("editor permission required"));
    }

    let (max_pos,): (Option<f64>,) = sqlx::query_as(
        "SELECT MAX(position_score) FROM leaves WHERE book_id = ? AND status = 'active'",
    )
    .bind(&book_id)
    .fetch_one(&mut *tx)
    .await?;

    let position_score = position::between(max_pos, None);
    let leaf_id = id::new("lef");
    let leaf_slug = slug::slugify(title);
    let fp = fingerprint(&[title, &input.body]);
    let now = Utc::now().to_rfc3339();

    sqlx::query(
        "INSERT INTO leaves
            (id, book_id, kind, title, slug, body, caption, position_score, status, fingerprint, created_at, updated_at)
         VALUES (?, ?, 'page', ?, ?, ?, '', ?, 'active', ?, ?, ?)",
    )
    .bind(&leaf_id)
    .bind(&book_id)
    .bind(title)
    .bind(&leaf_slug)
    .bind(&input.body)
    .bind(position_score)
    .bind(&fp)
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO edits (id, leaf_id, user_id, action, title_snapshot, body_snapshot, created_at)
         VALUES (?, ?, ?, 'create', ?, ?, ?)",
    )
    .bind(id::new("edt"))
    .bind(&leaf_id)
    .bind(&session.user_id)
    .bind(title)
    .bind(&input.body)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO leaf_search_index (leaf_id, book_id, title, content)
         VALUES (?, ?, ?, ?)",
    )
    .bind(&leaf_id)
    .bind(&book_id)
    .bind(title)
    .bind(&input.body)
    .execute(&mut *tx)
    .await?;

    sqlx::query("UPDATE books SET updated_at = ? WHERE id = ?")
        .bind(&now)
        .bind(&book_id)
        .execute(&mut *tx)
        .await?;

    ctx.jobs
        .enqueue_in_tx(
            &mut tx,
            "record_book_activity",
            json!({
                "book_id": book_id,
                "leaf_id": leaf_id,
                "action": "page_created"
            }),
        )
        .await?;

    let (page_count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM leaves WHERE book_id = ? AND status = 'active' AND kind != 'section'",
    )
    .bind(&book_id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok(maud! {
        li id=(format!("leaf-{leaf_id}")) {
            a href=(format!("/b/{book_id}/{book_slug}/{leaf_id}/{leaf_slug}"))
              class="wb-toc-row group" {
                div class="flex items-baseline gap-3.5 min-w-0 flex-1" {
                    span class="wb-toc-num shrink-0" { (format!("{page_count:02}")) }
                    span class="wb-serif text-base font-medium truncate group-hover:underline" {
                        (title)
                    }
                }
                span class="text-xs text-muted-foreground group-hover:text-foreground transition-colors shrink-0" {
                    "→"
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn htmx_create_page_form_returns_toc_row_fragment() {
        let app = crate::test_app().await;

        app.post_form("/b/bk_missing/pages", "title=Unauthorized&body=Nope")
            .await
            .assert_unauthorized();

        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Press",
                    "admin_name": "Ada",
                    "admin_email": "ada@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let cookie = setup.session_cookie().unwrap();

        let book: Value = app
            .post_json_with_cookie(
                "/api/books",
                &cookie,
                &json!({ "title": "Field Guide", "theme": "green" }),
            )
            .await
            .json();
        let book_id = book["id"].as_str().unwrap();

        let res = app
            .post_form_with_cookie(
                &format!("/b/{book_id}/pages"),
                &cookie,
                "title=Chapter+One&body=Hello+Markdown",
            )
            .await;

        assert_eq!(res.status, StatusCode::OK);
        let html = res.text();
        assert!(html.contains("Chapter One"));
        assert!(html.contains(&format!("/b/{book_id}/field-guide/")));
    }
}
