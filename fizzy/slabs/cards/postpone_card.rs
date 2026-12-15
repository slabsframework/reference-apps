use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use slabs::prelude::*;

use crate::discovered_slabs::_card_state::{
    apply, load_accessible_card_in_tx, persist_transition_in_tx, CardCommand, PersistContext,
};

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

    let Some(card) = load_accessible_card_in_tx(&mut tx, &principal.user_id, &card_id).await?
    else {
        return Err(SlabError::not_found("card not found or no access"));
    };

    let transition = apply(card.snapshot(), CardCommand::Postpone)
        .map_err(|_| SlabError::conflict("cannot postpone card in current state"))?;
    let now_str = ctx.clock.now_rfc3339();
    let persisted = persist_transition_in_tx(
        &ctx,
        &mut tx,
        transition,
        &PersistContext {
            card: &card,
            actor_id: Some(&principal.user_id),
            target_column_id: None,
            target_column_name: None,
            now_str: &now_str,
        },
    )
    .await?;

    tx.commit().await?;

    let output = Output {
        card_id,
        not_now: true,
    };
    if persisted {
        ctx.scoped(&card.board_id)
            .realtime
            .publish_json("events", "card.postponed", &output);
    }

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
