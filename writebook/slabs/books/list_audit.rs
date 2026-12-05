use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/books/{book_id}/audit", handle)
        .name("books.list_audit")
        .summary("List transactional audit log entries for a book")
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub book_id: String,
    pub entries: Vec<AuditEntry>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(book_id): Path<String>,
) -> SlabResult<Json<Output>> {
    let principal = ctx.auth.require_auth(&jar, &headers).await?;

    let book: Option<(bool, bool)> = sqlx::query_as(
        "SELECT (published != 0) AS published, (everyone_access != 0) AS everyone_access
         FROM books
         WHERE id = ?",
    )
    .bind(&book_id)
    .fetch_optional(ctx.db.reader())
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
                .fetch_optional(ctx.db.reader())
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

    let entries = ctx.audit.list_for_target("book", &book_id, 50).await?;

    Ok(Json(Output { book_id, entries }))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn lists_book_update_and_publish_audit_entries() {
        let app = crate::test_app().await;

        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Audit Press",
                    "admin_name": "Editor",
                    "admin_email": "editor@example.com",
                    "password": "super-secret-password"
                }),
            )
            .await;
        let cookie = setup.session_cookie().unwrap();

        let book: Value = app
            .post_json_with_cookie(
                "/api/books",
                &cookie,
                &json!({ "title": "Draft Book", "theme": "blue", "published": false }),
            )
            .await
            .json();
        let book_id = book["id"].as_str().unwrap();

        let patch = app
            .patch_json_with_cookie(
                &format!("/api/books/{book_id}"),
                &cookie,
                &json!({ "published": true }),
            )
            .await;
        assert_eq!(patch.status, StatusCode::OK);

        let audit_res = app
            .get_with_cookie(&format!("/api/books/{book_id}/audit"), &cookie)
            .await;
        assert_eq!(audit_res.status, StatusCode::OK);
        let body: Value = audit_res.json();
        let entries = body["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 2);
        let actions: Vec<&str> = entries
            .iter()
            .map(|e| e["action"].as_str().unwrap())
            .collect();
        assert!(actions.contains(&"book.published"));
        assert!(actions.contains(&"book.created"));
        assert_eq!(entries[0]["target_id"], book_id);
    }

    #[tokio::test]
    async fn restricts_audit_log_to_admins_and_book_editors() {
        let app = crate::test_app().await;

        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Audit Guard Press",
                    "admin_name": "Admin",
                    "admin_email": "admin@example.com",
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
        let member_body: Value = member.json();
        let member_id = member_body["user_id"].as_str().unwrap();

        let pub_book: Value = app
            .post_json_with_cookie(
                "/api/books",
                &admin_cookie,
                &json!({ "title": "Published Book", "published": true }),
            )
            .await
            .json();
        let pub_id = pub_book["id"].as_str().unwrap();

        let priv_book: Value = app
            .post_json_with_cookie(
                "/api/books",
                &admin_cookie,
                &json!({ "title": "Private Book", "published": false, "everyone_access": false }),
            )
            .await
            .json();
        let priv_id = priv_book["id"].as_str().unwrap();

        // Unauthenticated -> 401
        assert_eq!(
            app.get(&format!("/api/books/{pub_id}/audit")).await.status,
            StatusCode::UNAUTHORIZED
        );

        // Non-editor on published book -> 403
        assert_eq!(
            app.get_with_cookie(&format!("/api/books/{pub_id}/audit"), &member_cookie)
                .await
                .status,
            StatusCode::FORBIDDEN
        );

        // Ungranted member on private book -> uniform 404 (no oracle)
        assert_eq!(
            app.get_with_cookie(&format!("/api/books/{priv_id}/audit"), &member_cookie)
                .await
                .status,
            StatusCode::NOT_FOUND
        );

        // Reader on private book -> 403
        app.post_json_with_cookie(
            &format!("/api/books/{priv_id}/accesses"),
            &admin_cookie,
            &json!({ "user_id": member_id, "level": "reader" }),
        )
        .await;
        assert_eq!(
            app.get_with_cookie(&format!("/api/books/{priv_id}/audit"), &member_cookie)
                .await
                .status,
            StatusCode::FORBIDDEN
        );

        // Editor on private book -> 200
        app.post_json_with_cookie(
            &format!("/api/books/{priv_id}/accesses"),
            &admin_cookie,
            &json!({ "user_id": member_id, "level": "editor" }),
        )
        .await;
        assert_eq!(
            app.get_with_cookie(&format!("/api/books/{priv_id}/audit"), &member_cookie)
                .await
                .status,
            StatusCode::OK
        );
    }
}
