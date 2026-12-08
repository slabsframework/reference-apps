use serde_json::{json, Value};
use slabs::prelude::*;
use slabs::time::Duration;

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
    .skip_if_running()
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
    let now = ctx.clock.now();
    // Optional fallback for tests or manual dry-runs that pass `simulate_days_elapsed`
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
    .bind(format_rfc3339(effective_now))
    .fetch_all(&mut *tx)
    .await?;

    let now_str = format_rfc3339(now);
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
            .scoped(&card.board_id)
            .dispatch_in_tx(
                &mut tx,
                "card_auto_postponed",
                &json!({ "card_id": card.id, "number": card.number, "title": card.title }),
            )
            .await?;
    }

    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    #[test]
    fn schedule_skips_an_hour_while_a_sweep_is_queued_or_running() {
        assert!(super::schedule().skip_if_running);
    }

    #[tokio::test]
    async fn auto_postpones_stale_cards_when_clock_advances_past_entropy_window() {
        let app = crate::test_app().await;

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "entropy@example.com" }),
        )
        .await;
        let code = app.sent_emails().await[0]
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let auth_res = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({ "email": "entropy@example.com", "code": code, "name": "Entropy" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let board_id = auth_res.json::<Value>()["default_board_id"]
            .as_str()
            .unwrap()
            .to_string();

        let card: Value = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/cards"),
                &cookie,
                &json!({ "title": "Quiet card" }),
            )
            .await
            .json();
        let card_id = card["id"].as_str().unwrap();

        // Still fresh: running sweep immediately should not postpone the card
        app.run_job_now("auto_postpone_stale_cards", json!({}))
            .await;
        let (nn_before,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM card_not_nows WHERE card_id = ?")
                .bind(card_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(nn_before, 0);

        // Advance injectable clock by 35 days past the 30-day default entropy window
        app.ctx
            .clock
            .advance(std::time::Duration::from_secs(35 * 86_400));
        app.run_job_now("auto_postpone_stale_cards", json!({}))
            .await;

        let (nn_after,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM card_not_nows WHERE card_id = ?")
                .bind(card_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(nn_after, 1);

        let (evt_count,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM events WHERE card_id = ? AND action = 'card_auto_postponed'",
        )
        .bind(card_id)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(evt_count, 1);
    }
}
