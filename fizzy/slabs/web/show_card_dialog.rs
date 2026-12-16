use axum::extract::{Path, State};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_board_ui::render_card_dialog;

pub fn slab() -> SlabDef {
    SlabDef::get("/web/cards/{card_id}", handle)
        .name("web.show_card_dialog")
        .summary(
            "Render a card's details, steps, and comments inside Fizzy's native <dialog> modal",
        )
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(card_id): Path<String>,
) -> SlabResult<Markup> {
    let session = ctx.auth.require_session(&jar).await?;

    let allowed: Option<(i64,)> = sqlx::query_as(
        "SELECT 1
         FROM cards c
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE c.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&session.user_id)
    .bind(&card_id)
    .fetch_optional(ctx.db.reader())
    .await?;

    if allowed.is_none() {
        return Err(SlabError::not_found("card not found"));
    }

    render_card_dialog(&ctx, &card_id).await
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn renders_card_dialog_html_and_enforces_auth_and_missing_guards() {
        let app = crate::test_app().await;

        assert_eq!(
            app.get("/web/cards/crd_x").await.status,
            StatusCode::UNAUTHORIZED
        );

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "dialog@example.com" }),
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
                &json!({ "email": "dialog@example.com", "code": code, "name": "Dialog" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let board_id = auth_res.json::<Value>()["default_board_id"]
            .as_str()
            .unwrap()
            .to_string();

        assert_eq!(
            app.get_with_cookie("/web/cards/crd_missing", &cookie)
                .await
                .status,
            StatusCode::NOT_FOUND
        );

        let card: Value = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/cards"),
                &cookie,
                &json!({ "title": "Modal Card", "description": "Inspect steps and notes" }),
            )
            .await
            .json();
        let card_id = card["id"].as_str().unwrap();

        app.post_json_with_cookie(
            &format!("/api/cards/{card_id}/steps"),
            &cookie,
            &json!({ "content": "Check modal rendering" }),
        )
        .await;
        app.post_json_with_cookie(
            &format!("/api/cards/{card_id}/comments"),
            &cookie,
            &json!({ "body": "Visible dialog comment" }),
        )
        .await;

        let res = app
            .get_with_cookie(&format!("/web/cards/{card_id}"), &cookie)
            .await;
        assert_eq!(res.status, StatusCode::OK);
        let html = res.text();
        assert!(html.contains("Modal Card"));
        assert!(html.contains("Inspect steps and notes"));
        assert!(html.contains("Check modal rendering"));
        assert!(html.contains("Visible dialog comment"));
        assert!(html.contains(r#"data-close-dialog="card-dialog""#));
        assert!(html.contains(r#"id="comment-form-error""#));
        assert!(html.contains("Maybe?"));

        // Closed card dialog hides stage selector pills so users must reopen first
        app.post_empty_with_cookie(&format!("/api/cards/{card_id}/closure"), &cookie)
            .await;
        let closed_dialog = app
            .get_with_cookie(&format!("/web/cards/{card_id}"), &cookie)
            .await;
        assert_eq!(closed_dialog.status, StatusCode::OK);
        let closed_html = closed_dialog.text();
        assert!(closed_html.contains("Reopen Card"));
        assert!(!closed_html.contains("fz-card-stages"));
    }
}
