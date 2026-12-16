use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/books", handle)
        .name("books.create_book")
        .summary("Create a book with validated theme and slug, granting the creator editor access")
        .input_schema(json!({
            "type": "object",
            "required": ["title"],
            "properties": {
                "title": { "type": "string", "minLength": 1, "maxLength": 160 },
                "subtitle": { "type": "string" },
                "author": { "type": "string" },
                "theme": {
                    "type": "string",
                    "enum": ["black", "blue", "green", "magenta", "orange", "violet", "white"],
                    "default": "blue"
                },
                "published": { "type": "boolean", "default": false },
                "everyone_access": { "type": "boolean", "default": false }
            }
        }))
        .output_schema(json!({
            "type": "object",
            "required": ["id", "title", "slug", "theme", "published"],
            "properties": {
                "id": { "type": "string" },
                "title": { "type": "string" },
                "slug": { "type": "string" },
                "theme": { "type": "string" },
                "published": { "type": "boolean" }
            }
        }))
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub author: String,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default)]
    pub published: bool,
    #[serde(default)]
    pub everyone_access: bool,
}

fn default_theme() -> String {
    "blue".to_string()
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub author: String,
    pub slug: String,
    pub theme: String,
    pub published: bool,
    pub everyone_access: bool,
    pub created_at: String,
    pub updated_at: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;

    let title = input.title.trim();
    let subtitle = input.subtitle.trim();
    let author = input.author.trim();
    let theme = input.theme.trim().to_lowercase();

    let mut v = Validate::new();
    v.required("title", title)
        .max_len("title", title, 160)
        .max_len("subtitle", subtitle, 300)
        .max_len("author", author, 120)
        .one_of(
            "theme",
            &theme,
            &[
                "black", "blue", "green", "magenta", "orange", "violet", "white",
            ],
        );
    v.finish()?;

    let subtitle = subtitle.to_string();
    let author = author.to_string();
    let slug = slug::slugify(title);
    let book_id = id::new("bok");
    let now = ctx.clock.now_rfc3339();

    let mut tx = ctx.db.begin().await?;

    sqlx::query(
        "INSERT INTO books
            (id, title, subtitle, author, slug, theme, published, everyone_access, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&book_id)
    .bind(title)
    .bind(&subtitle)
    .bind(&author)
    .bind(&slug)
    .bind(&theme)
    .bind(i64::from(input.published))
    .bind(i64::from(input.everyone_access))
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO accesses (user_id, book_id, level, created_at)
         VALUES (?, ?, 'editor', ?)",
    )
    .bind(&principal.user_id)
    .bind(&book_id)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&principal.user_id),
            "book.created",
            "book",
            &book_id,
            &json!({
                "title": title,
                "theme": theme,
                "published": input.published,
                "everyone_access": input.everyone_access,
            }),
        )
        .await?;

    tx.commit().await?;

    Ok((
        StatusCode::CREATED,
        Json(Output {
            id: book_id,
            title: title.to_string(),
            subtitle,
            author,
            slug,
            theme,
            published: input.published,
            everyone_access: input.everyone_access,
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
    async fn creates_book_with_slug_and_validates_auth_and_theme() {
        let app = crate::test_app().await;

        let unauth = app
            .post_json("/api/books", &json!({ "title": "Unauthorized Book" }))
            .await;
        assert_eq!(unauth.status, StatusCode::UNAUTHORIZED);

        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Books Press",
                    "admin_name": "Ada",
                    "admin_email": "ada@example.com",
                    "password": "super-secret-password"
                }),
            )
            .await;
        let cookie = setup.session_cookie().unwrap();

        let bad_theme = app
            .post_json_with_cookie(
                "/api/books",
                &cookie,
                &json!({ "title": "Bad Theme", "theme": "neon-pink" }),
            )
            .await;
        assert_eq!(bad_theme.status, StatusCode::UNPROCESSABLE_ENTITY);

        let res = app
            .post_json_with_cookie(
                "/api/books",
                &cookie,
                &json!({
                    "title": "Shape Up!",
                    "subtitle": "Shipping work that matters",
                    "author": "Ryan",
                    "theme": "GREEN",
                    "published": true
                }),
            )
            .await;
        assert_eq!(res.status, StatusCode::CREATED);
        let body: Value = res.json();
        let book_id = body["id"].as_str().unwrap();
        assert!(book_id.starts_with("bok_"));
        assert_eq!(body["slug"], "shape-up");
        assert_eq!(body["theme"], "green");
        assert_eq!(body["published"], true);

        let audit_entries = app
            .ctx
            .audit
            .list_for_target("book", book_id, 10)
            .await
            .unwrap();
        assert_eq!(audit_entries.len(), 1);
        assert_eq!(audit_entries[0].action, "book.created");
    }
}
