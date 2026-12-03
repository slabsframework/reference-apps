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
    SlabDef::post("/api/cards/{card_id}/assignments", handle)
        .name("cards.toggle_assignment")
        .summary("Assign or unassign a user on a card, recording event and dispatching webhooks (replaces Card::Assignable)")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub assignee_id: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub card_id: String,
    pub assignee_id: String,
    pub assigned: bool,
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

    let existing: Option<(String,)> =
        sqlx::query_as("SELECT id FROM assignments WHERE card_id = ? AND assignee_id = ?")
            .bind(&card_id)
            .bind(&input.assignee_id)
            .fetch_optional(&mut *tx)
            .await?;

    let now_str = Utc::now().to_rfc3339();
    let (assigned, action) = if let Some((asg_id,)) = existing {
        sqlx::query("DELETE FROM assignments WHERE id = ?")
            .bind(&asg_id)
            .execute(&mut *tx)
            .await?;
        (false, "card_unassigned")
    } else {
        let valid_assignee: Option<(i64,)> = sqlx::query_as(
            "SELECT 1
             FROM users assignee
             JOIN boards b ON b.id = ?
             LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = assignee.id
             WHERE assignee.id = ?
               AND assignee.account_id = ?
               AND b.account_id = assignee.account_id
               AND (b.all_access = 1 OR a.id IS NOT NULL)",
        )
        .bind(&board_id)
        .bind(&input.assignee_id)
        .bind(&account_id)
        .fetch_optional(&mut *tx)
        .await?;

        if valid_assignee.is_none() {
            return Err(SlabError::validation(
                "assignee_id",
                "assignee does not have access to this board",
            ));
        }

        sqlx::query(
            "INSERT INTO assignments (id, account_id, card_id, assignee_id, assigner_id, created_at)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(id::new("asg"))
        .bind(&account_id)
        .bind(&card_id)
        .bind(&input.assignee_id)
        .bind(&principal.user_id)
        .bind(&now_str)
        .execute(&mut *tx)
        .await?;
        (true, "card_assigned")
    };

    sqlx::query("UPDATE cards SET last_active_at = ?, updated_at = ? WHERE id = ?")
        .bind(&now_str)
        .bind(&now_str)
        .bind(&card_id)
        .execute(&mut *tx)
        .await?;

    let particulars = json!({ "assignee_id": input.assignee_id }).to_string();
    sqlx::query(
        "INSERT INTO events (id, account_id, board_id, card_id, creator_id, action, particulars_json, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id::new("evt"))
    .bind(&account_id)
    .bind(&board_id)
    .bind(&card_id)
    .bind(&principal.user_id)
    .bind(action)
    .bind(&particulars)
    .bind(&now_str)
    .execute(&mut *tx)
    .await?;

    ctx.webhooks
        .dispatch_in_tx(
            &mut tx,
            &board_id,
            action,
            &json!({ "card_id": card_id, "number": number, "title": title, "assignee_id": input.assignee_id }),
        )
        .await?;

    tx.commit().await?;

    Ok((
        StatusCode::OK,
        Json(Output {
            card_id,
            assignee_id: input.assignee_id,
            assigned,
        }),
    ))
}
