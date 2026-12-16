use axum::extract::{Path, State};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_board_ui::{
    fetch_card_summary, render_card_preview, render_column_counts_oob, ColInfo,
};
use crate::discovered_slabs::_card_state::{
    apply, load_accessible_card_in_tx, persist_transition_in_tx, CardCommand, PersistContext,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/web/cards/{card_id}/not-now", handle)
        .name("web.postpone_card_form")
        .summary(
            "HTMX Transaction Script: move card to Not Now and broadcast hx-swap-oob move over SSE",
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

    let transition = apply(card.snapshot(), CardCommand::Postpone)
        .map_err(|_| SlabError::conflict("cannot postpone card in current state"))?;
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

    let columns: Vec<ColInfo> = sqlx::query_as(
        "SELECT id, name, color FROM columns WHERE board_id = ? AND account_id = ? ORDER BY position ASC, created_at ASC",
    )
    .bind(&card.board_id)
    .bind(&card.account_id)
    .fetch_all(&mut *tx)
    .await?;

    tx.commit().await?;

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
    let counts_oob =
        render_column_counts_oob(&ctx, &card.board_id, &card.account_id, &columns).await?;

    let oob = maud! {
        (htmx::oob_delete(&format!("card-{card_id}")))
        (htmx::oob("col-not-now-cards", "afterbegin", card_html))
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
    async fn postpones_card_via_htmx_form_and_broadcasts_oob_delete() {
        let app = crate::test_app().await;

        assert_eq!(
            app.post_form("/web/cards/crd_x/not-now", "").await.status,
            StatusCode::UNAUTHORIZED
        );

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "wpostpone@example.com" }),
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
                &json!({ "email": "wpostpone@example.com", "code": code, "name": "Postpone" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let board_id = auth_res.json::<Value>()["default_board_id"]
            .as_str()
            .unwrap()
            .to_string();

        assert_eq!(
            app.post_form_with_cookie("/web/cards/crd_missing/not-now", &cookie, "")
                .await
                .status,
            StatusCode::NOT_FOUND
        );

        let card: Value = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/cards"),
                &cookie,
                &json!({ "title": "Postpone via form" }),
            )
            .await
            .json();
        let card_id = card["id"].as_str().unwrap();

        let mut rx = app.ctx.realtime.scoped(&board_id).subscribe("events");
        let res = app
            .post_form_with_cookie(&format!("/web/cards/{card_id}/not-now"), &cookie, "")
            .await;
        assert_eq!(res.status, StatusCode::OK);
        let html = res.text();
        assert!(html.contains(&format!("id=\"card-{card_id}\"")));
        assert!(html.contains("hx-swap-oob=\"delete\""));
        assert!(html.contains(r##"hx-swap-oob="afterbegin:#col-not-now-cards""##));
        assert!(html.contains(r#"id="col-not-now-count" hx-swap-oob="innerHTML">1<"#));
        assert_eq!(rx.try_recv().unwrap().event, "board-oob");

        let (nn_count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM card_not_nows WHERE card_id = ?")
                .bind(card_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(nn_count, 1);

        // Closing then postponing via form must clear closures so the card is never in both tables
        assert_eq!(
            app.post_form_with_cookie(&format!("/web/cards/{card_id}/closure"), &cookie, "")
                .await
                .status,
            StatusCode::OK
        );
        assert_eq!(
            app.post_form_with_cookie(&format!("/web/cards/{card_id}/not-now"), &cookie, "")
                .await
                .status,
            StatusCode::OK
        );
        let (closed_after,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM closures WHERE card_id = ?")
                .bind(card_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(closed_after, 0);
    }
}
