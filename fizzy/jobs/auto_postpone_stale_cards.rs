use serde_json::{json, Value};
use slabs::prelude::*;
use slabs::time::Duration;

use crate::discovered_slabs::_board_ui::{
    fetch_card_summary, render_card_preview, render_column_counts_oob, ColInfo,
};
use crate::discovered_slabs::_card_state::{
    apply, persist_transition_in_tx, CardCommand, CardRow, PersistContext,
};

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
    let stale: Vec<CardRow> = sqlx::query_as(
        "SELECT c.id, c.account_id, c.board_id, c.number, c.title, c.status, c.column_id,
                (cl.id IS NOT NULL) AS is_closed,
                (nn.id IS NOT NULL) AS is_not_now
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
    let mut postponed_cards: Vec<(String, String, String)> = Vec::new();
    for card in stale {
        let Ok(transition) = apply(
            card.snapshot(),
            CardCommand::AutoPostpone { is_stale: true },
        ) else {
            continue;
        };
        let persisted = persist_transition_in_tx(
            &ctx,
            &mut tx,
            transition,
            &PersistContext {
                card: &card,
                actor_id: None,
                target_column_id: None,
                target_column_name: None,
                now_str: &now_str,
            },
        )
        .await?;
        if persisted {
            postponed_cards.push((card.id, card.board_id, card.account_id));
        }
    }

    tx.commit().await?;

    for (card_id, board_id, account_id) in postponed_cards {
        let columns: Vec<ColInfo> = sqlx::query_as(
            "SELECT id, name, color FROM columns WHERE board_id = ? AND account_id = ? ORDER BY position ASC, created_at ASC",
        )
        .bind(&board_id)
        .bind(&account_id)
        .fetch_all(ctx.db.reader())
        .await?;
        let (summary, board_name, _) = fetch_card_summary(&ctx, &card_id).await?;
        let card_html = render_card_preview(
            &summary,
            &board_name,
            &columns,
            "fz-color-complete",
            false,
            false,
            false,
        );
        let counts_oob = render_column_counts_oob(&ctx, &board_id, &account_id, &columns).await?;
        let oob = maud! {
            (htmx::oob_delete(&format!("card-{card_id}")))
            (htmx::oob("col-not-now-cards", "afterbegin", card_html))
            (counts_oob)
        };
        ctx.realtime
            .scoped(&board_id)
            .publish_html("events", "board-oob", oob.into_string());
    }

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
        let mut rx = app.ctx.realtime.scoped(&board_id).subscribe("events");
        app.ctx
            .clock
            .advance(std::time::Duration::from_secs(35 * 86_400));
        app.run_job_now("auto_postpone_stale_cards", json!({}))
            .await;

        let sse_evt = rx
            .try_recv()
            .expect("auto-postpone should broadcast board-oob over SSE");
        assert_eq!(sse_evt.event, "board-oob");
        assert!(sse_evt
            .data
            .contains(r##"hx-swap-oob="afterbegin:#col-not-now-cards""##));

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
