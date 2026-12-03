use chrono::{Duration, Utc};
use serde_json::{json, Value};
use slabs::prelude::*;

pub fn job() -> JobDef {
    JobDef::new("auto_postpone_stale_cards", run)
        .queue("entropy")
        .summary("Fizzy entropy sweep: move stale active cards into Not Now and record card_auto_postponed events")
}

pub fn schedule() -> ScheduleDef {
    ScheduleDef::every(
        std::time::Duration::from_secs(3600),
        "auto_postpone_stale_cards",
        json!({}),
    )
}

#[derive(sqlx::FromRow)]
struct StaleCard {
    id: String,
    account_id: String,
    board_id: String,
    title: String,
    number: i64,
}

async fn run(ctx: AppCtx, payload: Value) -> SlabResult<()> {
    // Allow tests to override `as_of_days_ahead` or pass an explicit cutoff timestamp
    let now = Utc::now();
    let extra_days = payload
        .get("simulate_days_elapsed")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let effective_now = now + Duration::days(extra_days);

    let mut tx = ctx.db.begin().await?;

    // Find every published, open, non-postponed card whose inactivity exceeds its board/account entropy window
    let stale: Vec<StaleCard> = sqlx::query_as(
        "SELECT c.id, c.account_id, c.board_id, c.title, c.number
         FROM cards c
         JOIN boards b ON b.id = c.board_id
         JOIN accounts acc ON acc.id = c.account_id
         LEFT JOIN closures cl ON cl.card_id = c.id
         LEFT JOIN card_not_nows nn ON nn.card_id = c.id
         WHERE c.status = 'published'
           AND cl.id IS NULL
           AND nn.id IS NULL
           AND datetime(c.last_active_at, '+' || COALESCE(b.auto_postpone_days, acc.auto_postpone_days) || ' days') <= datetime(?)",
    )
    .bind(effective_now.to_rfc3339())
    .fetch_all(&mut *tx)
    .await?;

    let now_str = now.to_rfc3339();
    for card in stale {
        let nn_id = id::new("nnw");
        sqlx::query(
            "INSERT OR IGNORE INTO card_not_nows (id, account_id, card_id, user_id, created_at)
             VALUES (?, ?, ?, NULL, ?)",
        )
        .bind(&nn_id)
        .bind(&card.account_id)
        .bind(&card.id)
        .bind(&now_str)
        .execute(&mut *tx)
        .await?;

        sqlx::query("UPDATE cards SET column_id = NULL, updated_at = ? WHERE id = ?")
            .bind(&now_str)
            .bind(&card.id)
            .execute(&mut *tx)
            .await?;

        let event_id = id::new("evt");
        let particulars = json!({ "reason": "entropy_auto_postpone" }).to_string();
        sqlx::query(
            "INSERT INTO events (id, account_id, board_id, card_id, creator_id, action, particulars_json, created_at)
             VALUES (?, ?, ?, ?, NULL, 'card_auto_postponed', ?, ?)",
        )
        .bind(&event_id)
        .bind(&card.account_id)
        .bind(&card.board_id)
        .bind(&card.id)
        .bind(&particulars)
        .bind(&now_str)
        .execute(&mut *tx)
        .await?;

        ctx.webhooks
            .dispatch_in_tx(
                &mut tx,
                &card.board_id,
                "card_auto_postponed",
                &json!({ "card_id": card.id, "number": card.number, "title": card.title }),
            )
            .await?;
    }

    tx.commit().await?;
    Ok(())
}
