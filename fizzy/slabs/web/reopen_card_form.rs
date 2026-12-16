use axum::extract::{Path, State};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_board_ui::{
    column_color_class, fetch_card_summary, render_card_dialog, render_card_preview,
    render_column_counts_oob, ColInfo,
};
use crate::discovered_slabs::_card_state::{
    apply, load_accessible_card_in_tx, persist_transition_in_tx, CardCommand, PersistContext,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/web/cards/{card_id}/reopen", handle)
        .name("web.reopen_card_form")
        .summary(
            "HTMX Transaction Script: reopen a closed or postponed card and refresh the dialog + board",
        )
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(card_id): Path<String>,
) -> SlabResult<Markup> {
    let session = ctx.auth.require_session(&jar).await?;
    let mut tx = ctx.db.begin().await?;

    let Some(card) = load_accessible_card_in_tx(&mut tx, &session.user_id, &card_id).await? else {
        return Err(SlabError::not_found("card not found"));
    };

    let transition = apply(card.snapshot(), CardCommand::Reopen)
        .map_err(|_| SlabError::conflict("cannot reopen card in current state"))?;
    let now_str = ctx.clock.now_rfc3339();
    let persisted = persist_transition_in_tx(
        &ctx,
        &mut tx,
        transition,
        &PersistContext {
            card: &card,
            actor_id: Some(&session.user_id),
            target_column_id: None,
            target_column_name: None,
            now_str: &now_str,
        },
    )
    .await?;
    tx.commit().await?;

    let columns: Vec<ColInfo> = sqlx::query_as(
        "SELECT id, name, color FROM columns WHERE board_id = ? AND account_id = ? ORDER BY position ASC, created_at ASC",
    )
    .bind(&card.board_id)
    .bind(&card.account_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let (summary, board_name, col_color) = fetch_card_summary(&ctx, &card_id).await?;
    let (target_col, color_cls, in_maybe) = match (&card.column_id, col_color.as_deref()) {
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
        (htmx::oob(&target_col, "afterbegin", card_html))
        (counts_oob)
    };
    if persisted {
        ctx.realtime.scoped(&card.board_id).publish_html(
            "events",
            "board-oob",
            oob.clone().into_string(),
        );
    }

    let dialog = render_card_dialog(&ctx, &card_id).await?;
    Ok(maud! {
        (dialog)
        (oob)
    })
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn reopens_closed_card_via_htmx_form_and_broadcasts_oob() {
        let app = crate::test_app().await;

        assert_eq!(
            app.post_form("/web/cards/crd_x/reopen", "").await.status,
            StatusCode::UNAUTHORIZED
        );

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "wreopen@example.com" }),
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
                &json!({ "email": "wreopen@example.com", "code": code, "name": "Reopen" }),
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
                &json!({ "title": "Bring back to Maybe" }),
            )
            .await
            .json();
        let card_id = card["id"].as_str().unwrap();

        app.post_form_with_cookie(&format!("/web/cards/{card_id}/closure"), &cookie, "")
            .await;

        let mut rx = app.ctx.realtime.scoped(&board_id).subscribe("events");
        let res = app
            .post_form_with_cookie(&format!("/web/cards/{card_id}/reopen"), &cookie, "")
            .await;
        assert_eq!(res.status, StatusCode::OK);
        let html = res.text();
        assert!(html.contains("Bring back to Maybe"));
        assert!(html.contains(r##"hx-swap-oob="afterbegin:#col-triage-cards""##));
        assert_eq!(rx.try_recv().unwrap().event, "board-oob");

        let (closed_count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM closures WHERE card_id = ?")
                .bind(card_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(closed_count, 0);
    }
}
