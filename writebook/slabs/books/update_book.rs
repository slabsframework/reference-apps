use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::patch("/api/books/{book_id}", handle)
        .name("books.update_book")
        .summary("Update a book's metadata, theme, visibility, re-slugify its title, and record an audit entry")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub author: Option<String>,
    pub theme: Option<String>,
    pub published: Option<bool>,
    pub everyone_access: Option<bool>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct BookRow {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub author: String,
    pub slug: String,
    pub theme: String,
    pub published: bool,
    pub everyone_access: bool,
    pub created_at: String,
    pub updated_at: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(book_id): Path<String>,
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<Json<BookRow>> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;

    let mut tx = ctx.db.begin().await?;

    let current: BookRow = sqlx::query_as(
        "SELECT id, title, subtitle, author, slug, theme,
                (published != 0) AS published,
                (everyone_access != 0) AS everyone_access,
                created_at, updated_at
         FROM books
         WHERE id = ?",
    )
    .bind(&book_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| SlabError::not_found("book not found"))?;

    let (can_read, can_edit) = if principal.role == "admin" {
        (true, true)
    } else {
        let level: Option<(String,)> =
            sqlx::query_as("SELECT level FROM accesses WHERE book_id = ? AND user_id = ?")
                .bind(&book_id)
                .bind(&principal.user_id)
                .fetch_optional(&mut *tx)
                .await?;
        let read = current.published || current.everyone_access || level.is_some();
        let edit = level.as_ref().is_some_and(|(l,)| l == "editor");
        (read, edit)
    };

    if !can_read {
        return Err(SlabError::not_found("book not found"));
    }
    if !can_edit {
        return Err(SlabError::forbidden("editor permission required"));
    }

    let title = match input.title {
        Some(t) => {
            let trimmed = t.trim().to_string();
            let mut v = Validate::new();
            v.required("title", &trimmed)
                .max_len("title", &trimmed, 160);
            v.finish()?;
            trimmed
        }
        None => current.title,
    };

    let theme = match input.theme {
        Some(t) => {
            let lower = t.trim().to_lowercase();
            let mut v = Validate::new();
            v.one_of(
                "theme",
                &lower,
                &[
                    "black", "blue", "green", "magenta", "orange", "violet", "white",
                ],
            );
            v.finish()?;
            lower
        }
        None => current.theme,
    };

    let subtitle = input
        .subtitle
        .map_or(current.subtitle, |s| s.trim().to_string());
    let author = input
        .author
        .map_or(current.author, |s| s.trim().to_string());
    let mut meta_v = Validate::new();
    meta_v
        .max_len("subtitle", &subtitle, 300)
        .max_len("author", &author, 120);
    meta_v.finish()?;
    let published = input.published.unwrap_or(current.published);
    let everyone_access = input.everyone_access.unwrap_or(current.everyone_access);
    let slug = slug::slugify(&title);
    let now = ctx.clock.now_rfc3339();

    sqlx::query(
        "UPDATE books
         SET title = ?, subtitle = ?, author = ?, slug = ?, theme = ?,
             published = ?, everyone_access = ?, updated_at = ?
         WHERE id = ?",
    )
    .bind(&title)
    .bind(&subtitle)
    .bind(&author)
    .bind(&slug)
    .bind(&theme)
    .bind(i64::from(published))
    .bind(i64::from(everyone_access))
    .bind(&now)
    .bind(&book_id)
    .execute(&mut *tx)
    .await?;

    let action = if published && !current.published {
        "book.published"
    } else if !published && current.published {
        "book.unpublished"
    } else {
        "book.updated"
    };

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&principal.user_id),
            action,
            "book",
            &book_id,
            &json!({
                "title": title,
                "theme": theme,
                "published": published,
                "everyone_access": everyone_access,
            }),
        )
        .await?;

    tx.commit().await?;

    Ok(Json(BookRow {
        id: book_id,
        title,
        subtitle,
        author,
        slug,
        theme,
        published,
        everyone_access,
        created_at: current.created_at,
        updated_at: now,
    }))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn updates_book_reslugifies_and_enforces_editor_permission() {
        let app = crate::test_app().await;

        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Update Press",
                    "admin_name": "Ada",
                    "admin_email": "ada@example.com",
                    "password": "super-secret-password"
                }),
            )
            .await;
        let admin_cookie = setup.session_cookie().unwrap();
        let setup_body: Value = setup.json();
        let join_code = setup_body["join_code"].as_str().unwrap();

        let member = app
            .post_json(
                &format!("/api/join/{join_code}"),
                &json!({
                    "name": "Reader",
                    "email": "reader@example.com",
                    "password": "member-secret-password"
                }),
            )
            .await;
        let member_cookie = member.session_cookie().unwrap();

        let book: Value = app
            .post_json_with_cookie(
                "/api/books",
                &admin_cookie,
                &json!({ "title": "Old Title", "published": true }),
            )
            .await
            .json();
        let book_id = book["id"].as_str().unwrap();
        let url = format!("/api/books/{book_id}");

        assert_eq!(
            app.patch_json_with_cookie(&url, &member_cookie, &json!({ "title": "Hijack" }))
                .await
                .status,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            app.patch_json_with_cookie(&url, &admin_cookie, &json!({ "theme": "rainbow" }))
                .await
                .status,
            StatusCode::UNPROCESSABLE_ENTITY
        );

        let patched = app
            .patch_json_with_cookie(
                &url,
                &admin_cookie,
                &json!({ "title": "New Edition", "theme": "violet", "published": false }),
            )
            .await;
        assert_eq!(patched.status, StatusCode::OK);
        let body: Value = patched.json();
        assert_eq!(body["title"], "New Edition");
        assert_eq!(body["slug"], "new-edition");
        assert_eq!(body["theme"], "violet");
        assert_eq!(body["published"], false);
    }
}
