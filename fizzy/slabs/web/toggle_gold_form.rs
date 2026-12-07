use axum::extract::{Path, State};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_board_ui::{
    column_color_class, fetch_card_summary, render_card_preview, ColInfo,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/web/cards/{card_id}/goldness", handle)
        .name("web.toggle_gold_form")
        .summary("HTMX Transaction Script: toggle golden star and broadcast hx-swap-oob outerHTML over SSE")
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(card_id): Path<String>,
) -> SlabResult<Markup> {
    let session = ctx.auth.require_session(&jar).await?;
    let mut tx = ctx.db.begin().await?;

    let card: Option<(String, String)> = sqlx::query_as(
        "SELECT c.account_id, c.board_id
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

    let Some((account_id, board_id)) = card else {
        return Err(SlabError::not_found("card not found"));
    };

    let existing: Option<(String,)> =
        sqlx::query_as("SELECT id FROM card_goldnesses WHERE card_id = ? AND account_id = ?")
            .bind(&card_id)
            .bind(&account_id)
            .fetch_optional(&mut *tx)
            .await?;

    if let Some((gid,)) = existing {
        sqlx::query("DELETE FROM card_goldnesses WHERE id = ? AND account_id = ?")
            .bind(&gid)
            .bind(&account_id)
            .execute(&mut *tx)
            .await?;
    } else {
        sqlx::query(
            "INSERT INTO card_goldnesses (id, account_id, card_id, user_id) VALUES (?, ?, ?, ?)",
        )
        .bind(id::new("gld"))
        .bind(&account_id)
        .bind(&card_id)
        .bind(&session.user_id)
        .execute(&mut *tx)
        .await?;
    }

    let columns: Vec<ColInfo> = sqlx::query_as(
        "SELECT id, name, color FROM columns WHERE board_id = ? AND account_id = ? ORDER BY position ASC, created_at ASC",
    )
    .bind(&board_id)
    .bind(&account_id)
    .fetch_all(&mut *tx)
    .await?;

    tx.commit().await?;

    let (summary, board_name, col_color) = fetch_card_summary(&ctx, &card_id).await?;
    let in_maybe = summary.column_id.is_none() && !summary.is_closed && !summary.is_postponed;
    let color_cls = col_color
        .as_deref()
        .map_or("fz-color-maybe", column_color_class);

    let oob = render_card_preview(
        &summary,
        &board_name,
        &columns,
        color_cls,
        in_maybe,
        false,
        true,
    );

    ctx.realtime
        .scoped(&board_id)
        .publish_html("events", "board-oob", oob.clone().into_string());
    Ok(oob)
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn toggles_goldness_via_htmx_form_and_broadcasts_oob_outer_html() {
        let app = crate::test_app().await;

        assert_eq!(
            app.post_form("/web/cards/crd_x/goldness", "").await.status,
            StatusCode::UNAUTHORIZED
        );

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "wgold@example.com" }),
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
                &json!({ "email": "wgold@example.com", "code": code, "name": "Gold" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let board_id = auth_res.json::<Value>()["default_board_id"]
            .as_str()
            .unwrap()
            .to_string();

        assert_eq!(
            app.post_form_with_cookie("/web/cards/crd_missing/goldness", &cookie, "")
                .await
                .status,
            StatusCode::NOT_FOUND
        );

        let card: Value = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/cards"),
                &cookie,
                &json!({ "title": "Starred item" }),
            )
            .await
            .json();
        let card_id = card["id"].as_str().unwrap();

        let mut rx = app.ctx.realtime.scoped(&board_id).subscribe("events");
        let on = app
            .post_form_with_cookie(&format!("/web/cards/{card_id}/goldness"), &cookie, "")
            .await;
        assert_eq!(on.status, StatusCode::OK);
        let on_html = on.text();
        assert!(on_html.contains("hx-swap-oob=\"outerHTML\""));
        assert!(on_html.contains("border-yellow-500/70"));
        assert_eq!(rx.try_recv().unwrap().event, "board-oob");

        let off = app
            .post_form_with_cookie(&format!("/web/cards/{card_id}/goldness"), &cookie, "")
            .await;
        assert_eq!(off.status, StatusCode::OK);
        assert!(!off.text().contains("border-yellow-500/70"));
    }
}
