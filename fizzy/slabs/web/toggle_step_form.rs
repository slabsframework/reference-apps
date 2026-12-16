use axum::extract::{Path, State};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_board_ui::{
    column_color_class, fetch_card_summary, render_card_dialog, render_card_preview, ColInfo,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/web/cards/{card_id}/steps/{step_id}/toggle", handle)
        .name("web.toggle_step_form")
        .summary("HTMX modal Transaction Script: toggle checklist step and morph-refresh the Card Detail <dialog>")
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path((card_id, step_id)): Path<(String, String)>,
) -> SlabResult<Markup> {
    let session = ctx.auth.require_session(&jar).await?;

    let mut tx = ctx.db.begin().await?;
    let existing: Option<(String, String, bool)> = sqlx::query_as(
        "SELECT s.account_id, c.board_id, s.completed FROM steps s
         JOIN cards c ON c.id = s.card_id
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE s.id = ? AND s.card_id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&session.user_id)
    .bind(&step_id)
    .bind(&card_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((account_id, board_id, completed)) = existing else {
        return Err(SlabError::not_found("step not found"));
    };

    let now_str = ctx.clock.now_rfc3339();
    sqlx::query("UPDATE steps SET completed = ? WHERE id = ? AND account_id = ?")
        .bind(!completed)
        .bind(&step_id)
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
    let card_oob = render_card_preview(
        &summary,
        &board_name,
        &columns,
        color_cls,
        in_maybe,
        false,
        true,
    );
    ctx.realtime.scoped(&board_id).publish_html(
        "events",
        "board-oob",
        card_oob.clone().into_string(),
    );

    let dialog = render_card_dialog(&ctx, &card_id).await?;
    Ok(maud! {
        (dialog)
        (card_oob)
    })
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn toggles_step_via_htmx_form_and_re_renders_dialog() {
        let app = crate::test_app().await;

        assert_eq!(
            app.post_form("/web/cards/crd_x/steps/stp_x/toggle", "")
                .await
                .status,
            StatusCode::UNAUTHORIZED
        );

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "wstep@example.com" }),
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
                &json!({ "email": "wstep@example.com", "code": code, "name": "Step" }),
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
                &json!({ "title": "Dialog Steps" }),
            )
            .await
            .json();
        let card_id = card["id"].as_str().unwrap();

        let step: Value = app
            .post_json_with_cookie(
                &format!("/api/cards/{card_id}/steps"),
                &cookie,
                &json!({ "content": "Toggle me" }),
            )
            .await
            .json();
        let step_id = step["id"].as_str().unwrap();

        assert_eq!(
            app.post_form_with_cookie(
                &format!("/web/cards/{card_id}/steps/stp_missing/toggle"),
                &cookie,
                "",
            )
            .await
            .status,
            StatusCode::NOT_FOUND
        );

        let mut rx = app.ctx.realtime.scoped(&board_id).subscribe("events");
        let done = app
            .post_form_with_cookie(
                &format!("/web/cards/{card_id}/steps/{step_id}/toggle"),
                &cookie,
                "",
            )
            .await;
        assert_eq!(done.status, StatusCode::OK);
        let done_html = done.text();
        assert!(done_html.contains("✅"));
        assert!(done_html.contains("line-through"));
        assert!(done_html.contains("hx-swap-oob=\"outerHTML\""));
        assert_eq!(rx.try_recv().unwrap().event, "board-oob");

        let undone = app
            .post_form_with_cookie(
                &format!("/web/cards/{card_id}/steps/{step_id}/toggle"),
                &cookie,
                "",
            )
            .await;
        assert_eq!(undone.status, StatusCode::OK);
        assert!(undone.text().contains("⬜"));
    }
}
