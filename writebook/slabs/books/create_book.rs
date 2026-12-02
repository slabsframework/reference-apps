use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use chrono::Utc;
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
    Json(input): Json<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;

    let title = input.title.trim();
    let theme = input.theme.trim().to_lowercase();

    let mut v = Validate::new();
    v.required("title", title)
        .max_len("title", title, 160)
        .one_of(
            "theme",
            &theme,
            &[
                "black", "blue", "green", "magenta", "orange", "violet", "white",
            ],
        );
    v.finish()?;

    let subtitle = input.subtitle.trim().to_string();
    let author = input.author.trim().to_string();
    let slug = slug::slugify(title);
    let book_id = id::new("bok");
    let now = Utc::now().to_rfc3339();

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
