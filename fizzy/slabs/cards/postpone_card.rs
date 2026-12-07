use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/cards/{card_id}/not-now", handle)
        .name("cards.postpone_card")
        .summary("Move an active card to Not Now, replacing Fizzy Card::Postponable")
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub card_id: String,
    pub not_now: bool,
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

    let now_str = ctx.clock.now_rfc3339();
    sqlx::query("DELETE FROM closures WHERE card_id = ? AND account_id = ?")
        .bind(&card_id)
        .bind(&account_id)
        .execute(&mut *tx)
        .await?;

    let inserted = sqlx::query(
        "INSERT OR IGNORE INTO card_not_nows (id, account_id, card_id, user_id, created_at)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(id::new("nnw"))
    .bind(&account_id)
    .bind(&card_id)
    .bind(&principal.user_id)
    .bind(&now_str)
    .execute(&mut *tx)
    .await?
    .rows_affected();

    let board_scope = ctx.scoped(&board_id);
    if inserted > 0 {
        sqlx::query(
            "UPDATE cards SET column_id = NULL, last_active_at = ?, updated_at = ? WHERE id = ? AND account_id = ?",
        )
        .bind(&now_str)
        .bind(&now_str)
        .bind(&card_id)
        .bind(&account_id)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "INSERT INTO events (id, account_id, board_id, card_id, creator_id, action, particulars_json, created_at)
             VALUES (?, ?, ?, ?, ?, 'card_postponed', '{}', ?)",
        )
        .bind(id::new("evt"))
        .bind(&account_id)
        .bind(&board_id)
        .bind(&card_id)
        .bind(&principal.user_id)
        .bind(&now_str)
        .execute(&mut *tx)
        .await?;

        board_scope
            .webhooks
            .dispatch_in_tx(
                &mut tx,
                "card_postponed",
                &json!({ "card_id": card_id, "number": number, "title": title }),
            )
            .await?;
    }

    tx.commit().await?;

    let output = Output {
        card_id,
        not_now: true,
    };
    board_scope
        .realtime
        .publish_json("events", "card.postponed", &output);

    Ok((StatusCode::OK, Json(output)))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn postpones_card_clears_column_and_closure_and_checks_guards() {
        let app = crate::test_app().await;

        assert_eq!(
            app.post_json("/api/cards/crd_x/not-now", &json!({}))
                .await
                .status,
            StatusCode::UNAUTHORIZED
        );

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "postpone@example.com" }),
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
                &json!({ "email": "postpone@example.com", "code": code, "name": "Postpone" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let board_id = auth_res.json::<Value>()["default_board_id"]
            .as_str()
            .unwrap()
            .to_string();

        assert_eq!(
            app.post_empty_with_cookie("/api/cards/crd_missing/not-now", &cookie)
                .await
                .status,
            StatusCode::NOT_FOUND
        );

        let boards: Value = app.get_with_cookie("/api/boards", &cookie).await.json();
        let col_id = boards["boards"][0]["columns"][0]["id"].as_str().unwrap();

        let card: Value = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/cards"),
                &cookie,
                &json!({ "title": "Defer me", "column_id": col_id }),
            )
            .await
            .json();
        let card_id = card["id"].as_str().unwrap();

        let res = app
            .post_empty_with_cookie(&format!("/api/cards/{card_id}/not-now"), &cookie)
            .await;
        assert_eq!(res.status, StatusCode::OK);
        assert_eq!(res.json::<Value>()["not_now"], true);

        let detail: Value = app
            .get_with_cookie(&format!("/api/cards/{card_id}"), &cookie)
            .await
            .json();
        assert_eq!(detail["is_not_now"], true);
        assert!(detail["column_id"].is_null());

        // Repeat postpone is idempotent and does not duplicate card_postponed events
        let repeat = app
            .post_empty_with_cookie(&format!("/api/cards/{card_id}/not-now"), &cookie)
            .await;
        assert_eq!(repeat.status, StatusCode::OK);
        let (postponed_events,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM events WHERE card_id = ? AND action = 'card_postponed'",
        )
        .bind(card_id)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(postponed_events, 1);
    }
}
