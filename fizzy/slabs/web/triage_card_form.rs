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
    SlabDef::post("/web/cards/{card_id}/triage", handle)
        .name("web.triage_card_form")
        .summary("HTMX Transaction Script: move card to column and broadcast hx-swap-oob delete + afterbegin over SSE")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub column_id: String,
}

#[derive(sqlx::FromRow)]
struct CardMeta {
    account_id: String,
    board_id: String,
    number: i64,
    title: String,
    is_golden: bool,
    steps_total: i64,
    steps_done: i64,
    comments_count: i64,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(card_id): Path<String>,
    Form(input): Form<Input>,
) -> SlabResult<Markup> {
    let session = ctx.auth.require_session(&jar).await?;
    let mut tx = ctx.db.begin().await?;

    let card: Option<CardMeta> = sqlx::query_as(
        "SELECT c.account_id, c.board_id, c.number, c.title,
                (g.id IS NOT NULL) AS is_golden,
                (SELECT COUNT(*) FROM steps s WHERE s.card_id = c.id) AS steps_total,
                (SELECT COUNT(*) FROM steps s WHERE s.card_id = c.id AND s.completed = 1) AS steps_done,
                (SELECT COUNT(*) FROM comments cm WHERE cm.card_id = c.id AND cm.is_system = 0) AS comments_count
         FROM cards c
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         LEFT JOIN card_goldnesses g ON g.card_id = c.id
         WHERE c.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&session.user_id)
    .bind(&card_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(card) = card else {
        return Err(SlabError::not_found("card not found"));
    };

    let col: Option<(String,)> =
        sqlx::query_as("SELECT name FROM columns WHERE id = ? AND board_id = ?")
            .bind(&input.column_id)
            .bind(&card.board_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((col_name,)) = col else {
        return Err(SlabError::validation(
            "column_id",
            "invalid column for board",
        ));
    };

    let now_str = Utc::now().to_rfc3339();
    sqlx::query("DELETE FROM card_not_nows WHERE card_id = ?")
        .bind(&card_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM closures WHERE card_id = ?")
        .bind(&card_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE cards SET column_id = ?, last_active_at = ?, updated_at = ? WHERE id = ?")
        .bind(&input.column_id)
        .bind(&now_str)
        .bind(&now_str)
        .bind(&card_id)
        .execute(&mut *tx)
        .await?;

    sqlx::query(
        "INSERT INTO events (id, account_id, board_id, card_id, creator_id, action, particulars_json, created_at)
         VALUES (?, ?, ?, ?, ?, 'card_triaged', ?, ?)",
    )
    .bind(id::new("evt"))
    .bind(&card.account_id)
    .bind(&card.board_id)
    .bind(&card_id)
    .bind(&session.user_id)
    .bind(json!({ "column": col_name }).to_string())
    .bind(&now_str)
    .execute(&mut *tx)
    .await?;

    let columns: Vec<(String, String)> = sqlx::query_as(
        "SELECT id, name FROM columns WHERE board_id = ? ORDER BY position ASC, created_at ASC",
    )
    .bind(&card.board_id)
    .fetch_all(&mut *tx)
    .await?;

    tx.commit().await?;

    let card_html = maud! {
        article id=(format!("card-{card_id}"))
                class=(if card.is_golden {
                    "fz-card fz-card-golden border-yellow-500/70"
                } else {
                    "fz-card"
                }) {
            div class="flex items-center justify-between gap-2" {
                span class="fz-stamp" { "#" (card.number) }
                @if card.is_golden {
                    span class="fz-gold-pill" title="Golden Ticket" { "★ Golden" }
                }
            }
            div class="mt-2 text-[0.9375rem] font-medium leading-snug" {
                button type="button"
                       class="text-left font-medium hover:underline cursor-pointer"
                       hx-get=(format!("/web/cards/{card_id}"))
                       hx-target="#card-dialog-body"
                       hx-swap="morph:innerHTML"
                       data-open-dialog="card-dialog" {
                    (card.title)
                }
            }
            @if card.steps_total > 0 || card.comments_count > 0 {
                div class="mt-2.5 flex flex-wrap items-center gap-1.5" {
                    @if card.steps_total > 0 {
                        span class=(if card.steps_done == card.steps_total {
                            "fz-meta-pill fz-meta-pill-done"
                        } else {
                            "fz-meta-pill"
                        }) {
                            "✓ " (card.steps_done) "/" (card.steps_total)
                        }
                    }
                    @if card.comments_count > 0 {
                        span class="fz-meta-pill" {
                            "💬 " (card.comments_count)
                        }
                    }
                }
            }
            div class="fz-actions mt-3 flex flex-wrap items-center gap-1 border-t border-border/60 pt-2" {
                @for (cid, cname) in &columns {
                    button type="button"
                           class="fz-action-pill"
                           hx-post=(format!("/web/cards/{card_id}/triage"))
                           hx-vals=(json!({ "column_id": cid }).to_string())
                           hx-swap="none" {
                        "→ " (cname)
                    }
                }
                button type="button"
                       class=(if card.is_golden {
                           "fz-action-pill fz-action-pill-gold-active"
                       } else {
                           "fz-action-pill fz-action-pill-gold"
                       })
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

    let oob = maud! {
        (htmx::oob_delete(&format!("card-{card_id}")))
        (htmx::oob(&format!("col-{}-cards", input.column_id), "afterbegin", card_html))
    };

    ctx.realtime.publish_html(
        &format!("board:{}", card.board_id),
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
    async fn triages_card_via_htmx_form_and_validates_column_ownership() {
        let app = crate::test_app().await;

        assert_eq!(
            app.post_form("/web/cards/crd_x/triage", "column_id=col_x")
                .await
                .status,
            StatusCode::UNAUTHORIZED
        );

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "wtriage@example.com" }),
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
                &json!({ "email": "wtriage@example.com", "code": code, "name": "Triage" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let board_id = auth_res.json::<Value>()["default_board_id"]
            .as_str()
            .unwrap()
            .to_string();

        let boards: Value = app.get_with_cookie("/api/boards", &cookie).await.json();
        let col_id = boards["boards"][0]["columns"][0]["id"].as_str().unwrap();

        assert_eq!(
            app.post_form_with_cookie(
                "/web/cards/crd_missing/triage",
                &cookie,
                &format!("column_id={col_id}"),
            )
            .await
            .status,
            StatusCode::NOT_FOUND
        );

        let card: Value = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/cards"),
                &cookie,
                &json!({ "title": "Move via HTMX" }),
            )
            .await
            .json();
        let card_id = card["id"].as_str().unwrap();

        assert_eq!(
            app.post_form_with_cookie(
                &format!("/web/cards/{card_id}/triage"),
                &cookie,
                "column_id=col_foreign",
            )
            .await
            .status,
            StatusCode::UNPROCESSABLE_ENTITY
        );

        let mut rx = app.ctx.realtime.subscribe(&format!("board:{board_id}"));
        let res = app
            .post_form_with_cookie(
                &format!("/web/cards/{card_id}/triage"),
                &cookie,
                &format!("column_id={col_id}"),
            )
            .await;
        assert_eq!(res.status, StatusCode::OK);
        let html = res.text();
        assert!(html.contains("hx-swap-oob=\"delete\""));
        assert!(html.contains(&format!(
            r##"hx-swap-oob="afterbegin:#col-{col_id}-cards""##
        )));
        assert!(html.contains("Move via HTMX"));
        assert_eq!(rx.try_recv().unwrap().event, "board-oob");

        let (stored_col,): (Option<String>,) =
            sqlx::query_as("SELECT column_id FROM cards WHERE id = ?")
                .bind(card_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(stored_col.as_deref(), Some(col_id));
    }
}
