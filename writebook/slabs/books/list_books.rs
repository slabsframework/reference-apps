use axum::{extract::State, http::HeaderMap, Json};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/books", handle)
        .name("books.list_books")
        .summary("List books visible to the caller (published for guests, everyone_access + accesses for members, all for admins)")
        .public()
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct BookItem {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub author: String,
    pub slug: String,
    pub theme: String,
    pub published: bool,
    pub everyone_access: bool,
    pub cover_blob_id: Option<String>,
    pub leaf_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub books: Vec<BookItem>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
) -> SlabResult<Json<Output>> {
    let principal = ctx.auth.optional_auth(&jar, &headers).await?;

    let books: Vec<BookItem> = match principal {
        Some(p) if p.role == "admin" => {
            sqlx::query_as(
                "SELECT b.id, b.title, b.subtitle, b.author, b.slug, b.theme,
                        (b.published != 0) AS published,
                        (b.everyone_access != 0) AS everyone_access,
                        b.cover_blob_id,
                        (SELECT COUNT(*) FROM leaves l WHERE l.book_id = b.id AND l.status = 'active') AS leaf_count,
                        b.created_at, b.updated_at
                 FROM books b
                 ORDER BY b.updated_at DESC, b.id DESC",
            )
            .fetch_all(ctx.db.reader())
            .await?
        }
        Some(p) => {
            sqlx::query_as(
                "SELECT b.id, b.title, b.subtitle, b.author, b.slug, b.theme,
                        (b.published != 0) AS published,
                        (b.everyone_access != 0) AS everyone_access,
                        b.cover_blob_id,
                        (SELECT COUNT(*) FROM leaves l WHERE l.book_id = b.id AND l.status = 'active') AS leaf_count,
                        b.created_at, b.updated_at
                 FROM books b
                 WHERE b.published = 1
                    OR b.everyone_access = 1
                    OR EXISTS (
                        SELECT 1 FROM accesses a
                        WHERE a.book_id = b.id AND a.user_id = ?
                    )
                 ORDER BY b.updated_at DESC, b.id DESC",
            )
            .bind(&p.user_id)
            .fetch_all(ctx.db.reader())
            .await?
        }
        None => {
            sqlx::query_as(
                "SELECT b.id, b.title, b.subtitle, b.author, b.slug, b.theme,
                        (b.published != 0) AS published,
                        (b.everyone_access != 0) AS everyone_access,
                        b.cover_blob_id,
                        (SELECT COUNT(*) FROM leaves l WHERE l.book_id = b.id AND l.status = 'active') AS leaf_count,
                        b.created_at, b.updated_at
                 FROM books b
                 WHERE b.published = 1
                 ORDER BY b.updated_at DESC, b.id DESC",
            )
            .fetch_all(ctx.db.reader())
            .await?
        }
    };

    Ok(Json(Output { books }))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn lists_books_filtered_by_guest_member_and_admin_visibility() {
        let app = crate::test_app().await;

        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "List Press",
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
        let member_body: Value = member.json();
        let member_id = member_body["user_id"].as_str().unwrap();

        app.post_json_with_cookie(
            "/api/books",
            &admin_cookie,
            &json!({ "title": "Public", "published": true, "everyone_access": false }),
        )
        .await;
        app.post_json_with_cookie(
            "/api/books",
            &admin_cookie,
            &json!({ "title": "Team", "published": false, "everyone_access": true }),
        )
        .await;
        let priv_book: Value = app
            .post_json_with_cookie(
                "/api/books",
                &admin_cookie,
                &json!({ "title": "Secret", "published": false, "everyone_access": false }),
            )
            .await
            .json();
        let priv_id = priv_book["id"].as_str().unwrap();

        let guest_res = app.get("/api/books").await;
        assert_eq!(guest_res.status, StatusCode::OK);
        assert_eq!(
            guest_res.json::<Value>()["books"].as_array().unwrap().len(),
            1
        );

        let member_res = app.get_with_cookie("/api/books", &member_cookie).await;
        assert_eq!(
            member_res.json::<Value>()["books"]
                .as_array()
                .unwrap()
                .len(),
            2
        );

        let admin_res = app.get_with_cookie("/api/books", &admin_cookie).await;
        assert_eq!(
            admin_res.json::<Value>()["books"].as_array().unwrap().len(),
            3
        );

        // Granting explicit access exposes the private book to the member
        app.post_json_with_cookie(
            &format!("/api/books/{priv_id}/accesses"),
            &admin_cookie,
            &json!({ "user_id": member_id, "level": "reader" }),
        )
        .await;
        let after = app.get_with_cookie("/api/books", &member_cookie).await;
        assert_eq!(after.json::<Value>()["books"].as_array().unwrap().len(), 3);
    }
}
