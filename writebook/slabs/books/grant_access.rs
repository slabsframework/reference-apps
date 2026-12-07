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
    SlabDef::post("/api/books/{book_id}/accesses", handle)
        .name("books.grant_access")
        .summary("Grant reader or editor access to a user on a book")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub user_id: String,
    #[serde(default = "default_level")]
    pub level: String,
}

fn default_level() -> String {
    "reader".to_string()
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub book_id: String,
    pub user_id: String,
    pub level: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(book_id): Path<String>,
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<Json<Output>> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;

    let level = input.level.trim().to_lowercase();
    if !matches!(level.as_str(), "reader" | "editor") {
        return Err(SlabError::validation("level", "must be reader or editor"));
    }

    let mut tx = ctx.db.begin().await?;

    let book: Option<(bool, bool)> = sqlx::query_as(
        "SELECT (published != 0) AS published, (everyone_access != 0) AS everyone_access
         FROM books
         WHERE id = ?",
    )
    .bind(&book_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((published, everyone_access)) = book else {
        return Err(SlabError::not_found("book not found"));
    };

    let (can_read, can_manage) = if principal.role == "admin" {
        (true, true)
    } else {
        let level: Option<(String,)> =
            sqlx::query_as("SELECT level FROM accesses WHERE book_id = ? AND user_id = ?")
                .bind(&book_id)
                .bind(&principal.user_id)
                .fetch_optional(&mut *tx)
                .await?;
        let read = published || everyone_access || level.is_some();
        let edit = level.as_ref().is_some_and(|(l,)| l == "editor");
        (read, edit)
    };

    if !can_read {
        return Err(SlabError::not_found("book not found"));
    }
    if !can_manage {
        return Err(SlabError::forbidden("editor permission required"));
    }

    let user_exists: Option<(String,)> = sqlx::query_as("SELECT id FROM users WHERE id = ?")
        .bind(&input.user_id)
        .fetch_optional(&mut *tx)
        .await?;
    if user_exists.is_none() {
        return Err(SlabError::not_found("user not found"));
    }

    let now = ctx.clock.now_rfc3339();
    sqlx::query(
        "INSERT INTO accesses (user_id, book_id, level, created_at)
         VALUES (?, ?, ?, ?)
         ON CONFLICT(user_id, book_id) DO UPDATE SET level = excluded.level",
    )
    .bind(&input.user_id)
    .bind(&book_id)
    .bind(&level)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&principal.user_id),
            "book.access_granted",
            "book",
            &book_id,
            &json!({
                "user_id": input.user_id,
                "level": level,
            }),
        )
        .await?;

    tx.commit().await?;

    Ok(Json(Output {
        book_id,
        user_id: input.user_id,
        level,
    }))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn grants_and_updates_access_with_editor_guard() {
        let app = crate::test_app().await;

        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Access Press",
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
                    "name": "Bob",
                    "email": "bob@example.com",
                    "password": "member-secret-password"
                }),
            )
            .await;
        let member_cookie = member.session_cookie().unwrap();
        let member_body: Value = member.json();
        let member_id = member_body["user_id"].as_str().unwrap();

        let book: Value = app
            .post_json_with_cookie(
                "/api/books",
                &admin_cookie,
                &json!({ "title": "Private Book", "published": false, "everyone_access": false }),
            )
            .await
            .json();
        let book_id = book["id"].as_str().unwrap();
        let url = format!("/api/books/{book_id}/accesses");

        assert_eq!(
            app.post_json(&url, &json!({ "user_id": member_id }))
                .await
                .status,
            StatusCode::UNAUTHORIZED
        );
        // Non-editor on private book gets uniform 404
        assert_eq!(
            app.post_json_with_cookie(&url, &member_cookie, &json!({ "user_id": member_id }))
                .await
                .status,
            StatusCode::NOT_FOUND
        );
        // Invalid level -> 422
        assert_eq!(
            app.post_json_with_cookie(
                &url,
                &admin_cookie,
                &json!({ "user_id": member_id, "level": "owner" })
            )
            .await
            .status,
            StatusCode::UNPROCESSABLE_ENTITY
        );
        // A same-origin HTML form cannot send JSON, so an injected form cannot grant access.
        assert_eq!(
            app.post_plain_form_with_cookie(
                &url,
                &admin_cookie,
                &format!("user_id={member_id}&level=editor"),
            )
            .await
            .status,
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        let (grants,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM accesses WHERE book_id = ? AND user_id = ?")
                .bind(book_id)
                .bind(member_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(grants, 0);

        let reader = app
            .post_json_with_cookie(
                &url,
                &admin_cookie,
                &json!({ "user_id": member_id, "level": "reader" }),
            )
            .await;
        assert_eq!(reader.status, StatusCode::OK);
        assert_eq!(reader.json::<Value>()["level"], "reader");

        // Reader still cannot manage access -> 403
        assert_eq!(
            app.post_json_with_cookie(&url, &member_cookie, &json!({ "user_id": member_id }))
                .await
                .status,
            StatusCode::FORBIDDEN
        );

        // Upsert upgrades reader -> editor
        let editor = app
            .post_json_with_cookie(
                &url,
                &admin_cookie,
                &json!({ "user_id": member_id, "level": "editor" }),
            )
            .await;
        assert_eq!(editor.status, StatusCode::OK);
        assert_eq!(editor.json::<Value>()["level"], "editor");

        let audit_entries = app
            .ctx
            .audit
            .list_for_target("book", book_id, 10)
            .await
            .unwrap();
        assert!(audit_entries
            .iter()
            .any(|e| e.action == "book.access_granted"));
    }
}
