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
        .public()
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
    attachment_blob_id: Option<String>,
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

    let (account_name, raw_join_code, user_name, user_handle, user_role): (
        String,
        String,
        String,
        String,
        String,
    ) = sqlx::query_as(
        "SELECT a.name, a.join_code, u.name, u.handle, u.role
         FROM users u
         JOIN accounts a ON a.id = u.account_id
         WHERE u.id = ?",
    )
    .bind(&session.user_id)
    .fetch_one(ctx.db.reader())
    .await?;

    let admin_join_code = (session.role == "admin").then_some(raw_join_code);

    let rooms: Vec<RoomLink> = sqlx::query_as(
        "SELECT r.id, r.name, r.kind
         FROM rooms r
         JOIN memberships m ON m.room_id = r.id
         JOIN users u ON u.id = m.user_id
         WHERE m.user_id = ? AND r.account_id = u.account_id
         ORDER BY r.created_at ASC",
    )
    .bind(&session.user_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let active_room = rooms
        .iter()
        .find(|r| r.id == room_id)
        .ok_or_else(|| SlabError::forbidden("no access to this room"))?;

    let (member_count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM memberships WHERE room_id = ?")
            .bind(&room_id)
            .fetch_one(ctx.db.reader())
            .await?;

    let mut messages: Vec<MessageRow> = sqlx::query_as(
        "SELECT id, author_name, body, attachment_blob_id, created_at
         FROM messages
         WHERE room_id = ?
         ORDER BY created_at DESC, id DESC
         LIMIT 50",
    )
    .bind(&room_id)
    .fetch_all(ctx.db.reader())
    .await?;
    messages.reverse();

    let boost_rows: Vec<BoostRow> = if messages.is_empty() {
        Vec::new()
    } else {
        let mut qb: QueryBuilder<'_, sqlx::Sqlite> = QueryBuilder::new(
            "SELECT message_id, emoji, COUNT(*) AS count FROM boosts WHERE message_id IN (",
        );
        let mut separated = qb.separated(", ");
        for msg in &messages {
            separated.push_bind(&msg.id);
        }
        separated.push_unseparated(") GROUP BY message_id, emoji ORDER BY emoji ASC");
        qb.build_query_as::<BoostRow>()
            .fetch_all(ctx.db.reader())
            .await?
    };

    let mut boosts_by_msg: HashMap<String, Vec<(String, i64)>> = HashMap::new();
    for b in boost_rows {
        boosts_by_msg
            .entry(b.message_id)
            .or_default()
            .push((b.emoji, b.count));
    }

    let group_rooms: Vec<&RoomLink> = rooms.iter().filter(|r| r.kind != "direct").collect();
    let direct_rooms: Vec<&RoomLink> = rooms.iter().filter(|r| r.kind == "direct").collect();

    let user_av_cls = format!(
        "cf-avatar cf-avatar-sm {}",
        crate::discovered_slabs::_layout::avatar_class(&user_name)
    );
    let user_initials = crate::discovered_slabs::_layout::initials(&user_name);
    let member_label = if member_count == 1 {
        "1 member".to_string()
    } else {
        format!("{member_count} members")
    };

    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);

    let body = maud! {
        div class="cf-app" x-data="{ sidebarOpen: false }" {
            main class="cf-main"
                 hx-ext="sse"
                 sse-connect=(format!("/rooms/{room_id}/events")) {
                header class="cf-header" {
                    div class="flex min-w-0 items-center gap-2.5" {
                        span class="cf-room-icon" aria-hidden="true" {
                            @if active_room.kind == "closed" {
                                svg class="h-3.5 w-3.5" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" {
                                    rect width="18" height="11" x="3" y="11" rx="2" ry="2" {}
                                    path d="M7 11V7a5 5 0 0 1 10 0v4" {}
                                }
                            } @else if active_room.kind == "direct" {
                                svg class="h-3.5 w-3.5" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" {
                                    path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" {}
                                }
                            } @else {
                                "#"
                            }
                        }
                        div class="min-w-0" {
                            h1 class="truncate text-base font-bold tracking-tight" { (active_room.name) }
                        }
                    }
                    div class="flex items-center gap-2 shrink-0" {
                        span class="cf-live-pill" {
                            span class="cf-live-dot" aria-hidden="true" {}
                            span { (member_label) " · Live" }
                        }
                        button class="cf-icon-btn cf-mobile-only"
                               type="button"
                               title="Rooms & search"
                               aria-label="Open sidebar"
                               "@click"="sidebarOpen = !sidebarOpen" {
                            svg class="h-4 w-4" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" {
                                line x1="4" x2="20" y1="7" y2="7" {}
                                line x1="4" x2="20" y1="12" y2="12" {}
                                line x1="4" x2="20" y1="17" y2="17" {}
                            }
                        }
                    }
                }

                // Hidden listener receives HTMX OOB swaps for live boost updates
                div class="hidden" sse-swap="boost-updated" hx-swap="none" {}

                @if flash.is_some() {
                    div class="px-6 pt-3" { (html::flash_banner(flash.as_ref())) }
                }

                section id="feed"
                        class="cf-feed"
                        sse-swap="message-created"
                        hx-swap="beforeend"
                        x-init="$el.scrollTop = $el.scrollHeight"
                        "@htmx:sse-after-message.window"="$el.scrollTop = $el.scrollHeight" {
                    div class="cf-room-intro" {
                        div class="flex items-center gap-2 text-sm font-semibold" {
                            span {
                                (if active_room.kind == "closed" {
                                    "Private room · "
                                } else if active_room.kind == "direct" {
                                    "Direct conversation · "
                                } else {
                                    "#"
                                })
                                (active_room.name)
                            }
                        }
                        p class="mt-1 text-xs text-muted-foreground" {
                            "Messages stream live over SSE. Mention teammates with @handle or react with emoji boosts."
                        }
                    }
                    @for m in &messages {
                        @let msg_boosts = boosts_by_msg.get(&m.id).map(Vec::as_slice).unwrap_or(&[]);
                        (crate::discovered_slabs::_layout::render_message(
                            &m.id,
                            &m.author_name,
                            &m.body,
                            &m.created_at,
                            m.attachment_blob_id.as_deref(),
                            Some(msg_boosts),
                        ))
                    }
                }

                div class="cf-composer-wrap" {
                    form class="cf-composer"
                         hx-post=(format!("/web/rooms/{room_id}/messages"))
                         hx-swap="none"
                         "hx-on::after-request"="this.reset()" {
                        button class="cf-attach-chip"
                               type="button"
                               popovertarget="campfire-attach-popover"
                               title="Attach a file"
                               aria-label="Attach a file" {
                            svg class="h-4 w-4" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" {
                                path d="m21.44 11.05-9.19 9.19a6 6 0 0 1-8.49-8.49l8.57-8.57A4 4 0 1 1 18 8.84l-8.59 8.57a2 2 0 0 1-2.83-2.83l8.49-8.48" {}
                            }
                        }
                        input class="cf-composer-input"
                              name="body"
                              placeholder=(format!("Write a message in #{} (mention @handle)...", active_room.name))
                              autocomplete="off"
                              required;
                        button class="cf-send-btn"
                               type="submit"
                               title="Send message"
                               aria-label="Send message" { "↑" }
                    }
                }

                div id="campfire-attach-popover"
                    popover="auto"
                    class="cf-popover space-y-2.5" {
                    h3 class="text-sm font-bold" { "File attachments" }
                    p class="text-xs text-muted-foreground leading-relaxed" {
                        "Upload files via multipart POST to "
                        code class="font-mono" { "/api/uploads" }
                        " and pass the returned blob ID in "
                        code class="font-mono" { "attachment_blob_id" }
                        ". Attachments render right inline as downloadable chips."
                    }
                }
            }

            div ":class"="sidebarOpen ? 'cf-sidebar-backdrop cf-backdrop-open' : 'cf-sidebar-backdrop'"
                "@click"="sidebarOpen = false" {}

            aside ":class"="sidebarOpen ? 'cf-sidebar cf-sidebar-open' : 'cf-sidebar'" {
                div class="flex items-center justify-between gap-2" {
                    div class="flex min-w-0 items-center gap-2.5" {
                        (crate::discovered_slabs::_layout::flame_badge(false))
                        div class="min-w-0" {
                            strong class="block truncate text-sm font-bold tracking-tight" { (account_name) }
                            span class="block text-[11px] text-muted-foreground" { "Campfire" }
                        }
                    }
                    div class="flex items-center gap-1 shrink-0" {
                        @if admin_join_code.is_some() {
                            button class="cf-icon-btn"
                                   type="button"
                                   popovertarget="campfire-info-popover"
                                   title="Workspace invite code"
                                   aria-label="Workspace invite code" { "⋯" }
                        }
                        button class="cf-icon-btn cf-mobile-only"
                               type="button"
                               title="Close sidebar"
                               aria-label="Close sidebar"
                               "@click"="sidebarOpen = false" { "✕" }
                    }
                }

                @if let Some(ref join_code) = admin_join_code {
                    div id="campfire-info-popover"
                        popover="auto"
                        class="cf-popover space-y-2.5" {
                        h3 class="text-sm font-bold" { "Workspace Invite" }
                        p class="text-xs text-muted-foreground" { "Share this join code with teammates:" }
                        code class="block rounded-lg bg-muted px-3 py-2 font-mono text-xs select-all" { (join_code) }
                    }
                }

                div class="cf-search-box" {
                    svg class="cf-search-icon h-3.5 w-3.5" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" {
                        circle cx="11" cy="11" r="8" {}
                        path d="m21 21-4.3-4.3" {}
                    }
                    input class="cf-search-input"
                          name="q"
                          placeholder="Search messages (FTS5)..."
                          hx-get=(format!("/web/search?room_id={room_id}"))
                          hx-trigger="input changed delay:200ms"
                          hx-target="#feed"
                          hx-swap="morph:innerHTML";
                }

                nav class="flex flex-1 flex-col gap-4 overflow-y-auto" aria-label="Rooms" {
                    div class="space-y-1" {
                        div class="cf-section-label" { "Rooms" }
                        div class="flex flex-col gap-0.5" {
                            @for r in &group_rooms {
                                @let link_cls = if r.id == room_id {
                                    "cf-room-link cf-room-active"
                                } else {
                                    "cf-room-link"
                                };
                                a class=(link_cls)
                                  href=(format!("/rooms/{}", r.id)) {
                                    span class="cf-room-prefix" aria-hidden="true" {
                                        @if r.kind == "closed" {
                                            svg class="h-3.5 w-3.5" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" {
                                                rect width="18" height="11" x="3" y="11" rx="2" ry="2" {}
                                                path d="M7 11V7a5 5 0 0 1 10 0v4" {}
                                            }
                                        } @else {
                                            "#"
                                        }
                                    }
                                    span class="truncate" { (r.name) }
                                }
                            }
                        }
                    }

                    div class="space-y-1" {
                        div class="cf-section-label" { "Direct" }
                        @if direct_rooms.is_empty() {
                            p class="px-2.5 py-1 text-xs text-muted-foreground" { "No direct rooms yet" }
                        } @else {
                            div class="flex flex-col gap-0.5" {
                                @for r in &direct_rooms {
                                    @let link_cls = if r.id == room_id {
                                        "cf-room-link cf-room-active"
                                    } else {
                                        "cf-room-link"
                                    };
                                    a class=(link_cls)
                                      href=(format!("/rooms/{}", r.id)) {
                                        span class="cf-room-prefix" aria-hidden="true" { "@" }
                                        span class="truncate" { (r.name) }
                                    }
                                }
                            }
                        }
                    }
                }

                form class="flex items-center gap-1.5" hx-post="/web/rooms" hx-swap="none" {
                    input class="cf-new-room-input" name="name" placeholder="+ New room..." required;
                    button class="cf-new-room-btn" type="submit" title="Create room" aria-label="Create room" { "+" }
                }

                @if let Some(ref join_code) = admin_join_code {
                    div class="cf-join-chip font-mono truncate" title=(join_code) { "Join: " (join_code) }
                }

                div class="cf-user-footer" {
                    div class="flex min-w-0 items-center gap-2" {
                        span class=(user_av_cls) aria-hidden="true" { (user_initials) }
                        div class="min-w-0" {
                            div class="truncate text-xs font-semibold" { (user_name) }
                            div class="truncate text-[11px] text-muted-foreground" { "@" (user_handle) " · " (user_role) }
                        }
                    }
                    button class="cf-signout-btn"
                           type="button"
                           hx-post="/web/sign-out"
                           hx-swap="none" { "Sign out" }
                }
            }
        }
    };

    let description = format!("Live room #{} in {account_name}.", active_room.name);
    Ok((
        jar,
        crate::discovered_slabs::_layout::page(
            &ctx,
            &format!("#{} · {}", active_room.name, account_name),
            Some(&description),
            body,
        ),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn room_shows_join_code_only_to_admins_and_escapes_boost_hx_vals() {
        let app = crate::test_app().await;

        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Campfire HQ",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let admin_cookie = setup_res.session_cookie().unwrap();
        let setup: Value = setup_res.json();
        let room_id = setup["general_room_id"].as_str().unwrap();
        let join_code = setup["join_code"].as_str().unwrap();

        let member_res = app
            .post_json(
                "/api/auth/sign-up",
                &json!({
                    "join_code": join_code,
                    "name": "Bob",
                    "handle": "bob",
                    "email": "bob@example.com",
                    "password": "password123"
                }),
            )
            .await;
        assert_eq!(member_res.status, StatusCode::CREATED);
        let member_cookie = member_res.session_cookie().unwrap();

        // Admin sees join_code
        let admin_page = app
            .get_with_cookie(&format!("/rooms/{room_id}"), &admin_cookie)
            .await;
        assert_eq!(admin_page.status, StatusCode::OK);
        assert!(admin_page.text().contains(join_code));

        // Regular member does NOT see join_code
        let member_page = app
            .get_with_cookie(&format!("/rooms/{room_id}"), &member_cookie)
            .await;
        assert_eq!(member_page.status, StatusCode::OK);
        assert!(
            !member_page.text().contains(join_code),
            "non-admin member must not see workspace join_code"
        );

        // Emoji containing quotes must be safely JSON-serialized inside hx-vals
        let msg: Value = app
            .post_json_with_cookie(
                &format!("/api/rooms/{room_id}/messages"),
                &admin_cookie,
                &json!({ "body": "Testing boost serialization" }),
            )
            .await
            .json();
        let msg_id = msg["id"].as_str().unwrap();

        let boost = app
            .post_json_with_cookie(
                &format!("/api/messages/{msg_id}/boosts"),
                &admin_cookie,
                &json!({ "emoji": r#"x","a":"b"# }),
            )
            .await;
        assert_eq!(boost.status, StatusCode::OK);

        let room_after = app
            .get_with_cookie(&format!("/rooms/{room_id}"), &admin_cookie)
            .await;
        assert_eq!(room_after.status, StatusCode::OK);
        let html = room_after.text();
        assert!(html.contains("data-theme=\"system\""));
        assert!(!html.contains("Toggle theme"));
        assert!(html.contains("cf-composer"));
        assert!(html.contains("cf-boost-pill"));
        assert!(
            html.contains(
                r#"hx-vals="{&quot;emoji&quot;:&quot;x\&quot;,\&quot;a\&quot;:\&quot;b&quot;}""#
            ),
            "expected properly JSON-escaped hx-vals in room HTML, got: {html}"
        );
    }
}
