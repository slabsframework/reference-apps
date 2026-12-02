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

    let can_read = if principal.role == "admin" || published || everyone_access {
        true
    } else {
        let access: Option<(String,)> =
            sqlx::query_as("SELECT level FROM accesses WHERE book_id = ? AND user_id = ?")
                .bind(&book_id)
                .bind(&principal.user_id)
                .fetch_optional(ctx.db.reader())
                .await?;
        access.is_some()
    };

    if !can_read {
        return Err(SlabError::forbidden("you do not have access to this book"));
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
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["action"], "book.published");
        assert_eq!(entries[0]["target_id"], book_id);
    }
}
