use axum::{
    extract::{Path, State},
    http::HeaderMap,
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use crate::discovered_slabs::_board_ui::render_card_dialog;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/cards/{card_id}/comments", handle)
        .name("web.create_comment_form")
        .summary(
            "HTMX modal Transaction Script: add comment and morph-refresh the Card Detail <dialog>",
        )
}

#[derive(Debug, Deserialize)]
pub struct Input {
    #[serde(default)]
    pub body: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(card_id): Path<String>,
    SlabForm(input): SlabForm<Input>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    let body = input.body.trim();

    let mut tx = ctx.db.begin().await?;
    let card: Option<(String,)> = sqlx::query_as(
        "SELECT c.account_id FROM cards c
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE c.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&session.user_id)
    .bind(&card_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((account_id,)) = card else {
        return Err(SlabError::not_found("card not found"));
    };

    let mut v = Validate::new();
    v.required("body", body).max_len("body", body, 10_000);
    if !v.is_empty() {
        drop(tx);
        let partial = maud! {
            div class="text-xs font-semibold text-destructive" {
                (field_error(v.errors(), "body"))
            }
        };
        let full_page = crate::discovered_slabs::_layout::page(
            &ctx,
            "Add comment · Fizzy",
            None,
            None,
            maud! {
                main class="fz-canvas min-h-screen flex items-center justify-center px-4 py-12" {
                    section class="fz-panel-centered space-y-4 text-center" {
                        (error_summary(v.errors()))
                        (field_error(v.errors(), "body"))
                        a class="fz-btn" href=(crate::routes::boards::show_home()) { "Back to Fizzy" }
                    }
                }
            },
        );
        return Ok(htmx::form_error_response(&headers, partial, full_page));
    }

    let now_str = ctx.clock.now_rfc3339();
    sqlx::query(
        "INSERT INTO comments (id, account_id, card_id, creator_id, body, is_system, created_at)
         VALUES (?, ?, ?, ?, ?, 0, ?)",
    )
    .bind(id::new("cmt"))
    .bind(&account_id)
    .bind(&card_id)
    .bind(&session.user_id)
    .bind(body)
    .bind(&now_str)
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
    tx.commit().await?;

    // Re-render authoritative card modal; Idiomorph morphs only the newly appended comment!
    Ok(render_card_dialog(&ctx, &card_id).await?.into_response())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn blocks_idor_on_empty_comment_post_for_unauthorized_user() {
        let app = crate::test_app().await;

        // Owner signs up and creates a private board + secret card
        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "owner@example.com" }),
        )
        .await;
        let owner_code = app.sent_emails().await[0]
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let owner_res = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({ "email": "owner@example.com", "code": owner_code, "name": "Owner" }),
            )
            .await;
        let owner_cookie = owner_res.session_cookie().unwrap();
        let owner_body: Value = owner_res.json();
        let join_code = owner_body["join_code"].as_str().unwrap().to_string();

        let priv_board: Value = app
            .post_json_with_cookie(
                "/api/boards",
                &owner_cookie,
                &json!({ "name": "Secret Board", "all_access": false }),
            )
            .await
            .json();
        let priv_board_id = priv_board["id"].as_str().unwrap();

        let priv_card: Value = app
            .post_json_with_cookie(
                &format!("/api/boards/{priv_board_id}/cards"),
                &owner_cookie,
                &json!({ "title": "Top Secret Acquisition" }),
            )
            .await
            .json();
        let priv_card_id = priv_card["id"].as_str().unwrap();

        // Second member joins the workspace, but does NOT have access to Secret Board
        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "member@example.com" }),
        )
        .await;
        let member_code = app
            .sent_emails()
            .await
            .into_iter()
            .find(|e| e.to_addr == "member@example.com")
            .unwrap()
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let member_res = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({
                    "email": "member@example.com",
                    "code": member_code,
                    "name": "Member",
                    "join_code": join_code
                }),
            )
            .await;
        assert_eq!(member_res.status, StatusCode::OK);
        let member_cookie = member_res.session_cookie().unwrap();

        // Posting an empty comment body MUST fail with 404 and NOT render the private card modal
        let idor = app
            .post_form_with_cookie(
                &format!("/web/cards/{priv_card_id}/comments"),
                &member_cookie,
                "body=",
            )
            .await;
        assert_eq!(idor.status, StatusCode::NOT_FOUND);
        assert!(!idor.text().contains("Top Secret Acquisition"));

        // Owner posting an empty comment receives 422 with structured field_error markup
        let empty = app
            .post_form_with_cookie(
                &format!("/web/cards/{priv_card_id}/comments"),
                &owner_cookie,
                "body=   ",
            )
            .await;
        assert_eq!(empty.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(empty.text().contains("data-field-error=\"body\""));
    }
}
