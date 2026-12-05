use axum::{
    extract::{Path, State},
    Form,
};
use axum_extra::extract::CookieJar;
use chrono::Utc;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/boards/{board_id}/cards", handle)
        .name("web.create_card_form")
        .summary("HTMX Transaction Script: create card and broadcast hx-swap-oob afterbegin into #col-triage-cards")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub title: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(board_id): Path<String>,
    Form(input): Form<Input>,
) -> SlabResult<Markup> {
    let session = ctx.auth.require_session(&jar).await?;
    let title = input.title.trim();
    if title.is_empty() {
        return Ok(maud! {});
    }
    if title.len() > 200 {
        return Err(SlabError::validation(
            "title",
            "card title must be at most 200 characters",
        ));
    }

    let mut tx = ctx.db.begin().await?;
    let board: Option<(String,)> = sqlx::query_as(
        "SELECT b.account_id FROM boards b
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE b.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&session.user_id)
    .bind(&board_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((account_id,)) = board else {
        return Err(SlabError::forbidden("board not found or no access"));
    };

    let (number,): (i64,) = sqlx::query_as(
        "UPDATE accounts SET cards_count = cards_count + 1 WHERE id = ? RETURNING cards_count",
    )
    .bind(&account_id)
    .fetch_one(&mut *tx)
    .await?;

    let card_id = id::new("crd");
    let now_str = Utc::now().to_rfc3339();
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

    let columns: Vec<(String, String)> = sqlx::query_as(
        "SELECT id, name FROM columns WHERE board_id = ? ORDER BY position ASC, created_at ASC",
    )
    .bind(&board_id)
    .fetch_all(&mut *tx)
    .await?;

    tx.commit().await?;

    let card_html = maud! {
        article id=(format!("card-{card_id}")) class="fz-card" {
            div class="flex items-center justify-between gap-2" {
                span class="fz-stamp" { "#" (number) }
            }
            div class="mt-2 text-[0.9375rem] font-medium leading-snug" {
                button type="button"
                       class="text-left font-medium hover:underline cursor-pointer"
                       hx-get=(format!("/web/cards/{card_id}"))
                       hx-target="#card-dialog-body"
                       hx-swap="morph:innerHTML"
                       data-open-dialog="card-dialog" {
                    (title)
                }
            }
            div class="fz-actions mt-3 flex flex-wrap items-center gap-1 border-t border-border/60 pt-2" {
                @for (col_id, col_name) in &columns {
                    button type="button"
                           class="fz-action-pill"
                           hx-post=(format!("/web/cards/{card_id}/triage"))
                           hx-vals=(json!({ "column_id": col_id }).to_string())
                           hx-swap="none" {
                        "→ " (col_name)
                    }
                }
                button type="button"
                       class="fz-action-pill fz-action-pill-gold"
                       title="Toggle Golden Ticket"
                       hx-post=(format!("/web/cards/{card_id}/goldness"))
                       hx-swap="none" { "★" }
                button type="button"
                       class="fz-action-pill"
                       hx-post=(format!("/web/cards/{card_id}/not-now"))
                       hx-swap="none" { "Not Now" }
                button type="button"
                       class="fz-action-pill fz-action-pill-done"
                       hx-post=(format!("/web/cards/{card_id}/closure"))
                       hx-swap="none" { "Done" }
            }
        }
    };

    let oob = htmx::oob("col-triage-cards", "afterbegin", card_html);
    ctx.realtime.publish_html(
        &format!("board:{board_id}"),
        "board-oob",
        oob.clone().into_string(),
    );

    Ok(oob)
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
        assert_eq!(empty.status, StatusCode::OK);
        assert!(empty.text().is_empty());

        let too_long = format!("title={}", "a".repeat(201));
        assert_eq!(
            app.post_form_with_cookie(&format!("/web/boards/{board_id}/cards"), &cookie, &too_long)
                .await
                .status,
            StatusCode::UNPROCESSABLE_ENTITY
        );

        let mut rx = app.ctx.realtime.subscribe(&format!("board:{board_id}"));
        let res = app
            .post_form_with_cookie(
                &format!("/web/boards/{board_id}/cards"),
                &cookie,
                "title=Ship+%3Cb%3EHTMX%3C%2Fb%3E",
            )
            .await;
        assert_eq!(res.status, StatusCode::OK);
        let html = res.text();
        assert!(html.contains(r##"hx-swap-oob="afterbegin:#col-triage-cards""##));
        assert!(html.contains("Ship &lt;b&gt;HTMX&lt;/b&gt;"));
        assert_eq!(rx.try_recv().unwrap().event, "board-oob");
    }
}
