use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/books/{book_id}", handle)
        .name("books.show_book")
        .summary("Show a book with its composite fingerprint and active ordered leaves")
        .public()
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct BookDetail {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub author: String,
    pub slug: String,
    pub theme: String,
    pub published: bool,
    pub everyone_access: bool,
    pub cover_blob_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct LeafSummary {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub slug: String,
    pub caption: String,
    pub blob_id: Option<String>,
    pub section_theme: Option<String>,
    pub position_score: f64,
    pub fingerprint: String,
    pub updated_at: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub book: BookDetail,
    pub fingerprint: String,
    pub leaves: Vec<LeafSummary>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(book_id): Path<String>,
) -> SlabResult<Json<Output>> {
    let principal = ctx.auth.optional_auth(&jar, &headers).await?;

    let book: BookDetail = sqlx::query_as(
        "SELECT id, title, subtitle, author, slug, theme,
                (published != 0) AS published,
                (everyone_access != 0) AS everyone_access,
                cover_blob_id, created_at, updated_at
         FROM books
         WHERE id = ?",
    )
    .bind(&book_id)
    .fetch_optional(ctx.db.reader())
    .await?
    .ok_or_else(|| SlabError::not_found("book not found"))?;

    let can_read = match &principal {
        Some(p) if p.role == "admin" => true,
        Some(p) if book.published || book.everyone_access => {
            let _ = p;
            true
        }
        Some(p) => {
            let access: Option<(String,)> =
                sqlx::query_as("SELECT level FROM accesses WHERE book_id = ? AND user_id = ?")
                    .bind(&book_id)
                    .bind(&p.user_id)
                    .fetch_optional(ctx.db.reader())
                    .await?;
            access.is_some()
        }
        None => book.published,
    };

    if !can_read {
        return Err(SlabError::not_found("book not found"));
    }

    let leaves: Vec<LeafSummary> = sqlx::query_as(
        "SELECT id, kind, title, slug, caption, blob_id, section_theme,
                position_score, fingerprint, updated_at
         FROM leaves
         WHERE book_id = ? AND status = 'active'
         ORDER BY position_score ASC, id ASC",
    )
    .bind(&book_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let mut fp_parts: Vec<&str> = Vec::with_capacity(leaves.len() + 3);
    fp_parts.push(&book.id);
    fp_parts.push(&book.title);
    fp_parts.push(&book.updated_at);
    for leaf in &leaves {
        fp_parts.push(&leaf.fingerprint);
    }
    let book_fingerprint = fingerprint(&fp_parts);

    Ok(Json(Output {
        book,
        fingerprint: book_fingerprint,
        leaves,
    }))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn shows_book_fingerprint_active_leaves_and_guards_private_books() {
        let app = crate::test_app().await;

        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Show Press",
                    "admin_name": "Ada",
                    "admin_email": "ada@example.com",
                    "password": "super-secret-password"
                }),
            )
            .await;
        let cookie = setup.session_cookie().unwrap();

        let pub_book: Value = app
            .post_json_with_cookie(
                "/api/books",
                &cookie,
                &json!({ "title": "Public Book", "published": true }),
            )
            .await
            .json();
        let pub_id = pub_book["id"].as_str().unwrap();

        let initial: Value = app.get(&format!("/api/books/{pub_id}")).await.json();
        let fp1 = initial["fingerprint"].as_str().unwrap().to_string();
        assert_eq!(initial["leaves"].as_array().unwrap().len(), 0);

        app.post_json_with_cookie(
            &format!("/api/books/{pub_id}/pages"),
            &cookie,
            &json!({ "title": "Chapter 1", "body": "Hello" }),
        )
        .await;

        let updated = app.get(&format!("/api/books/{pub_id}")).await;
        assert_eq!(updated.status, StatusCode::OK);
        let updated_body: Value = updated.json();
        assert_eq!(updated_body["leaves"].as_array().unwrap().len(), 1);
        assert_ne!(updated_body["fingerprint"].as_str().unwrap(), fp1);

        let priv_book: Value = app
            .post_json_with_cookie(
                "/api/books",
                &cookie,
                &json!({ "title": "Private Book", "published": false, "everyone_access": false }),
            )
            .await
            .json();
        let priv_id = priv_book["id"].as_str().unwrap();

        assert_eq!(
            app.get(&format!("/api/books/{priv_id}")).await.status,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            app.get_with_cookie(&format!("/api/books/{priv_id}"), &cookie)
                .await
                .status,
            StatusCode::OK
        );
    }

    #[tokio::test]
    async fn book_leaves_query_uses_index() {
        let app = crate::test_app().await;
        let plan = app
            .ctx
            .db
            .explain_query_plan(
                "SELECT id, title, position_score FROM leaves WHERE book_id = ? AND status = 'active' ORDER BY position_score ASC",
            )
            .await
            .unwrap();
        assert!(
            plan.iter().any(|step| step.contains("USING INDEX")),
            "expected indexed lookup for book leaves, got: {plan:?}"
        );
    }
}
