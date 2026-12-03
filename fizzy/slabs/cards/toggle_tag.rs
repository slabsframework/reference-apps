use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/cards/{card_id}/tags", handle)
        .name("cards.toggle_tag")
        .summary("Find-or-create a tag and toggle it on a card atomically, replacing Fizzy Card::Taggable")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub title: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub card_id: String,
    pub tag: String,
    pub tagged: bool,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(card_id): Path<String>,
    Json(input): Json<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;
    let title = input.title.trim().trim_start_matches('#').to_lowercase();
    let mut v = Validate::new();
    v.required("title", &title).max_len("title", &title, 64);
    v.finish()?;

    let mut tx = ctx.db.begin().await?;

    let card: Option<(String,)> = sqlx::query_as(
        "SELECT c.account_id
         FROM cards c
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE c.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&principal.user_id)
    .bind(&card_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((account_id,)) = card else {
        return Err(SlabError::not_found("card not found or no access"));
    };

    let existing_tag: Option<(String,)> =
        sqlx::query_as("SELECT id FROM tags WHERE account_id = ? AND title = ?")
            .bind(&account_id)
            .bind(&title)
            .fetch_optional(&mut *tx)
            .await?;

    let tag_id = if let Some((tid,)) = existing_tag {
        tid
    } else {
        let tid = id::new("tag");
        sqlx::query("INSERT INTO tags (id, account_id, title) VALUES (?, ?, ?)")
            .bind(&tid)
            .bind(&account_id)
            .bind(&title)
            .execute(&mut *tx)
            .await?;
        tid
    };

    let existing_tagging: Option<(String,)> =
        sqlx::query_as("SELECT id FROM taggings WHERE card_id = ? AND tag_id = ?")
            .bind(&card_id)
            .bind(&tag_id)
            .fetch_optional(&mut *tx)
            .await?;

    let tagged = if let Some((tg_id,)) = existing_tagging {
        sqlx::query("DELETE FROM taggings WHERE id = ?")
            .bind(&tg_id)
            .execute(&mut *tx)
            .await?;
        false
    } else {
        sqlx::query("INSERT INTO taggings (id, account_id, card_id, tag_id) VALUES (?, ?, ?, ?)")
            .bind(id::new("tgg"))
            .bind(&account_id)
            .bind(&card_id)
            .bind(&tag_id)
            .execute(&mut *tx)
            .await?;
        true
    };

    tx.commit().await?;

    Ok((
        StatusCode::OK,
        Json(Output {
            card_id,
            tag: title,
            tagged,
        }),
    ))
}
