use axum::extract::{Path, State};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_board_ui::render_card_dialog;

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
    let existing: Option<(String, bool)> = sqlx::query_as(
        "SELECT s.account_id, s.completed FROM steps s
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

    let Some((account_id, completed)) = existing else {
        return Err(SlabError::not_found("step not found"));
    };

    sqlx::query("UPDATE steps SET completed = ? WHERE id = ? AND account_id = ?")
        .bind(!completed)
        .bind(&step_id)
        .bind(&account_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    render_card_dialog(&ctx, &card_id).await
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
