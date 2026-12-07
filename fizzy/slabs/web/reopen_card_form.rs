use axum::extract::{Path, State};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_board_ui::{
    column_color_class, fetch_card_summary, render_card_dialog, render_card_preview, ColInfo,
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

    let card: Option<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT c.account_id, c.board_id, c.column_id
         FROM cards c
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE c.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&session.user_id)
    .bind(&card_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((account_id, board_id, column_id)) = card else {
        return Err(SlabError::not_found("card not found"));
    };

    let now_str = ctx.clock.now_rfc3339();
    sqlx::query("DELETE FROM closures WHERE card_id = ? AND account_id = ?")
        .bind(&card_id)
        .bind(&account_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM card_not_nows WHERE card_id = ? AND account_id = ?")
        .bind(&card_id)
        .bind(&account_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE cards SET last_active_at = ?, updated_at = ? WHERE id = ? AND account_id = ?",
    )
    .bind(&now_str)
    .bind(&now_str)
    .bind(&card_id)
    .bind(&account_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO events (id, account_id, board_id, card_id, creator_id, action, particulars_json, created_at)
         VALUES (?, ?, ?, ?, ?, 'card_reopened', '{}', ?)",
    )
    .bind(id::new("evt"))
    .bind(&account_id)
    .bind(&board_id)
    .bind(&card_id)
    .bind(&session.user_id)
    .bind(&now_str)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let columns: Vec<ColInfo> = sqlx::query_as(
        "SELECT id, name, color FROM columns WHERE board_id = ? AND account_id = ? ORDER BY position ASC, created_at ASC",
    )
    .bind(&board_id)
    .bind(&account_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let (summary, board_name, col_color) = fetch_card_summary(&ctx, &card_id).await?;
    let (target_col, color_cls, in_maybe) = match (&column_id, col_color.as_deref()) {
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
    let oob = maud! {
        (htmx::oob_delete(&format!("card-{card_id}")))
        (htmx::oob(&target_col, "afterbegin", card_html))
    };
    ctx.realtime
        .scoped(&board_id)
        .publish_html("events", "board-oob", oob.clone().into_string());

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
