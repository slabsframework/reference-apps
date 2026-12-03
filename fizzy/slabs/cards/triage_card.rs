use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/cards/{card_id}/triage", handle)
        .name("cards.triage_card")
        .summary("Move a card into a column (or back to triage when column_id is null), replacing Fizzy Card::Triageable")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub column_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub card_id: String,
    pub column_id: Option<String>,
    pub action: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(card_id): Path<String>,
    Json(input): Json<Input>,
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

    let (action, col_name) = if let Some(col_id) = &input.column_id {
        let col: Option<(String,)> =
            sqlx::query_as("SELECT name FROM columns WHERE id = ? AND board_id = ?")
                .bind(col_id)
                .bind(&board_id)
                .fetch_optional(&mut *tx)
                .await?;
        let Some((name,)) = col else {
            return Err(SlabError::validation(
                "column_id",
                "column must belong to the card's board",
            ));
        };
        ("card_triaged", Some(name))
    } else {
        ("card_sent_back_to_triage", None)
    };

    let now_str = Utc::now().to_rfc3339();

    // Resuming from Not Now or Closed mirrors Fizzy's Card::Triageable#triage_into
    sqlx::query("DELETE FROM card_not_nows WHERE card_id = ?")
        .bind(&card_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM closures WHERE card_id = ?")
        .bind(&card_id)
        .execute(&mut *tx)
        .await?;

    sqlx::query("UPDATE cards SET column_id = ?, last_active_at = ?, updated_at = ? WHERE id = ?")
        .bind(&input.column_id)
        .bind(&now_str)
        .bind(&now_str)
        .bind(&card_id)
        .execute(&mut *tx)
        .await?;

    let event_id = id::new("evt");
    let particulars = json!({ "column": col_name }).to_string();
    sqlx::query(
        "INSERT INTO events (id, account_id, board_id, card_id, creator_id, action, particulars_json, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&event_id)
    .bind(&account_id)
    .bind(&board_id)
    .bind(&card_id)
    .bind(&principal.user_id)
    .bind(action)
    .bind(&particulars)
    .bind(&now_str)
    .execute(&mut *tx)
    .await?;

    // System comment mirrors Fizzy's SystemCommenter without hidden callbacks
    let sys_body = match &col_name {
        Some(name) => format!("Moved to {name}"),
        None => "Sent back to Triage".to_string(),
    };
    sqlx::query(
        "INSERT INTO comments (id, account_id, card_id, creator_id, body, is_system, created_at)
         VALUES (?, ?, ?, ?, ?, 1, ?)",
    )
    .bind(id::new("cmt"))
    .bind(&account_id)
    .bind(&card_id)
    .bind(&principal.user_id)
    .bind(&sys_body)
    .bind(&now_str)
    .execute(&mut *tx)
    .await?;

    ctx.webhooks
        .dispatch_in_tx(
            &mut tx,
            &board_id,
            action,
            &json!({ "card_id": card_id, "number": number, "title": title, "column": col_name }),
        )
        .await?;

    tx.commit().await?;

    let output = Output {
        card_id,
        column_id: input.column_id,
        action: action.to_string(),
    };
    ctx.realtime
        .publish_json(&format!("board:{board_id}"), "card.triaged", &output);

    Ok((StatusCode::OK, Json(output)))
}
