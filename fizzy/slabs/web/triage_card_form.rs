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
                    "rounded-lg border border-yellow-500/70 bg-background p-3 space-y-2 shadow-xs"
                } else {
                    "rounded-lg border border-border bg-background p-3 space-y-2 shadow-xs"
                }) {
            div class="text-sm leading-snug" {
                span class="font-mono text-xs text-muted-foreground mr-1.5" { "#" (card.number) }
                strong class="font-medium" { (card.title) }
                @if card.is_golden { " ⭐" }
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
