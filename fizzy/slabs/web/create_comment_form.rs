use axum::{
    extract::{Path, State},
    http::HeaderMap,
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_board_ui::{
    column_color_class, fetch_card_summary, render_card_dialog, render_card_preview, ColInfo,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/web/cards/{card_id}/comments", handle)
        .name("web.create_comment_form")
        .summary(
            "HTMX modal Transaction Script: add comment, record event & webhook, notify watchers, and morph-refresh the Card Detail <dialog>",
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
    let card: Option<(String, String, i64, String)> = sqlx::query_as(
        "SELECT c.account_id, c.board_id, c.number, c.title FROM cards c
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE c.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&session.user_id)
    .bind(&card_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((account_id, board_id, number, title)) = card else {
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
                        a class="fz-btn" href=(crate::routes::boards::show_board(&board_id)) { "Back to board" }
                    }
                }
            },
        );
        return Ok(htmx::form_error_retarget(
            &headers,
            "#comment-form-error",
            partial,
            full_page,
        ));
    }

    let now_str = ctx.clock.now_rfc3339();
    let comment_id = id::new("cmt");
    sqlx::query(
        "INSERT INTO comments (id, account_id, card_id, creator_id, body, is_system, created_at)
         VALUES (?, ?, ?, ?, ?, 0, ?)",
    )
    .bind(&comment_id)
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

    sqlx::query(
        "INSERT INTO events (id, account_id, board_id, card_id, creator_id, action, particulars_json, created_at)
         VALUES (?, ?, ?, ?, ?, 'comment_created', ?, ?)",
    )
    .bind(id::new("evt"))
    .bind(&account_id)
    .bind(&board_id)
    .bind(&card_id)
    .bind(&session.user_id)
    .bind(json!({ "comment_id": comment_id }).to_string())
    .bind(&now_str)
    .execute(&mut *tx)
    .await?;

    ctx.jobs
        .enqueue_in_tx(
            &mut tx,
            "notify_card_watchers",
            json!({
                "account_id": account_id,
                "board_id": board_id,
                "card_id": card_id,
                "actor_id": session.user_id,
                "action": "comment_created",
                "summary": format!("New comment on #{number} ({title})"),
            }),
        )
        .await?;

    ctx.scoped(&board_id)
        .webhooks
        .dispatch_in_tx(
            &mut tx,
            "comment_created",
            &json!({ "card_id": card_id, "comment_id": comment_id, "number": number, "body": body }),
        )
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

    if !htmx::is_htmx(&headers) {
        return Ok(htmx::flash_redirect(
            &ctx.auth,
            &headers,
            jar,
            &crate::routes::boards::show_board(&board_id),
            &Flash::success("Comment added."),
        ));
    }

    // Re-render authoritative card modal + OOB update the card's comment counter on the board
    let dialog = render_card_dialog(&ctx, &card_id).await?;
    Ok(maud! {
        (dialog)
        (card_oob)
    }
    .into_response())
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

        // Owner posting an empty comment receives 422 retargeted to #comment-form-error
        let empty = app
            .post_form_with_cookie(
                &format!("/web/cards/{priv_card_id}/comments"),
                &owner_cookie,
                "body=   ",
            )
            .await;
        assert_eq!(empty.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            empty
                .headers
                .get("hx-retarget")
                .and_then(|v| v.to_str().ok()),
            Some("#comment-form-error")
        );
        assert!(empty.text().contains("data-field-error=\"body\""));

        // Owner posting a valid comment records an event, enqueues watcher job, and broadcasts OOB card preview
        let mut rx = app.ctx.realtime.scoped(priv_board_id).subscribe("events");
        let posted = app
            .post_form_with_cookie(
                &format!("/web/cards/{priv_card_id}/comments"),
                &owner_cookie,
                "body=Shipped+via+dialog",
            )
            .await;
        assert_eq!(posted.status, StatusCode::OK);
        let html = posted.text();
        assert!(html.contains("Shipped via dialog"));
        assert!(html.contains("hx-swap-oob=\"outerHTML\""));
        assert_eq!(rx.try_recv().unwrap().event, "board-oob");

        let (evt_count,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM events WHERE card_id = ? AND action = 'comment_created'",
        )
        .bind(priv_card_id)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(evt_count, 1);
    }
}
