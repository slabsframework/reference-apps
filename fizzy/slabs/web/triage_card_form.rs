use axum::extract::{Path, State};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use crate::discovered_slabs::_board_ui::{
    column_color_class, fetch_card_summary, render_card_preview, render_column_counts_oob, ColInfo,
};
use crate::discovered_slabs::_card_state::{
    apply, column_refs, load_accessible_card_in_tx, persist_transition_in_tx, CardCommand,
    PersistContext, TransitionError,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/web/cards/{card_id}/triage", handle)
        .name("web.triage_card_form")
        .summary("HTMX Transaction Script: move card to column and broadcast hx-swap-oob delete + afterbegin over SSE")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    #[serde(default)]
    pub column_id: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(card_id): Path<String>,
    SlabForm(input): SlabForm<Input>,
) -> SlabResult<Markup> {
    let session = ctx.auth.require_session(&jar).await?;
    let mut tx = ctx.db.begin().await?;

    let Some(card) = load_accessible_card_in_tx(&mut tx, &session.user_id, &card_id).await? else {
        return Err(SlabError::not_found("card not found"));
    };

    let target_col_id = {
        let trimmed = input.column_id.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    };

    let (belongs_to_board, col_name, col_color) = if let Some(col_id) = target_col_id {
        let col: Option<(String, String)> = sqlx::query_as(
            "SELECT name, color FROM columns WHERE id = ? AND board_id = ? AND account_id = ?",
        )
        .bind(col_id)
        .bind(&card.board_id)
        .bind(&card.account_id)
        .fetch_optional(&mut *tx)
        .await?;

        match col {
            Some((name, color)) => (true, Some(name), Some(color)),
            None => (false, None, None),
        }
    } else {
        (true, None, None)
    };

    let (current_col_ref, target_col_ref) = column_refs(card.column_id.as_deref(), target_col_id);
    let transition = apply(
        card.snapshot_with_column(current_col_ref),
        CardCommand::Triage {
            target: target_col_ref,
            belongs_to_board,
        },
    )
    .map_err(|err| match err {
        TransitionError::ForeignColumn => {
            SlabError::validation("column_id", "invalid column for board")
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
            actor_id: Some(&session.user_id),
            target_column_id: target_col_id,
            target_column_name: col_name.as_deref(),
            now_str: &now_str,
        },
    )
    .await?;

    let columns: Vec<ColInfo> = sqlx::query_as(
        "SELECT id, name, color FROM columns WHERE board_id = ? AND account_id = ? ORDER BY position ASC, created_at ASC",
    )
    .bind(&card.board_id)
    .bind(&card.account_id)
    .fetch_all(&mut *tx)
    .await?;

    tx.commit().await?;

    let (summary, board_name, _) = fetch_card_summary(&ctx, &card_id).await?;
    let (target_container, color_cls, in_maybe) = match (target_col_id, col_color.as_deref()) {
        (Some(cid), Some(hex)) => (format!("col-{cid}-cards"), column_color_class(hex), false),
        (Some(cid), None) => (format!("col-{cid}-cards"), "fz-color-default", false),
        (None, _) => ("col-triage-cards".to_string(), "fz-color-maybe", true),
    };
    let card_html = render_card_preview(
        &summary,
        &board_name,
        &columns,
        color_cls,
        in_maybe,
        false,
        false,
    );
    let counts_oob =
        render_column_counts_oob(&ctx, &card.board_id, &card.account_id, &columns).await?;

    let oob = maud! {
        (htmx::oob_delete(&format!("card-{card_id}")))
        (htmx::oob(&target_container, "afterbegin", card_html))
        (counts_oob)
    };

    if persisted {
        ctx.realtime.scoped(&card.board_id).publish_html(
            "events",
            "board-oob",
            oob.clone().into_string(),
        );
    }

    Ok(oob)
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn triages_card_via_htmx_form_and_validates_column_ownership() {
        let app = crate::test_app().await;

        assert_eq!(
            app.post_form("/web/cards/crd_x/triage", "column_id=col_x")
                .await
                .status,
            StatusCode::UNAUTHORIZED
        );

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "wtriage@example.com" }),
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
                &json!({ "email": "wtriage@example.com", "code": code, "name": "Triage" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let board_id = auth_res.json::<Value>()["default_board_id"]
            .as_str()
            .unwrap()
            .to_string();

        let boards: Value = app.get_with_cookie("/api/boards", &cookie).await.json();
        let col_id = boards["boards"][0]["columns"][0]["id"].as_str().unwrap();

        assert_eq!(
            app.post_form_with_cookie(
                "/web/cards/crd_missing/triage",
                &cookie,
                &format!("column_id={col_id}"),
            )
            .await
            .status,
            StatusCode::NOT_FOUND
        );

        let card: Value = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/cards"),
                &cookie,
                &json!({ "title": "Move via HTMX" }),
            )
            .await
            .json();
        let card_id = card["id"].as_str().unwrap();

        assert_eq!(
            app.post_form_with_cookie(
                &format!("/web/cards/{card_id}/triage"),
                &cookie,
                "column_id=col_foreign",
            )
            .await
            .status,
            StatusCode::UNPROCESSABLE_ENTITY
        );

        let mut rx = app.ctx.realtime.scoped(&board_id).subscribe("events");
        let res = app
            .post_form_with_cookie(
                &format!("/web/cards/{card_id}/triage"),
                &cookie,
                &format!("column_id={col_id}"),
            )
            .await;
        assert_eq!(res.status, StatusCode::OK);
        let html = res.text();
        assert!(html.contains("hx-swap-oob=\"delete\""));
        assert!(html.contains(&format!(
            r##"hx-swap-oob="afterbegin:#col-{col_id}-cards""##
        )));
        assert!(html.contains("Move via HTMX"));
        assert_eq!(rx.try_recv().unwrap().event, "board-oob");

        let (stored_col,): (Option<String>,) =
            sqlx::query_as("SELECT column_id FROM cards WHERE id = ?")
                .bind(card_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(stored_col.as_deref(), Some(col_id));

        // Submitting empty column_id sends the card back to Maybe? (#col-triage-cards)
        let back = app
            .post_form_with_cookie(
                &format!("/web/cards/{card_id}/triage"),
                &cookie,
                "column_id=",
            )
            .await;
        assert_eq!(back.status, StatusCode::OK);
        let back_html = back.text();
        assert!(back_html.contains(r##"hx-swap-oob="afterbegin:#col-triage-cards""##));
        assert!(back_html.contains(r#"id="col-triage-count" hx-swap-oob="innerHTML">1<"#));
        let (cleared_col,): (Option<String>,) =
            sqlx::query_as("SELECT column_id FROM cards WHERE id = ?")
                .bind(card_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert!(cleared_col.is_none());
    }
}
