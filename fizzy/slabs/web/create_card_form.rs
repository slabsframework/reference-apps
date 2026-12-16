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
    fetch_card_summary, render_card_preview, render_column_counts_oob, ColInfo,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/web/boards/{board_id}/cards", handle)
        .name("web.create_card_form")
        .summary("HTMX Transaction Script: create card and broadcast hx-swap-oob afterbegin into #col-triage-cards")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    #[serde(default)]
    pub title: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(board_id): Path<String>,
    SlabForm(input): SlabForm<Input>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    let title = input.title.trim();

    let mut v = Validate::new();
    v.required("title", title).max_len("title", title, 200);
    if !v.is_empty() {
        let partial = maud! {
            div class="text-xs font-semibold text-destructive" {
                (field_error(v.errors(), "title"))
            }
        };
        let full_page = crate::discovered_slabs::_layout::page(
            &ctx,
            "Add card · Fizzy",
            None,
            None,
            maud! {
                main class="fz-canvas min-h-screen flex items-center justify-center px-4 py-12" {
                    section class="fz-panel-centered space-y-4 text-center" {
                        (error_summary(v.errors()))
                        (field_error(v.errors(), "title"))
                        a class="fz-btn" href=(crate::routes::boards::show_board(&board_id)) { "Back to board" }
                    }
                }
            },
        );
        return Ok(htmx::form_error_retarget(
            &headers,
            "#board-form-error",
            partial,
            full_page,
        ));
    }

    let mut tx = ctx.db.begin().await?;
    let board: Option<(String, String)> = sqlx::query_as(
        "SELECT b.account_id, b.name FROM boards b
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE b.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&session.user_id)
    .bind(&board_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((account_id, board_name)) = board else {
        return Err(SlabError::forbidden("board not found or no access"));
    };

    let (number,): (i64,) = sqlx::query_as(
        "UPDATE accounts SET cards_count = cards_count + 1 WHERE id = ? RETURNING cards_count",
    )
    .bind(&account_id)
    .fetch_one(&mut *tx)
    .await?;

    let card_id = id::new("crd");
    let now_str = ctx.clock.now_rfc3339();
    sqlx::query(
        "INSERT INTO cards
            (id, account_id, board_id, column_id, creator_id, number, status, title, description, last_active_at, created_at, updated_at)
         VALUES (?, ?, ?, NULL, ?, ?, 'published', ?, '', ?, ?, ?)",
    )
    .bind(&card_id)
    .bind(&account_id)
    .bind(&board_id)
    .bind(&session.user_id)
    .bind(number)
    .bind(title)
    .bind(&now_str)
    .bind(&now_str)
    .bind(&now_str)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO events (id, account_id, board_id, card_id, creator_id, action, particulars_json, created_at)
         VALUES (?, ?, ?, ?, ?, 'card_published', ?, ?)",
    )
    .bind(id::new("evt"))
    .bind(&account_id)
    .bind(&board_id)
    .bind(&card_id)
    .bind(&session.user_id)
    .bind(json!({ "title": title, "number": number }).to_string())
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
                "action": "card_published",
                "summary": format!("New card #{number} in {board_name}: {title}"),
            }),
        )
        .await?;

    ctx.scoped(&board_id)
        .webhooks
        .dispatch_in_tx(
            &mut tx,
            "card_published",
            &json!({ "card_id": card_id, "number": number, "title": title }),
        )
        .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "card.created",
            "card",
            &card_id,
            &json!({ "board_id": board_id, "title": title }),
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

    let (summary, board_name, _) = fetch_card_summary(&ctx, &card_id).await?;
    let card_html = render_card_preview(
        &summary,
        &board_name,
        &columns,
        "fz-color-maybe",
        true,
        false,
        false,
    );
    let counts_oob = render_column_counts_oob(&ctx, &board_id, &account_id, &columns).await?;

    let oob = maud! {
        (htmx::oob_delete(&format!("card-{card_id}")))
        (htmx::oob("col-triage-cards", "afterbegin", card_html))
        (counts_oob)
    };
    ctx.realtime
        .scoped(&board_id)
        .publish_html("events", "board-oob", oob.clone().into_string());

    if !htmx::is_htmx(&headers) {
        return Ok(htmx::flash_redirect(
            &ctx.auth,
            &headers,
            jar,
            &crate::routes::boards::show_board(&board_id),
            &Flash::success("Card added."),
        ));
    }

    Ok(maud! {
        div id="board-form-error" hx-swap-oob="innerHTML" {}
        (oob)
    }
    .into_response())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn creates_card_via_htmx_form_escapes_html_and_enforces_guards() {
        let app = crate::test_app().await;

        assert_eq!(
            app.post_form("/web/boards/brd_x/cards", "title=Hi")
                .await
                .status,
            StatusCode::UNAUTHORIZED
        );

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "wcreate@example.com" }),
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
                &json!({ "email": "wcreate@example.com", "code": code, "name": "Creator" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let board_id = auth_res.json::<Value>()["default_board_id"]
            .as_str()
            .unwrap()
            .to_string();

        assert_eq!(
            app.post_form_with_cookie("/web/boards/brd_missing/cards", &cookie, "title=Nope")
                .await
                .status,
            StatusCode::FORBIDDEN
        );

        let empty = app
            .post_form_with_cookie(
                &format!("/web/boards/{board_id}/cards"),
                &cookie,
                "title=+++",
            )
            .await;
        assert_eq!(empty.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            empty
                .headers
                .get("hx-retarget")
                .and_then(|v| v.to_str().ok()),
            Some("#board-form-error")
        );
        assert!(empty.text().contains("data-field-error=\"title\""));

        let too_long = format!("title={}", "a".repeat(201));
        let long_res = app
            .post_form_with_cookie(&format!("/web/boards/{board_id}/cards"), &cookie, &too_long)
            .await;
        assert_eq!(long_res.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(long_res.text().contains("data-field-error=\"title\""));

        let mut rx = app.ctx.realtime.scoped(&board_id).subscribe("events");
        let res = app
            .post_form_with_cookie(
                &format!("/web/boards/{board_id}/cards"),
                &cookie,
                "title=Ship+%3Cb%3EHTMX%3C%2Fb%3E",
            )
            .await;
        assert_eq!(res.status, StatusCode::OK);
        let html = res.text();
        assert!(html.contains(r#"hx-swap-oob="delete""#));
        assert!(html.contains(r##"hx-swap-oob="afterbegin:#col-triage-cards""##));
        assert!(html.contains(r#"id="col-triage-count" hx-swap-oob="innerHTML">1<"#));
        assert!(html.contains("Ship &lt;b&gt;HTMX&lt;/b&gt;"));
        assert_eq!(rx.try_recv().unwrap().event, "board-oob");

        // Full parity with API: records card.created audit entry and enqueues watcher notification
        let audits = app.audit_entries(10).await;
        assert!(audits.iter().any(|a| a.action == "card.created"));
        let drained = app.drain_jobs().await;
        assert_eq!(drained, 1);

        // Non-HTMX plain form submission redirects back to the board with a flash cookie
        let plain = app
            .post_plain_form_with_cookie(
                &format!("/web/boards/{board_id}/cards"),
                &cookie,
                "title=No+JS+Card",
            )
            .await;
        assert_eq!(plain.status, StatusCode::SEE_OTHER);
        assert!(plain.cookie("slabs_flash").is_some());
    }
}
