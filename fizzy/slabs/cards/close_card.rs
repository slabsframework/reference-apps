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

    let Some(card) = load_accessible_card_in_tx(&mut tx, &principal.user_id, &card_id).await?
    else {
        return Err(SlabError::not_found("card not found or no access"));
    };

    let transition = apply(card.snapshot(), CardCommand::Close)
        .map_err(|_| SlabError::conflict("cannot close card in current state"))?;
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
        closed: true,
    };
    if persisted {
        ctx.scoped(&card.board_id)
            .realtime
            .publish_json("events", "card.closed", &output);
    }

    Ok((StatusCode::OK, Json(output)))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn closes_card_clears_not_now_and_rejects_unauthorized_or_missing() {
        let app = crate::test_app().await;

        assert_eq!(
            app.post_json("/api/cards/crd_missing/closure", &json!({}))
                .await
                .status,
            StatusCode::UNAUTHORIZED
        );

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "close@example.com" }),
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
                &json!({ "email": "close@example.com", "code": code, "name": "Close" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let board_id = auth_res.json::<Value>()["default_board_id"]
            .as_str()
            .unwrap()
            .to_string();

        assert_eq!(
            app.post_empty_with_cookie("/api/cards/crd_missing/closure", &cookie)
                .await
                .status,
            StatusCode::NOT_FOUND
        );

        let card: Value = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/cards"),
                &cookie,
                &json!({ "title": "Close me" }),
            )
            .await
            .json();
        let card_id = card["id"].as_str().unwrap();

        app.post_empty_with_cookie(&format!("/api/cards/{card_id}/not-now"), &cookie)
            .await;

        let closed = app
            .post_empty_with_cookie(&format!("/api/cards/{card_id}/closure"), &cookie)
            .await;
        assert_eq!(closed.status, StatusCode::OK);
        assert_eq!(closed.json::<Value>()["closed"], true);

        let detail: Value = app
            .get_with_cookie(&format!("/api/cards/{card_id}"), &cookie)
            .await
            .json();
        assert_eq!(detail["is_closed"], true);
        assert_eq!(detail["is_not_now"], false);

        // Repeat closure is idempotent and does not duplicate card_closed events
        assert_eq!(
            app.post_empty_with_cookie(&format!("/api/cards/{card_id}/closure"), &cookie)
                .await
                .status,
            StatusCode::OK
        );
        let (closed_events,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM events WHERE card_id = ? AND action = 'card_closed'",
        )
        .bind(card_id)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(closed_events, 1);
    }
}
