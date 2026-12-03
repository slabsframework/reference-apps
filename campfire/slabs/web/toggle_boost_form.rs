use axum::{
    extract::{Path, State},
    Form,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/messages/{message_id}/boosts", handle)
        .name("web.toggle_boost_form")
        .summary("HTMX Transaction Script: toggle emoji boost and broadcast hx-swap-oob outerHTML over SSE")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub emoji: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(message_id): Path<String>,
    Form(input): Form<Input>,
) -> SlabResult<Markup> {
    let session = ctx.auth.require_session(&jar).await?;
    let emoji = input.emoji.trim();
    if emoji.is_empty() || emoji.chars().count() > 16 {
        return Err(SlabError::validation("emoji", "must be 1..=16 characters"));
    }

    let mut tx = ctx.db.begin().await?;
    let room: Option<(String,)> = sqlx::query_as(
        "SELECT m.room_id FROM messages m
         JOIN rooms r ON r.id = m.room_id
         JOIN users u ON u.id = ?
         JOIN memberships mem ON mem.room_id = m.room_id AND mem.user_id = u.id
         WHERE m.id = ? AND r.account_id = u.account_id",
    )
    .bind(&session.user_id)
    .bind(&message_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((room_id,)) = room else {
        return Err(SlabError::not_found("message not found"));
    };

    let existing: Option<(String,)> =
        sqlx::query_as("SELECT id FROM boosts WHERE message_id = ? AND user_id = ? AND emoji = ?")
            .bind(&message_id)
            .bind(&session.user_id)
            .bind(emoji)
            .fetch_optional(&mut *tx)
            .await?;

    if let Some((bid,)) = existing {
        sqlx::query("DELETE FROM boosts WHERE id = ?")
            .bind(&bid)
            .execute(&mut *tx)
            .await?;
    } else {
        sqlx::query("INSERT INTO boosts (id, message_id, user_id, emoji) VALUES (?, ?, ?, ?)")
            .bind(id::new("bst"))
            .bind(&message_id)
            .bind(&session.user_id)
            .bind(emoji)
            .execute(&mut *tx)
            .await?;
    }

    let boosts: Vec<(String, i64)> = sqlx::query_as(
        "SELECT emoji, COUNT(*) FROM boosts WHERE message_id = ? GROUP BY emoji ORDER BY emoji ASC",
    )
    .bind(&message_id)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;

    let oob_markup = maud! {
        div id=(format!("boosts-{message_id}"))
            hx-swap-oob="outerHTML"
            class="flex flex-wrap gap-1.5 pt-1" {
            @for (e, count) in &boosts {
                @let hx_vals = serde_json::to_string(&json!({ "emoji": e }))
                    .unwrap_or_else(|_| "{}".to_string());
                button class="badge-outline cursor-pointer hover:bg-accent"
                       hx-post=(format!("/web/messages/{message_id}/boosts"))
                       hx-vals=(hx_vals)
                       hx-swap="none" {
                    (e) " " (count)
                }
            }
            button class="badge-outline cursor-pointer hover:bg-accent"
                   hx-post=(format!("/web/messages/{message_id}/boosts"))
                   hx-vals=r#"{"emoji":"🔥"}"#
                   hx-swap="none" { "+ 🔥" }
            button class="badge-outline cursor-pointer hover:bg-accent"
                   hx-post=(format!("/web/messages/{message_id}/boosts"))
                   hx-vals=r#"{"emoji":"👍"}"#
                   hx-swap="none" { "+ 👍" }
        }
    };

    ctx.realtime.publish_html(
        &format!("room:{room_id}"),
        "boost-updated",
        oob_markup.clone().into_string(),
    );

    Ok(oob_markup)
}
