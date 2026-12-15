use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;

use super::_state::{apply, FtsSync, LeafCommand, LeafKind};

pub fn slab() -> SlabDef {
    SlabDef::post("/api/books/{book_id}/pages", handle)
        .name("leaves.create_page")
        .summary("Create a Markdown page leaf with fractional position, edit snapshot, FTS5 indexing, and atomic job enqueue")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub title: String,
    #[serde(default)]
    pub body: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub id: String,
    pub book_id: String,
    pub kind: String,
    pub title: String,
    pub slug: String,
    pub body: String,
    pub position_score: f64,
    pub status: String,
    pub fingerprint: String,
    pub created_at: String,
    pub updated_at: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(book_id): Path<String>,
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;

    let title = input.title.trim();
    let mut v = Validate::new();
    v.required("title", title)
        .max_len("title", title, 200)
        .max_len("body", &input.body, 200_000);
    v.finish()?;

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

    let (can_read, can_edit) = if principal.role == "admin" {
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
    let slug = slug::slugify(title);
    let fp = fingerprint(&[title, &input.body]);
    let transition = apply(
        None,
        LeafCommand::Create {
            kind: LeafKind::Page,
            fingerprint: fp.as_str(),
        },
    )
    .map_err(|_| SlabError::internal("unexpected create page transition error"))?;
    let now = ctx.clock.now_rfc3339();

    sqlx::query(
        "INSERT INTO leaves
            (id, book_id, kind, title, slug, body, caption, position_score, status, fingerprint, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, '', ?, ?, ?, ?, ?)",
    )
    .bind(&leaf_id)
    .bind(&book_id)
    .bind(transition.next.kind.as_str())
    .bind(title)
    .bind(&slug)
    .bind(&input.body)
    .bind(position_score)
    .bind(transition.next.status.as_str())
    .bind(transition.next.fingerprint)
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    if let Some(edit_action) = transition.edit_action {
        sqlx::query(
            "INSERT INTO edits (id, leaf_id, user_id, action, title_snapshot, body_snapshot, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id::new("edt"))
        .bind(&leaf_id)
        .bind(&principal.user_id)
        .bind(edit_action.as_str())
        .bind(title)
        .bind(&input.body)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
    }

    if transition.fts_sync == FtsSync::Insert {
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
    }

    sqlx::query("UPDATE books SET updated_at = ? WHERE id = ?")
        .bind(&now)
        .bind(&book_id)
        .execute(&mut *tx)
        .await?;

    if let Some(activity) = transition.activity_action {
        ctx.jobs
            .enqueue_in_tx(
                &mut tx,
                "record_book_activity",
                json!({
                    "book_id": book_id,
                    "leaf_id": leaf_id,
                    "action": activity.as_str()
                }),
            )
            .await?;
    }

    tx.commit().await?;

    Ok((
        StatusCode::CREATED,
        Json(Output {
            id: leaf_id,
            book_id,
            kind: transition.next.kind.as_str().to_string(),
            title: title.to_string(),
            slug,
            body: input.body,
            position_score,
            status: transition.next.status.as_str().to_string(),
            fingerprint: fp,
            created_at: now.clone(),
            updated_at: now,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn creates_ordered_pages_and_enforces_editor_guards() {
        let app = crate::test_app().await;

        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Pages Press",
                    "admin_name": "Ada",
                    "admin_email": "ada@example.com",
                    "password": "super-secret-password"
                }),
            )
            .await;
        let admin_cookie = setup.session_cookie().unwrap();
        let setup_body: Value = setup.json();
        let join_code = setup_body["join_code"].as_str().unwrap();

        let member_cookie = app
            .post_json(
                &format!("/api/join/{join_code}"),
                &json!({
                    "name": "Reader",
                    "email": "reader@example.com",
                    "password": "member-secret-password"
                }),
            )
            .await
            .session_cookie()
            .unwrap();

        let book: Value = app
            .post_json_with_cookie(
                "/api/books",
                &admin_cookie,
                &json!({ "title": "Manual", "published": true }),
            )
            .await
            .json();
        let book_id = book["id"].as_str().unwrap();
        let url = format!("/api/books/{book_id}/pages");

        assert_eq!(
            app.post_json(&url, &json!({ "title": "Guest Page" }))
                .await
                .status,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            app.post_json_with_cookie(&url, &member_cookie, &json!({ "title": "Reader Page" }))
                .await
                .status,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            app.post_json_with_cookie(&url, &admin_cookie, &json!({ "title": "   " }))
                .await
                .status,
            StatusCode::UNPROCESSABLE_ENTITY
        );

        let p1 = app
            .post_json_with_cookie(
                &url,
                &admin_cookie,
                &json!({ "title": "Chapter 1", "body": "First body" }),
            )
            .await;
        assert_eq!(p1.status, StatusCode::CREATED);
        let p1_body: Value = p1.json();
        assert_eq!(p1_body["kind"], "page");
        assert_eq!(p1_body["slug"], "chapter-1");
        assert!(!p1_body["fingerprint"].as_str().unwrap().is_empty());

        let p2: Value = app
            .post_json_with_cookie(
                &url,
                &admin_cookie,
                &json!({ "title": "Chapter 2", "body": "Second body" }),
            )
            .await
            .json();
        assert!(
            p2["position_score"].as_f64().unwrap() > p1_body["position_score"].as_f64().unwrap()
        );
    }
}
