use axum::{
    extract::{Path, State},
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;
use std::collections::HashMap;

pub fn slab() -> SlabDef {
    SlabDef::get("/rooms/{room_id}", handle)
        .name("rooms.show_room")
        .summary(
            "Hypermedia SSR room page using Tailwind v4 + Basecoat shadcn + HTMX SSE + Alpine.js",
        )
}

#[derive(sqlx::FromRow)]
struct RoomLink {
    id: String,
    name: String,
    kind: String,
}

#[derive(sqlx::FromRow)]
struct MessageRow {
    id: String,
    author_name: String,
    body: String,
    created_at: String,
}

#[derive(sqlx::FromRow)]
struct BoostRow {
    message_id: String,
    emoji: String,
    count: i64,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(room_id): Path<String>,
) -> SlabResult<Response> {
    let Some(session) = ctx.auth.optional_session(&jar).await? else {
        return Ok(Redirect::to("/").into_response());
    };

    let (account_name, join_code, user_handle, user_role): (String, String, String, String) =
        sqlx::query_as(
            "SELECT a.name, a.join_code, u.handle, u.role
             FROM users u
             JOIN accounts a ON a.id = u.account_id
             WHERE u.id = ?",
        )
        .bind(&session.user_id)
        .fetch_one(ctx.db.pool())
        .await?;

    let rooms: Vec<RoomLink> = sqlx::query_as(
        "SELECT r.id, r.name, r.kind
         FROM rooms r
         JOIN memberships m ON m.room_id = r.id
         WHERE m.user_id = ?
         ORDER BY r.created_at ASC",
    )
    .bind(&session.user_id)
    .fetch_all(ctx.db.pool())
    .await?;

    let active_room = rooms
        .iter()
        .find(|r| r.id == room_id)
        .ok_or_else(|| SlabError::forbidden("no access to this room"))?;

    let mut messages: Vec<MessageRow> = sqlx::query_as(
        "SELECT id, author_name, body, created_at
         FROM messages
         WHERE room_id = ?
         ORDER BY created_at DESC, id DESC
         LIMIT 50",
    )
    .bind(&room_id)
    .fetch_all(ctx.db.pool())
    .await?;
    messages.reverse();

    let boost_rows: Vec<BoostRow> = sqlx::query_as(
        "SELECT b.message_id, b.emoji, COUNT(*) AS count
         FROM boosts b
         JOIN messages m ON m.id = b.message_id
         WHERE m.room_id = ?
         GROUP BY b.message_id, b.emoji
         ORDER BY b.emoji ASC",
    )
    .bind(&room_id)
    .fetch_all(ctx.db.pool())
    .await?;

    let mut boosts_by_msg: HashMap<String, Vec<(String, i64)>> = HashMap::new();
    for b in boost_rows {
        boosts_by_msg
            .entry(b.message_id)
            .or_default()
            .push((b.emoji, b.count));
    }

    let styles = ctx.assets.stylesheet_urls();
    let scripts = ctx.assets.behavior_urls();
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);

    let body = maud! {
        div class="grid h-screen grid-cols-[260px_1fr] bg-background text-foreground" x-data="{}" {
            aside class="flex flex-col gap-3 border-r border-border bg-card p-4" {
                div class="flex items-center justify-between gap-2" {
                    div {
                        strong class="text-base font-semibold" { "🔥 " (account_name) }
                        div class="text-xs text-muted-foreground" { "@" (user_handle) " · " (user_role) }
                    }
                    div class="flex items-center gap-1" {
                        button class="btn-sm-ghost"
                               type="button"
                               popovertarget="campfire-info-popover"
                               title="Workspace info" { "⋯" }
                        button class="btn-sm-ghost"
                               type="button"
                               title="Toggle theme"
                               "@click"="document.documentElement.classList.toggle('dark')" { "◐" }
                    }
                }
                div id="campfire-info-popover"
                    popover="auto"
                    class="card m-auto max-w-sm p-4 space-y-2 shadow-lg" {
                    h3 class="text-sm font-semibold" { "Workspace Invite" }
                    p class="text-xs text-muted-foreground" { "Share this join code with teammates:" }
                    code class="block rounded bg-muted px-2.5 py-1.5 font-mono text-xs" { (join_code) }
                }
                nav class="flex flex-1 flex-col gap-1 overflow-y-auto" {
                    @for r in &rooms {
                        a class=(if r.id == room_id {
                            "rounded-md bg-accent px-3 py-1.5 text-sm font-medium text-accent-foreground"
                        } else {
                            "rounded-md px-3 py-1.5 text-sm text-muted-foreground hover:bg-accent/50 hover:text-foreground"
                        })
                          href=(format!("/rooms/{}", r.id)) {
                            (if r.kind == "closed" { "🔒 " } else { "# " }) (r.name)
                        }
                    }
                }
                form class="flex gap-1.5" hx-post="/web/rooms" hx-swap="none" {
                    input class="input flex-1 text-sm" name="name" placeholder="New room..." required;
                    button class="btn-sm" type="submit" { "+" }
                }
                div class="font-mono text-[11px] text-muted-foreground truncate" { "Join: " (join_code) }
                button class="btn-sm-outline w-full" hx-post="/web/sign-out" hx-swap="none" { "Sign out" }
            }
            main class="flex h-screen flex-col"
                 hx-ext="sse"
                 sse-connect=(format!("/rooms/{room_id}/events")) {
                header class="flex items-center justify-between gap-4 border-b border-border px-5 py-3" {
                    h1 class="text-base font-semibold" { "# " (active_room.name) }
                    input class="input max-w-xs text-sm"
                          name="q"
                          placeholder="Search messages (FTS5)..."
                          hx-get=(format!("/web/search?room_id={room_id}"))
                          hx-trigger="input changed delay:200ms"
                          hx-target="#feed"
                          hx-swap="morph:innerHTML";
                }
                // Hidden listener receives HTMX OOB swaps for live boost updates
                div class="hidden" sse-swap="boost-updated" hx-swap="none" {}
                @if flash.is_some() {
                    div class="px-5 pt-3" { (html::flash_banner(flash.as_ref())) }
                }
                section id="feed"
                        class="flex flex-1 flex-col gap-3 overflow-y-auto p-5"
                        sse-swap="message-created"
                        hx-swap="beforeend"
                        x-init="$el.scrollTop = $el.scrollHeight"
                        "@htmx:sse-after-message.window"="$el.scrollTop = $el.scrollHeight" {
                    @for m in &messages {
                        @let msg_boosts = boosts_by_msg.get(&m.id).map(Vec::as_slice).unwrap_or(&[]);
                        article id=(format!("msg-{}", m.id)) class="card p-3.5 space-y-1.5" {
                            div class="flex items-baseline justify-between gap-2 text-xs" {
                                strong class="text-sm font-medium text-foreground" { (m.author_name) }
                                span class="text-muted-foreground" { (m.created_at) }
                            }
                            p class="text-sm leading-relaxed" { (m.body) }
                            div id=(format!("boosts-{}", m.id)) class="flex flex-wrap gap-1.5 pt-1" {
                                @for (emoji, count) in msg_boosts {
                                    button class="badge-outline cursor-pointer hover:bg-accent"
                                           hx-post=(format!("/web/messages/{}/boosts", m.id))
                                           hx-vals=(format!(r#"{{"emoji":"{emoji}"}}"#))
                                           hx-swap="none" {
                                        (emoji) " " (count)
                                    }
                                }
                                button class="badge-outline cursor-pointer hover:bg-accent"
                                       hx-post=(format!("/web/messages/{}/boosts", m.id))
                                       hx-vals=r#"{"emoji":"🔥"}"#
                                       hx-swap="none" { "+ 🔥" }
                                button class="badge-outline cursor-pointer hover:bg-accent"
                                       hx-post=(format!("/web/messages/{}/boosts", m.id))
                                       hx-vals=r#"{"emoji":"👍"}"#
                                       hx-swap="none" { "+ 👍" }
                            }
                        }
                    }
                }
                form class="flex gap-2 border-t border-border p-4"
                     hx-post=(format!("/web/rooms/{room_id}/messages"))
                     hx-swap="none"
                     "hx-on::after-request"="this.reset()" {
                    input class="input flex-1" name="body" placeholder="Write a message (mention @handle)..." autocomplete="off" required;
                    button class="btn" type="submit" { "Send" }
                }
            }
        }
    };

    Ok((
        jar,
        html::document(
            &format!("#{} · {}", active_room.name, account_name),
            &styles,
            &scripts,
            body,
        ),
    )
        .into_response())
}
