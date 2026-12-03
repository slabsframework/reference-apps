use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/books/{book_id}/leaves/{leaf_id}/edits", handle)
        .name("leaves.list_edits")
        .summary("List revision history snapshots for an active leaf (editor or admin only)")
}

#[derive(sqlx::FromRow)]
struct BookVisibility {
    published: bool,
    everyone_access: bool,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct EditRow {
    pub id: String,
    pub leaf_id: String,
    pub user_id: Option<String>,
    pub editor_name: Option<String>,
    pub action: String,
    pub title_snapshot: String,
    pub body_snapshot: String,
    pub created_at: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub leaf_id: String,
    pub edits: Vec<EditRow>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path((book_id, leaf_id)): Path<(String, String)>,
) -> SlabResult<Json<Output>> {
    let principal = ctx.auth.require_auth(&jar, &headers).await?;

    let book: BookVisibility = sqlx::query_as(
        "SELECT (published != 0) AS published, (everyone_access != 0) AS everyone_access
         FROM books
         WHERE id = ?",
    )
    .bind(&book_id)
    .fetch_optional(ctx.db.reader())
    .await?
    .ok_or_else(|| SlabError::not_found("book not found"))?;

    let (can_read, can_edit) = if principal.role == "admin" {
        (true, true)
    } else {
        let level: Option<(String,)> =
            sqlx::query_as("SELECT level FROM accesses WHERE book_id = ? AND user_id = ?")
                .bind(&book_id)
                .bind(&principal.user_id)
                .fetch_optional(ctx.db.reader())
                .await?;
        let read = book.published || book.everyone_access || level.is_some();
        let edit = level.as_ref().is_some_and(|(l,)| l == "editor");
        (read, edit)
    };

    if !can_read {
        return Err(SlabError::not_found("book not found"));
    }
    if !can_edit {
        return Err(SlabError::forbidden("editor permission required"));
    }

    let leaf_exists: Option<(String,)> =
        sqlx::query_as("SELECT id FROM leaves WHERE id = ? AND book_id = ? AND status = 'active'")
            .bind(&leaf_id)
            .bind(&book_id)
            .fetch_optional(ctx.db.reader())
            .await?;
    if leaf_exists.is_none() {
        return Err(SlabError::not_found("leaf not found"));
    }

    let edits: Vec<EditRow> = sqlx::query_as(
        "SELECT e.id, e.leaf_id, e.user_id, u.name AS editor_name,
                e.action, e.title_snapshot, e.body_snapshot, e.created_at
         FROM edits e
         LEFT JOIN users u ON u.id = e.user_id
         WHERE e.leaf_id = ?
         ORDER BY e.created_at DESC, e.id DESC",
    )
    .bind(&leaf_id)
    .fetch_all(ctx.db.reader())
    .await?;

    Ok(Json(Output { leaf_id, edits }))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn edits_require_auth_editor_role_and_active_leaf() {
        let app = crate::test_app().await;

        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Edits Press",
                    "admin_name": "Ada",
                    "admin_email": "ada@example.com",
                    "password": "super-secret-password"
                }),
            )
            .await;
        let admin_cookie = setup.session_cookie().unwrap();
        let setup_body: Value = setup.json();
        let join_code = setup_body["join_code"].as_str().unwrap();

        let member_res = app
            .post_json(
                &format!("/api/join/{join_code}"),
                &json!({
                    "name": "Reader",
                    "email": "reader@example.com",
                    "password": "member-secret-password"
                }),
            )
            .await;
        let member_cookie = member_res.session_cookie().unwrap();
        let member_body: Value = member_res.json();
        let member_id = member_body["user_id"].as_str().unwrap();

        let book: Value = app
            .post_json_with_cookie(
                "/api/books",
                &admin_cookie,
                &json!({ "title": "Public Book", "published": true }),
            )
            .await
            .json();
        let book_id = book["id"].as_str().unwrap();

        let page: Value = app
            .post_json_with_cookie(
                &format!("/api/books/{book_id}/pages"),
                &admin_cookie,
                &json!({ "title": "Chapter 1", "body": "Initial draft" }),
            )
            .await
            .json();
        let leaf_id = page["id"].as_str().unwrap();

        let url = format!("/api/books/{book_id}/leaves/{leaf_id}/edits");

        // Unauthenticated -> 401
        assert_eq!(app.get(&url).await.status, StatusCode::UNAUTHORIZED);

        // Authenticated non-editor on published book -> 403
        assert_eq!(
            app.get_with_cookie(&url, &member_cookie).await.status,
            StatusCode::FORBIDDEN
        );

        // Admin -> 200
        let admin_res = app.get_with_cookie(&url, &admin_cookie).await;
        assert_eq!(admin_res.status, StatusCode::OK);
        let body: Value = admin_res.json();
        assert_eq!(body["edits"].as_array().unwrap().len(), 1);

        // Grant editor access to member -> 200
        let grant = app
            .post_json_with_cookie(
                &format!("/api/books/{book_id}/accesses"),
                &admin_cookie,
                &json!({ "user_id": member_id, "level": "editor" }),
            )
            .await;
        assert_eq!(grant.status, StatusCode::OK);
        assert_eq!(
            app.get_with_cookie(&url, &member_cookie).await.status,
            StatusCode::OK
        );

        // Trashed leaf -> 404 even for editor/admin
        let trash = app
            .delete_with_cookie(
                &format!("/api/books/{book_id}/leaves/{leaf_id}"),
                &admin_cookie,
            )
            .await;
        assert_eq!(trash.status, StatusCode::OK);
        assert_eq!(
            app.get_with_cookie(&url, &admin_cookie).await.status,
            StatusCode::NOT_FOUND
        );
    }
}
