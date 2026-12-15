use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;

use super::_state::{
    apply, resolve_expected_fingerprint, FtsSync, LeafCommand, LeafKind, LeafSnapshot, LeafStatus,
    TransitionError,
};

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
    kind: String,
    status: String,
    title: String,
    slug: String,
    body: String,
    position_score: f64,
    fingerprint: String,
    created_at: String,
    updated_at: String,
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
    SlabJson(input): SlabJson<Input>,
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

    let expected_fingerprint =
        resolve_expected_fingerprint(input.expected_fingerprint.as_deref(), &headers)?;

    let current: Option<LeafRow> = sqlx::query_as(
        "SELECT id, kind, status, title, slug, body, position_score, fingerprint, created_at, updated_at
         FROM leaves
         WHERE id = ? AND book_id = ?",
    )
    .bind(&leaf_id)
    .bind(&book_id)
    .fetch_optional(&mut *tx)
    .await?;

    let snapshot = match &current {
        Some(row) => Some(LeafSnapshot {
            kind: LeafKind::parse(&row.kind)
                .map_err(|_| SlabError::internal("invalid leaf kind in database"))?,
            status: LeafStatus::parse(&row.status)
                .map_err(|_| SlabError::internal("invalid leaf status in database"))?,
            fingerprint: row.fingerprint.as_str(),
        }),
        None => None,
    };

    let next_title = match (&input.title, &current) {
        (Some(t), _) => t.trim().to_string(),
        (None, Some(row)) => row.title.clone(),
        (None, None) => String::new(),
    };
    let next_body = match (&input.body, &current) {
        (Some(b), _) => b.clone(),
        (None, Some(row)) => row.body.clone(),
        (None, None) => String::new(),
    };
    let next_fp = fingerprint(&[&next_title, &next_body]);

    let transition = apply(
        snapshot,
        LeafCommand::UpdatePage {
            expected_fingerprint: expected_fingerprint.as_deref(),
            new_fingerprint: next_fp.as_str(),
        },
    )
    .map_err(|err| match err {
        TransitionError::NotFound | TransitionError::AlreadyTrashed | TransitionError::NotAPage => {
            SlabError::not_found("page not found")
        }
        TransitionError::FingerprintConflict => {
            SlabError::conflict("page was modified concurrently (fingerprint mismatch)")
        }
        TransitionError::AlreadyExists
        | TransitionError::UnknownKind
        | TransitionError::UnknownStatus => SlabError::internal("unexpected page transition error"),
    })?;

    let next_kind = transition.next.kind;
    let next_status = transition.next.status;
    let mutated = transition.mutated;
    let edit_action = transition.edit_action;
    let fts_sync = transition.fts_sync;
    let activity_action = transition.activity_action;

    let Some(current) = current else {
        return Err(SlabError::not_found("page not found"));
    };

    let mut v = Validate::new();
    v.required("title", &next_title)
        .max_len("title", &next_title, 200)
        .max_len("body", &next_body, 200_000);
    v.finish()?;

    if !mutated {
        drop(tx);
        return Ok(Json(Output {
            id: current.id,
            book_id,
            kind: next_kind.as_str().to_string(),
            title: current.title,
            slug: current.slug,
            body: current.body,
            position_score: current.position_score,
            status: next_status.as_str().to_string(),
            fingerprint: current.fingerprint,
            created_at: current.created_at,
            updated_at: current.updated_at,
        }));
    }

    let slug = slug::slugify(&next_title);
    let now = ctx.clock.now_rfc3339();

    let updated = sqlx::query(
        "UPDATE leaves
         SET title = ?, slug = ?, body = ?, fingerprint = ?, updated_at = ?
         WHERE id = ? AND book_id = ? AND kind = ? AND status = ? AND fingerprint = ?",
    )
    .bind(&next_title)
    .bind(&slug)
    .bind(&next_body)
    .bind(&next_fp)
    .bind(&now)
    .bind(&current.id)
    .bind(&book_id)
    .bind(LeafKind::Page.as_str())
    .bind(LeafStatus::Active.as_str())
    .bind(&current.fingerprint)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(SlabError::conflict(
            "page was modified concurrently (fingerprint mismatch)",
        ));
    }

    if let Some(edit_action) = edit_action {
        sqlx::query(
            "INSERT INTO edits (id, leaf_id, user_id, action, title_snapshot, body_snapshot, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id::new("edt"))
        .bind(&current.id)
        .bind(&principal.user_id)
        .bind(edit_action.as_str())
        .bind(&next_title)
        .bind(&next_body)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
    }

    if fts_sync == FtsSync::Replace {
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
        .bind(&next_title)
        .bind(&next_body)
        .execute(&mut *tx)
        .await?;
    }

    sqlx::query("UPDATE books SET updated_at = ? WHERE id = ?")
        .bind(&now)
        .bind(&book_id)
        .execute(&mut *tx)
        .await?;

    if let Some(activity) = activity_action {
        ctx.jobs
            .enqueue_in_tx(
                &mut tx,
                "record_book_activity",
                json!({
                    "book_id": book_id,
                    "leaf_id": current.id,
                    "action": activity.as_str()
                }),
            )
            .await?;
    }

    tx.commit().await?;

    Ok(Json(Output {
        id: current.id,
        book_id,
        kind: next_kind.as_str().to_string(),
        title: next_title,
        slug,
        body: next_body,
        position_score: current.position_score,
        status: next_status.as_str().to_string(),
        fingerprint: next_fp,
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

        // No-op save with matching fingerprint returns 200 without adding redundant edits
        let edits_before: Value = app
            .get_with_cookie(
                &format!("/api/books/{book_id}/leaves/{leaf_id}/edits"),
                &admin_cookie,
            )
            .await
            .json();
        let count_before = edits_before["edits"].as_array().unwrap().len();
        let fp2 = updated_body["fingerprint"].as_str().unwrap().to_string();
        let noop = app
            .patch_json_with_cookie(
                &url,
                &admin_cookie,
                &json!({
                    "title": "  Revised Draft  ",
                    "body": "v2",
                    "expected_fingerprint": fp2
                }),
            )
            .await;
        assert_eq!(noop.status, StatusCode::OK);
        let noop_body: Value = noop.json();
        assert_eq!(noop_body["fingerprint"], fp2);
        assert_eq!(noop_body["updated_at"], updated_body["updated_at"]);
        let edits_after: Value = app
            .get_with_cookie(
                &format!("/api/books/{book_id}/leaves/{leaf_id}/edits"),
                &admin_cookie,
            )
            .await
            .json();
        assert_eq!(edits_after["edits"].as_array().unwrap().len(), count_before);

        // Stale fingerprint fails with 409 Conflict even when submitted content matches current
        let stale_noop = app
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
        assert_eq!(stale_noop.status, StatusCode::CONFLICT);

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
