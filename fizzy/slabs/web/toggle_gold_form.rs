use axum::extract::{Path, State};
use axum_extra::extract::CookieJar;
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/cards/{card_id}/goldness", handle)
        .name("web.toggle_gold_form")
        .summary("HTMX Transaction Script: toggle golden star and broadcast hx-swap-oob outerHTML over SSE")
}

#[derive(sqlx::FromRow)]
struct CardMeta {
    account_id: String,
    board_id: String,
    number: i64,
    title: String,
    steps_total: i64,
    steps_done: i64,
    comments_count: i64,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(card_id): Path<String>,
) -> SlabResult<Markup> {
    let session = ctx.auth.require_session(&jar).await?;
    let mut tx = ctx.db.begin().await?;

    let card: Option<CardMeta> = sqlx::query_as(
        "SELECT c.account_id, c.board_id, c.number, c.title,
                (SELECT COUNT(*) FROM steps s WHERE s.card_id = c.id) AS steps_total,
                (SELECT COUNT(*) FROM steps s WHERE s.card_id = c.id AND s.completed = 1) AS steps_done,
                (SELECT COUNT(*) FROM comments cm WHERE cm.card_id = c.id AND cm.is_system = 0) AS comments_count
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

    let Some(card) = card else {
        return Err(SlabError::not_found("card not found"));
    };

    let existing: Option<(String,)> =
        sqlx::query_as("SELECT id FROM card_goldnesses WHERE card_id = ?")
            .bind(&card_id)
            .fetch_optional(&mut *tx)
            .await?;

    let golden = if let Some((gid,)) = existing {
        sqlx::query("DELETE FROM card_goldnesses WHERE id = ?")
            .bind(&gid)
            .execute(&mut *tx)
            .await?;
        false
    } else {
        sqlx::query(
            "INSERT INTO card_goldnesses (id, account_id, card_id, user_id) VALUES (?, ?, ?, ?)",
        )
        .bind(id::new("gld"))
        .bind(&card.account_id)
        .bind(&card_id)
        .bind(&session.user_id)
        .execute(&mut *tx)
        .await?;
        true
    };

    let columns: Vec<(String, String)> = sqlx::query_as(
        "SELECT id, name FROM columns WHERE board_id = ? ORDER BY position ASC, created_at ASC",
    )
    .bind(&card.board_id)
    .fetch_all(&mut *tx)
    .await?;

    tx.commit().await?;

    let oob = maud! {
        article id=(format!("card-{card_id}"))
                hx-swap-oob="outerHTML"
                class=(if golden {
                    "rounded-lg border border-yellow-500/70 bg-background p-3 space-y-2 shadow-xs"
                } else {
                    "rounded-lg border border-border bg-background p-3 space-y-2 shadow-xs"
                }) {
            div class="text-sm leading-snug" {
                span class="font-mono text-xs text-muted-foreground mr-1.5" { "#" (card.number) }
                strong class="font-medium" { (card.title) }
                @if golden { " ⭐" }
            }
            div class="text-xs text-muted-foreground" {
                "Steps: " (card.steps_done) "/" (card.steps_total) " · Comments: " (card.comments_count)
            }
            div class="flex flex-wrap gap-1" {
                @for (cid, cname) in &columns {
                    button class="badge-outline cursor-pointer hover:bg-accent"
                           hx-post=(format!("/web/cards/{card_id}/triage"))
                           hx-vals=(json!({ "column_id": cid }).to_string())
                           hx-swap="none" {
                        "→ " (cname)
                    }
                }
                button class="badge-outline cursor-pointer hover:bg-accent" hx-post=(format!("/web/cards/{card_id}/goldness")) hx-swap="none" { "⭐" }
                button class="badge-outline cursor-pointer hover:bg-accent" hx-post=(format!("/web/cards/{card_id}/not-now")) hx-swap="none" { "Not Now" }
                button class="badge-outline cursor-pointer hover:bg-accent" hx-post=(format!("/web/cards/{card_id}/closure")) hx-swap="none" { "Done" }
            }
        }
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
    async fn toggles_goldness_via_htmx_form_and_broadcasts_oob_outer_html() {
        let app = crate::test_app().await;

        assert_eq!(
            app.post_form_with_cookie("/web/cards/crd_x/goldness", "", "")
                .await
                .status,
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

        let mut rx = app.ctx.realtime.subscribe(&format!("board:{board_id}"));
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
