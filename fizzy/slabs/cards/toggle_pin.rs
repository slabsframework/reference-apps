use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/cards/{card_id}/pin", handle)
        .name("cards.toggle_pin")
        .summary("Pin or unpin a card for the current user, replacing Fizzy Card::Pinnable")
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub card_id: String,
    pub pinned: bool,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(card_id): Path<String>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;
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

    let existing: Option<(String,)> =
        sqlx::query_as("SELECT id FROM pins WHERE card_id = ? AND user_id = ?")
            .bind(&card_id)
            .bind(&principal.user_id)
            .fetch_optional(&mut *tx)
            .await?;

    let pinned = if let Some((pin_id,)) = existing {
        sqlx::query("DELETE FROM pins WHERE id = ?")
            .bind(&pin_id)
            .execute(&mut *tx)
            .await?;
        false
    } else {
        sqlx::query("INSERT INTO pins (id, account_id, card_id, user_id) VALUES (?, ?, ?, ?)")
            .bind(id::new("pin"))
            .bind(&account_id)
            .bind(&card_id)
            .bind(&principal.user_id)
            .execute(&mut *tx)
            .await?;
        true
    };

    tx.commit().await?;
    Ok((StatusCode::OK, Json(Output { card_id, pinned })))
}
