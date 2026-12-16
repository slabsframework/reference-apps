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
    SlabDef::delete("/api/books/{book_id}/leaves/{leaf_id}", handle)
        .name("leaves.trash_leaf")
        .summary("Soft-trash a leaf with optional optimistic fingerprint check, remove it from FTS5 search, and record an edit snapshot")
}

#[derive(Debug, Default, Deserialize)]
pub struct Params {
    pub expected_fingerprint: Option<String>,
}

#[derive(sqlx::FromRow)]
struct LeafRow {
    kind: String,
    status: String,
    title: String,
    body: String,
    caption: String,
    fingerprint: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub id: String,
    pub book_id: String,
    pub status: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path((book_id, leaf_id)): Path<(String, String)>,
    SlabQuery(params): SlabQuery<Params>,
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
        resolve_expected_fingerprint(params.expected_fingerprint.as_deref(), &headers)?;

    let leaf: Option<LeafRow> = sqlx::query_as(
        "SELECT kind, status, title, body, caption, fingerprint
         FROM leaves
         WHERE id = ? AND book_id = ?",
    )
    .bind(&leaf_id)
    .bind(&book_id)
    .fetch_optional(&mut *tx)
    .await?;

    let snapshot = match &leaf {
        Some(row) => Some(LeafSnapshot {
            kind: LeafKind::parse(&row.kind)
                .map_err(|_| SlabError::internal("invalid leaf kind in database"))?,
            status: LeafStatus::parse(&row.status)
                .map_err(|_| SlabError::internal("invalid leaf status in database"))?,
            fingerprint: row.fingerprint.as_str(),
        }),
        None => None,
    };

    let transition = apply(
        snapshot,
        LeafCommand::Trash {
            expected_fingerprint: expected_fingerprint.as_deref(),
        },
    )
    .map_err(|err| match err {
        TransitionError::NotFound | TransitionError::AlreadyTrashed => {
            SlabError::not_found("leaf not found")
        }
        TransitionError::FingerprintConflict => {
            SlabError::conflict("leaf was modified concurrently (fingerprint mismatch)")
        }
        TransitionError::AlreadyExists
        | TransitionError::NotAPage
        | TransitionError::UnknownKind
        | TransitionError::UnknownStatus => {
            SlabError::internal("unexpected trash transition error")
        }
    })?;

    let next_status = transition.next.status;
    let fts_sync = transition.fts_sync;
    let edit_action = transition.edit_action;
    let record_audit = transition.record_audit;
    let activity_action = transition.activity_action;

    let Some(leaf) = leaf else {
        return Err(SlabError::not_found("leaf not found"));
    };

    let now = ctx.clock.now_rfc3339();

    let updated = sqlx::query(
        "UPDATE leaves
         SET status = ?, updated_at = ?
         WHERE id = ? AND book_id = ? AND status = ? AND fingerprint = ?",
    )
    .bind(next_status.as_str())
    .bind(&now)
    .bind(&leaf_id)
    .bind(&book_id)
    .bind(LeafStatus::Active.as_str())
    .bind(&leaf.fingerprint)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(SlabError::conflict(
            "leaf was modified concurrently (fingerprint mismatch)",
        ));
    }

    if fts_sync == FtsSync::Delete {
        sqlx::query("DELETE FROM leaf_search_index WHERE leaf_id = ?")
            .bind(&leaf_id)
            .execute(&mut *tx)
            .await?;
    }

    if let Some(edit_action) = edit_action {
        let snapshot_body = if leaf.kind == "picture" {
            &leaf.caption
        } else {
            &leaf.body
        };
        sqlx::query(
            "INSERT INTO edits (id, leaf_id, user_id, action, title_snapshot, body_snapshot, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id::new("edt"))
        .bind(&leaf_id)
        .bind(&principal.user_id)
        .bind(edit_action.as_str())
        .bind(&leaf.title)
        .bind(snapshot_body)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
    }

    sqlx::query("UPDATE books SET updated_at = ? WHERE id = ?")
        .bind(&now)
        .bind(&book_id)
        .execute(&mut *tx)
        .await?;

    if record_audit {
        ctx.audit
            .record_in_tx(
                &mut tx,
                Some(&principal.user_id),
                "leaf.trashed",
                "book",
                &book_id,
                &json!({
                    "leaf_id": leaf_id,
                    "title": leaf.title,
                }),
            )
            .await?;
    }

    if let Some(activity) = activity_action {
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

    Ok(Json(Output {
        id: leaf_id,
        book_id,
        status: next_status.as_str().to_string(),
    }))
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{Method, Request, StatusCode},
    };
    use serde_json::{json, Value};

    #[tokio::test]
    async fn trashes_leaf_removes_from_view_and_enforces_editor_guard() {
        let app = crate::test_app().await;

        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Trash Press",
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
                &json!({ "title": "Book", "published": true }),
            )
            .await
            .json();
        let book_id = book["id"].as_str().unwrap();

        let page: Value = app
            .post_json_with_cookie(
                &format!("/api/books/{book_id}/pages"),
                &admin_cookie,
                &json!({ "title": "Temp Page", "body": "ephemeral" }),
            )
            .await
            .json();
        let leaf_id = page["id"].as_str().unwrap();
        let fp1 = page["fingerprint"].as_str().unwrap().to_string();
        let url = format!("/api/books/{book_id}/leaves/{leaf_id}");

        let unauth_req = Request::builder()
            .method(Method::DELETE)
            .uri(&url)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            app.request(unauth_req).await.status,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            app.delete_with_cookie(&url, &member_cookie).await.status,
            StatusCode::FORBIDDEN
        );

        // Concurrent edit advances fingerprint from fp1 -> fp2
        let updated: Value = app
            .patch_json_with_cookie(
                &format!("/api/books/{book_id}/pages/{leaf_id}"),
                &admin_cookie,
                &json!({ "body": "edited concurrently", "expected_fingerprint": fp1 }),
            )
            .await
            .json();
        let fp2 = updated["fingerprint"].as_str().unwrap().to_string();
        assert_ne!(fp1, fp2);

        // Stale delete with old query expected_fingerprint -> 409 Conflict, leaf stays active
        let stale_query = app
            .delete_with_cookie(&format!("{url}?expected_fingerprint={fp1}"), &admin_cookie)
            .await;
        assert_eq!(stale_query.status, StatusCode::CONFLICT);
        assert_eq!(app.get(&url).await.status, StatusCode::OK);

        // Stale delete with old If-Match header -> 409 Conflict
        let stale_header_req = Request::builder()
            .method(Method::DELETE)
            .uri(&url)
            .header(axum::http::header::COOKIE, &admin_cookie)
            .header(axum::http::header::IF_MATCH, format!("\"{fp1}\""))
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            app.request(stale_header_req).await.status,
            StatusCode::CONFLICT
        );

        // Matching expected_fingerprint succeeds with 200 OK
        let trashed = app
            .delete_with_cookie(&format!("{url}?expected_fingerprint={fp2}"), &admin_cookie)
            .await;
        assert_eq!(trashed.status, StatusCode::OK);
        assert_eq!(trashed.json::<Value>()["status"], "trashed");

        // Unconditional delete without fingerprint remains backwards-compatible on a second page
        let page2: Value = app
            .post_json_with_cookie(
                &format!("/api/books/{book_id}/pages"),
                &admin_cookie,
                &json!({ "title": "Legacy Delete", "body": "no fp" }),
            )
            .await
            .json();
        let url2 = format!(
            "/api/books/{book_id}/leaves/{}",
            page2["id"].as_str().unwrap()
        );
        assert_eq!(
            app.delete_with_cookie(&url2, &admin_cookie).await.status,
            StatusCode::OK
        );

        assert_eq!(app.get(&url).await.status, StatusCode::NOT_FOUND);
        assert_eq!(
            app.delete_with_cookie(&url, &admin_cookie).await.status,
            StatusCode::NOT_FOUND
        );

        let audit_entries = app
            .ctx
            .audit
            .list_for_target("book", book_id, 10)
            .await
            .unwrap();
        assert!(audit_entries.iter().any(|e| e.action == "leaf.trashed"));
    }

    #[tokio::test]
    async fn trashing_picture_leaf_preserves_caption_in_edit_snapshot() {
        let app = crate::test_app().await;

        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Picture Trash Press",
                    "admin_name": "Ada",
                    "admin_email": "ada@example.com",
                    "password": "super-secret-password"
                }),
            )
            .await;
        let cookie = setup.session_cookie().unwrap();

        let book: Value = app
            .post_json_with_cookie(
                "/api/books",
                &cookie,
                &json!({ "title": "Photo Book", "published": true }),
            )
            .await
            .json();
        let book_id = book["id"].as_str().unwrap();

        let boundary = "----TrashPicBoundary";
        let mut mp = Vec::new();
        mp.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nDiagram\r\n\
                 --{boundary}\r\nContent-Disposition: form-data; name=\"caption\"\r\n\r\nSystem architecture overview\r\n\
                 --{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"arch.png\"\r\nContent-Type: image/png\r\n\r\n"
            )
            .as_bytes(),
        );
        mp.extend_from_slice(b"\x89PNG\r\n\x1a\nfake-png-bytes");
        mp.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        let pic_req = Request::builder()
            .method(Method::POST)
            .uri(format!("/api/books/{book_id}/pictures"))
            .header(
                axum::http::header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .header(axum::http::header::COOKIE, &cookie)
            .body(Body::from(mp))
            .unwrap();
        let pic: Value = app.request(pic_req).await.json();
        let leaf_id = pic["id"].as_str().unwrap();

        let trash = app
            .delete_with_cookie(&format!("/api/books/{book_id}/leaves/{leaf_id}"), &cookie)
            .await;
        assert_eq!(trash.status, StatusCode::OK);

        let (snapshot,): (String,) = sqlx::query_as(
            "SELECT body_snapshot FROM edits WHERE leaf_id = ? AND action = 'trash'",
        )
        .bind(leaf_id)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(snapshot, "System architecture overview");
    }
}
