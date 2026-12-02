use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/books", handle)
        .name("books.create_book")
        .summary("Create a book with validated theme and slug, granting the creator editor access")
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
    if title.is_empty() {
        return Err(SlabError::validation("title", "cannot be empty"));
    }

    let theme = input.theme.trim().to_lowercase();
    if !matches!(
        theme.as_str(),
        "black" | "blue" | "green" | "magenta" | "orange" | "violet" | "white"
    ) {
        return Err(SlabError::validation(
            "theme",
            "must be one of black, blue, green, magenta, orange, violet, white",
        ));
    }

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
