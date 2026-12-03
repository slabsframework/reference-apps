use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use chrono::Utc;
use serde::Serialize;
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/cards/{card_id}/closure", handle)
        .name("cards.close_card")
        .summary("Close a card atomically (clears Not Now, inserts closure, records event, dispatches webhook), replacing Card::Closeable#close")
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub card_id: String,
    pub closed: bool,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(card_id): Path<String>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;
    let mut tx = ctx.db.begin().await?;

    let card: Option<(String, String, i64, String)> = sqlx::query_as(
        "SELECT c.account_id, c.board_id, c.number, c.title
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

    let Some((account_id, board_id, number, title)) = card else {
        return Err(SlabError::not_found("card not found or no access"));
    };

    let now_str = Utc::now().to_rfc3339();

    sqlx::query("DELETE FROM card_not_nows WHERE card_id = ?")
        .bind(&card_id)
        .execute(&mut *tx)
        .await?;

    let inserted = sqlx::query(
        "INSERT OR IGNORE INTO closures (id, account_id, card_id, user_id, created_at)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(id::new("cls"))
    .bind(&account_id)
    .bind(&card_id)
    .bind(&principal.user_id)
    .bind(&now_str)
    .execute(&mut *tx)
    .await?
    .rows_affected();

    if inserted > 0 {
        sqlx::query("UPDATE cards SET last_active_at = ?, updated_at = ? WHERE id = ?")
            .bind(&now_str)
            .bind(&now_str)
            .bind(&card_id)
            .execute(&mut *tx)
            .await?;

        sqlx::query(
            "INSERT INTO events (id, account_id, board_id, card_id, creator_id, action, particulars_json, created_at)
             VALUES (?, ?, ?, ?, ?, 'card_closed', '{}', ?)",
        )
        .bind(id::new("evt"))
        .bind(&account_id)
        .bind(&board_id)
        .bind(&card_id)
        .bind(&principal.user_id)
        .bind(&now_str)
        .execute(&mut *tx)
        .await?;

        ctx.webhooks
            .dispatch_in_tx(
                &mut tx,
                &board_id,
                "card_closed",
                &json!({ "card_id": card_id, "number": number, "title": title }),
            )
            .await?;
    }

    tx.commit().await?;

    let output = Output {
        card_id,
        closed: true,
    };
    ctx.realtime
        .publish_json(&format!("board:{board_id}"), "card.closed", &output);

    Ok((StatusCode::OK, Json(output)))
}
