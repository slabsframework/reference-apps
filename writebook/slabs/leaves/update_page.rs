use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use axum_extra::extract::CookieJar;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::patch("/api/books/{book_id}/pages/{leaf_id}", handle)
        .name("leaves.update_page")
        .summary("Update a page leaf with optional optimistic concurrency fingerprint check, edit snapshot, and FTS5 sync")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub title: Option<String>,
    pub body: Option<String>,
    pub expected_fingerprint: Option<String>,
}

#[derive(sqlx::FromRow)]
struct LeafRow {
    id: String,
    title: String,
    body: String,
    position_score: f64,
    fingerprint: String,
    created_at: String,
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
    Path((book_id, leaf_id)): Path<(String, String)>,
    Json(input): Json<Input>,
) -> SlabResult<Json<Output>> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;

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

    let current: LeafRow = sqlx::query_as(
        "SELECT id, title, body, position_score, fingerprint, created_at
         FROM leaves
         WHERE id = ? AND book_id = ? AND kind = 'page' AND status = 'active'",
    )
    .bind(&leaf_id)
    .bind(&book_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| SlabError::not_found("page not found"))?;

    if let Some(expected) = &input.expected_fingerprint {
        if expected != &current.fingerprint {
            return Err(SlabError::conflict(
                "page was modified concurrently (fingerprint mismatch)",
            ));
        }
    }

    let title = match input.title {
        Some(t) => t.trim().to_string(),
        None => current.title,
    };

    let body = input.body.unwrap_or(current.body);

    let mut v = Validate::new();
    v.required("title", &title)
        .max_len("title", &title, 200)
        .max_len("body", &body, 200_000);
    v.finish()?;
    let slug = slug::slugify(&title);
    let fp = fingerprint(&[&title, &body]);
    let now = Utc::now().to_rfc3339();

    sqlx::query(
        "UPDATE leaves
         SET title = ?, slug = ?, body = ?, fingerprint = ?, updated_at = ?
         WHERE id = ?",
    )
    .bind(&title)
    .bind(&slug)
    .bind(&body)
    .bind(&fp)
    .bind(&now)
    .bind(&current.id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO edits (id, leaf_id, user_id, action, title_snapshot, body_snapshot, created_at)
         VALUES (?, ?, ?, 'update', ?, ?, ?)",
    )
    .bind(id::new("edt"))
    .bind(&current.id)
    .bind(&principal.user_id)
    .bind(&title)
    .bind(&body)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    sqlx::query("DELETE FROM leaf_search_index WHERE leaf_id = ?")
        .bind(&current.id)
        .execute(&mut *tx)
        .await?;

    sqlx::query(
        "INSERT INTO leaf_search_index (leaf_id, book_id, title, content)
         VALUES (?, ?, ?, ?)",
    )
    .bind(&current.id)
    .bind(&book_id)
    .bind(&title)
    .bind(&body)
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
                "leaf_id": current.id,
                "action": "page_updated"
            }),
        )
        .await?;

    tx.commit().await?;

    Ok(Json(Output {
        id: current.id,
        book_id,
        kind: "page".to_string(),
        title,
        slug,
        body,
        position_score: current.position_score,
        status: "active".to_string(),
        fingerprint: fp,
        created_at: current.created_at,
        updated_at: now,
    }))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn updates_page_and_detects_stale_fingerprint_conflicts() {
        let app = crate::test_app().await;

        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Edit Press",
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
                &json!({ "title": "Living Book", "published": true }),
            )
            .await
            .json();
        let book_id = book["id"].as_str().unwrap();

        let page: Value = app
            .post_json_with_cookie(
                &format!("/api/books/{book_id}/pages"),
                &admin_cookie,
                &json!({ "title": "Draft", "body": "v1" }),
            )
            .await
            .json();
        let leaf_id = page["id"].as_str().unwrap();
        let fp1 = page["fingerprint"].as_str().unwrap().to_string();
        let url = format!("/api/books/{book_id}/pages/{leaf_id}");

        assert_eq!(
            app.patch_json_with_cookie(&url, &member_cookie, &json!({ "body": "nope" }))
                .await
                .status,
            StatusCode::FORBIDDEN
        );

        let updated = app
            .patch_json_with_cookie(
                &url,
                &admin_cookie,
                &json!({
                    "title": "Revised Draft",
                    "body": "v2",
                    "expected_fingerprint": fp1
                }),
            )
            .await;
        assert_eq!(updated.status, StatusCode::OK);
        let updated_body: Value = updated.json();
        assert_eq!(updated_body["slug"], "revised-draft");
        assert_eq!(updated_body["body"], "v2");
        assert_ne!(updated_body["fingerprint"].as_str().unwrap(), fp1);

        // Reusing stale fingerprint fails with 409 Conflict
        let conflict = app
            .patch_json_with_cookie(
                &url,
                &admin_cookie,
                &json!({ "body": "v3", "expected_fingerprint": fp1 }),
            )
            .await;
        assert_eq!(conflict.status, StatusCode::CONFLICT);
    }
}
