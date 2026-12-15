use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

use crate::discovered_slabs::_card_state::{
    apply, column_refs, load_accessible_card_in_tx, persist_transition_in_tx, CardCommand,
    PersistContext, TransitionError,
};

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
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;
    let mut tx = ctx.db.begin().await?;

    let Some(card) = load_accessible_card_in_tx(&mut tx, &principal.user_id, &card_id).await?
    else {
        return Err(SlabError::not_found("card not found or no access"));
    };

    let (belongs_to_board, col_name, action) = if let Some(col_id) = &input.column_id {
        let col: Option<(String,)> = sqlx::query_as(
            "SELECT name FROM columns WHERE id = ? AND board_id = ? AND account_id = ?",
        )
        .bind(col_id)
        .bind(&card.board_id)
        .bind(&card.account_id)
        .fetch_optional(&mut *tx)
        .await?;
        match col {
            Some((name,)) => (true, Some(name), "card_triaged"),
            None => (false, None, "card_triaged"),
        }
    } else {
        (true, None, "card_sent_back_to_triage")
    };

    let (current_col_ref, target_col_ref) =
        column_refs(card.column_id.as_deref(), input.column_id.as_deref());
    let transition = apply(
        card.snapshot_with_column(current_col_ref),
        CardCommand::Triage {
            target: target_col_ref,
            belongs_to_board,
        },
    )
    .map_err(|err| match err {
        TransitionError::ForeignColumn => {
            SlabError::validation("column_id", "column must belong to the card's board")
        }
        TransitionError::NotEligibleForAutoPostpone => {
            SlabError::conflict("cannot triage card in current state")
        }
    })?;

    let now_str = ctx.clock.now_rfc3339();
    let persisted = persist_transition_in_tx(
        &ctx,
        &mut tx,
        transition,
        &PersistContext {
            card: &card,
            actor_id: Some(&principal.user_id),
            target_column_id: input.column_id.as_deref(),
            target_column_name: col_name.as_deref(),
            now_str: &now_str,
        },
    )
    .await?;

    tx.commit().await?;

    let output = Output {
        card_id,
        column_id: input.column_id,
        action: action.to_string(),
    };
    if persisted {
        ctx.scoped(&card.board_id)
            .realtime
            .publish_json("events", "card.triaged", &output);
    }

    Ok((StatusCode::OK, Json(output)))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn triages_into_column_and_back_with_column_ownership_guard() {
        let app = crate::test_app().await;

        assert_eq!(
            app.post_json("/api/cards/crd_x/triage", &json!({ "column_id": null }))
                .await
                .status,
            StatusCode::UNAUTHORIZED
        );

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "triage@example.com" }),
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
                &json!({ "email": "triage@example.com", "code": code, "name": "Triage" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let board_id = auth_res.json::<Value>()["default_board_id"]
            .as_str()
            .unwrap()
            .to_string();

        let boards: Value = app.get_with_cookie("/api/boards", &cookie).await.json();
        let col_id = boards["boards"][0]["columns"][0]["id"].as_str().unwrap();

        let card: Value = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/cards"),
                &cookie,
                &json!({ "title": "Triage target" }),
            )
            .await
            .json();
        let card_id = card["id"].as_str().unwrap();

        let bad_col = app
            .post_json_with_cookie(
                &format!("/api/cards/{card_id}/triage"),
                &cookie,
                &json!({ "column_id": "col_foreign" }),
            )
            .await;
        assert_eq!(bad_col.status, StatusCode::UNPROCESSABLE_ENTITY);

        let moved = app
            .post_json_with_cookie(
                &format!("/api/cards/{card_id}/triage"),
                &cookie,
                &json!({ "column_id": col_id }),
            )
            .await;
        assert_eq!(moved.status, StatusCode::OK);
        let moved_body: Value = moved.json();
        assert_eq!(moved_body["action"], "card_triaged");
        assert_eq!(moved_body["column_id"], col_id);

        // Repeat triage into the same column is idempotent and emits no duplicate events/comments
        let repeat_move = app
            .post_json_with_cookie(
                &format!("/api/cards/{card_id}/triage"),
                &cookie,
                &json!({ "column_id": col_id }),
            )
            .await;
        assert_eq!(repeat_move.status, StatusCode::OK);
        let (triaged_events,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM events WHERE card_id = ? AND action = 'card_triaged'",
        )
        .bind(card_id)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(triaged_events, 1);

        let sent_back = app
            .post_json_with_cookie(
                &format!("/api/cards/{card_id}/triage"),
                &cookie,
                &json!({ "column_id": null }),
            )
            .await;
        assert_eq!(sent_back.status, StatusCode::OK);
        let back_body: Value = sent_back.json();
        assert_eq!(back_body["action"], "card_sent_back_to_triage");
        assert!(back_body["column_id"].is_null());
    }
}
