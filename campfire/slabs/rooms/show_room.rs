use axum::{
    extract::{Path, State},
    http::header,
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;
use std::collections::HashMap;

use crate::discovered_slabs::{_icons, _layout};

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
    user_id: Option<String>,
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
        return Ok(Redirect::to(crate::routes::rooms::show_home()).into_response());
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

    let admin_join_code = (user_role == "admin").then_some(raw_join_code);

    let rooms: Vec<RoomLink> = sqlx::query_as(
        "SELECT r.id, r.name, r.kind
         FROM rooms r
         JOIN users u ON u.id = ?
         LEFT JOIN memberships m ON m.room_id = r.id AND m.user_id = u.id
         WHERE r.account_id = u.account_id
           AND (r.kind = 'open' OR m.id IS NOT NULL)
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
        "SELECT id, user_id, author_name, body, attachment_blob_id, created_at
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
        let mut qb: QueryBuilder<sqlx::Sqlite> = QueryBuilder::new(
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
        "cf-avatar cf-avatar-md {}",
        _layout::avatar_class(&user_name)
    );
    let user_initials = _layout::initials(&user_name);
    let member_label = if member_count == 1 {
        "1 member".to_string()
    } else {
        format!("{member_count} members")
    };
    let room_kind_label = match active_room.kind.as_str() {
        "closed" => "Private room",
        "direct" => "Direct conversation",
        _ => "Open room",
    };

    let mut rendered_messages: Vec<Markup> = Vec::with_capacity(messages.len());
    let mut prev_day: Option<&str> = None;
    let mut prev_author: Option<&str> = None;

    for m in &messages {
        let cur_day = _layout::day_key(&m.created_at);
        let day_changed = cur_day.is_some() && cur_day != prev_day;
        let day_label = day_changed
            .then(|| cur_day.map(_layout::format_day_label))
            .flatten();
        let author_key = m.user_id.as_deref().unwrap_or(m.author_name.as_str());
        let is_threaded = !day_changed && prev_author == Some(author_key);
        let is_me = m.user_id.as_deref() == Some(session.user_id.as_str());
        let msg_boosts = boosts_by_msg.get(&m.id).map(Vec::as_slice).unwrap_or(&[]);

        rendered_messages.push(_layout::render_message(&_layout::MessageView {
            id: &m.id,
            author_id: m.user_id.as_deref(),
            author_name: &m.author_name,
            body: &m.body,
            created_at: &m.created_at,
            attachment_blob_id: m.attachment_blob_id.as_deref(),
            boosts: Some(msg_boosts),
            is_me,
            is_threaded,
            day_separator: day_label.as_deref(),
        }));

        if cur_day.is_some() {
            prev_day = cur_day;
        }
        prev_author = Some(author_key);
    }

    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let room_topic = format!("room:{room_id}");
    let online_presence = ctx.realtime.list_presence(&room_topic);
    let online_count = online_presence.len();

    let body = maud! {
        div class="cf-app"
            x-data="{ sidebarOpen: false }"
            "@cf:open-sidebar.window"="sidebarOpen = true" {
            nav id="nav" class="cf-nav" aria-label="Current room" {
                span class="cf-btn cf-btn-reversed cf-btn-faux cf-room-current" {
                    h1 class="cf-room-title" {
                        @if active_room.kind == "closed" {
                            (_icons::key("cf-icon-sm"))
                        }
                        span class="truncate" { (active_room.name) }
                    }
                }
                div class="cf-nav-tools" {
                    button class="cf-btn cf-btn-circle"
                           type="button"
                           popovertarget="campfire-room-info-popover"
                           title="Room details"
                           aria-label="Room details" {
                        (_icons::menu_dots_horizontal("cf-icon"))
                    }
                    span class="cf-btn cf-btn-faux cf-live-pill"
                         data-room-presence=(online_count) {
                        span class="cf-live-dot" aria-hidden="true" {}
                        @if online_count > 0 {
                            span { (member_label) " · " (online_count) " online" }
                        } @else {
                            span { (member_label) " · Live" }
                        }
                    }
                }
                button class="cf-btn cf-btn-circle cf-mobile-toggle"
                       type="button"
                       title="Rooms & search"
                       aria-label="Open sidebar"
                       "@click"="sidebarOpen = !sidebarOpen" {
                    (_icons::menu("cf-icon"))
                }
            }

            a id="app-logo"
              class="cf-app-logo"
              href=(crate::routes::rooms::show_home())
              title=(format!("{account_name} · Campfire"))
              aria-label=(format!("{account_name} · Campfire")) {
                (_layout::flame_badge(false))
            }

            main id="main-content"
                 class="cf-main"
                 hx-ext="sse"
                 sse-connect=(crate::routes::realtime::room_sse(&room_id)) {
                // Hidden listener receives HTMX OOB swaps for live boost updates
                div class="hidden" sse-swap="boost-updated" hx-swap="none" {}

                (_layout::flash_toast(flash.as_ref()))

                section id="feed"
                        class="cf-feed"
                        data-current-user-id=(session.user_id)
                        sse-swap="message-created"
                        hx-swap="beforeend" {
                    div class="cf-room-intro" {
                        p class="cf-room-intro-title" {
                            (room_kind_label) " · " (active_room.name)
                        }
                        p class="cf-room-intro-sub" {
                            "Messages stream live over SSE. Mention teammates with @handle or react with emoji boosts."
                        }
                    }
                    @for msg_markup in &rendered_messages {
                        (msg_markup)
                    }
                }

                footer id="footer" class="cf-footer" {
                    div class="cf-composer-bar" {
                        button class="cf-btn cf-btn-circle cf-composer-search-btn"
                               type="button"
                               data-focus-search=""
                               title="Search messages"
                               aria-label="Search messages" {
                            (_icons::search("cf-icon"))
                        }
                        form class="cf-composer"
                             method="post"
                             action=(crate::routes::web::post_message_form(&room_id))
                             hx-post=(crate::routes::web::post_message_form(&room_id))
                             hx-swap="none"
                             "hx-on::after-request"="if(event.detail.successful) this.reset()" {
                            (_icons::messages_outlined("cf-composer-hint"))
                            input class="cf-composer-input"
                                  name="body"
                                  aria-label=(format!("Write a message in {}", active_room.name))
                                  placeholder=(format!("Write a message in {} (mention @handle)...", active_room.name))
                                  autocomplete="off"
                                  required;
                            button class="cf-btn cf-btn-borderless cf-btn-circle cf-composer-attach"
                                   type="button"
                                   popovertarget="campfire-attach-popover"
                                   title="Attach a file"
                                   aria-label="Attach a file" {
                                (_icons::attachment("cf-icon"))
                            }
                            button class="cf-btn cf-btn-reversed cf-btn-circle cf-send-btn"
                                   type="submit"
                                   title="Send message"
                                   aria-label="Send message" {
                                (_icons::arrow_up("cf-icon-sm"))
                            }
                        }
                    }
                }

                div id="campfire-room-info-popover"
                    popover="auto"
                    class="cf-popover space-y-2.5" {
                    h3 class="text-sm font-bold" { (active_room.name) }
                    p class="text-xs text-muted-foreground leading-relaxed" {
                        (room_kind_label) " in " (account_name) " · " (member_label) " · Live SSE connected."
                    }
                    @if !online_presence.is_empty() {
                        div class="space-y-1.5 pt-1" data-room-online-list="" {
                            p class="text-xs font-semibold" { "Online now (" (online_count) ")" }
                            ul class="flex flex-wrap gap-1.5" {
                                @for entry in &online_presence {
                                    @let display_name = entry
                                        .meta
                                        .get("name")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or(&entry.key);
                                    li class="cf-boost-pill" { (display_name) }
                                }
                            }
                        }
                    }
                }

                div id="campfire-attach-popover"
                    popover="auto"
                    class="cf-popover space-y-2.5" {
                    h3 class="text-sm font-bold" { "File attachments" }
                    p class="text-xs text-muted-foreground leading-relaxed" {
                        "Upload files via multipart POST to "
                        code class="font-mono" { (crate::routes::uploads::upload_file()) }
                        " and pass the returned blob ID in "
                        code class="font-mono" { "attachment_blob_id" }
                        ". Attachments render right inline as downloadable chips."
                    }
                }

                @if let Some(ref join_code) = admin_join_code {
                    div id="campfire-info-popover"
                        popover="auto"
                        class="cf-popover space-y-2.5" {
                        h3 class="text-sm font-bold" { "Workspace Invite" }
                        p class="text-xs text-muted-foreground" {
                            "Share this join code with teammates joining " (account_name) ":"
                        }
                        code class="cf-code-box" { (join_code) }
                    }
                }
            }

            div ":class"="sidebarOpen ? 'cf-sidebar-backdrop cf-backdrop-open' : 'cf-sidebar-backdrop'"
                "@click"="sidebarOpen = false" {}

            aside id="sidebar"
                  ":class"="sidebarOpen ? 'cf-sidebar cf-sidebar-open' : 'cf-sidebar'" {
                div class="cf-sidebar-scroll" {
                    div class="cf-sidebar-mobile-bar" {
                        div class="flex items-center gap-2 min-w-0" {
                            (_layout::flame_badge(false))
                            strong class="truncate text-sm font-bold" { (account_name) }
                        }
                        button class="cf-btn cf-btn-circle cf-btn-sm"
                               type="button"
                               title="Close sidebar"
                               aria-label="Close sidebar"
                               "@click"="sidebarOpen = false" {
                            (_icons::remove("cf-icon-sm"))
                        }
                    }

                    @if !direct_rooms.is_empty() {
                        div class="cf-directs" aria-label="Direct messages" {
                            @for r in &direct_rooms {
                                @let is_active = r.id == room_id;
                                @let item_cls = if is_active {
                                    "cf-direct-item cf-direct-active"
                                } else {
                                    "cf-direct-item"
                                };
                                @let av_cls = format!("cf-avatar cf-avatar-lg {}", _layout::avatar_class(&r.name));
                                a class=(item_cls) href=(crate::routes::rooms::show_room(&r.id)) {
                                    span class=(av_cls) aria-hidden="true" { (_layout::initials(&r.name)) }
                                    span class="cf-direct-name" { (r.name) }
                                }
                            }
                        }
                    }

                    div class="cf-search-wrap" {
                        label class="cf-input-actor cf-search-pill" {
                            (_icons::search("cf-input-actor-icon"))
                            input id="cf-sidebar-search"
                                  class="cf-input"
                                  type="search"
                                  name="q"
                                  aria-label="Search messages"
                                  placeholder="Search messages..."
                                  hx-get=(format!("{}?room_id={room_id}", crate::routes::web::search_messages_fragment()))
                                  hx-trigger="input changed delay:200ms, search, slabs:sse-restored from:#main-content"
                                  hx-target="#feed"
                                  hx-swap="morph:innerHTML";
                        }
                    }

                    nav class="cf-rooms" aria-label="Rooms" {
                        @for r in &group_rooms {
                            @let pill_cls = if r.id == room_id {
                                "cf-btn cf-btn-reversed cf-room-pill"
                            } else {
                                "cf-btn cf-room-pill"
                            };
                            a class=(pill_cls) href=(crate::routes::rooms::show_room(&r.id)) {
                                @if r.kind == "closed" {
                                    (_icons::key("cf-icon-sm"))
                                }
                                span class="cf-room-pill-label" { (r.name) }
                            }
                        }
                    }

                    div class="cf-new-room-wrap" x-data="{ addingRoom: false }" {
                        button class="cf-btn cf-btn-circle cf-btn-sm"
                               type="button"
                               x-show="!addingRoom"
                               "@click"="addingRoom = true; $nextTick(() => $refs.newRoomInput.focus())"
                               title="New room"
                               aria-label="New room" {
                            (_icons::add("cf-icon-sm"))
                        }
                        form class="cf-new-room-form"
                             x-show="addingRoom"
                             x-cloak=""
                             method="post"
                             action=(crate::routes::web::create_room_form())
                             hx-post=(crate::routes::web::create_room_form())
                             hx-target="#new-room-error"
                             hx-swap="innerHTML"
                             "@keydown.escape.prevent"="addingRoom = false" {
                            input class="cf-input"
                                  x-ref="newRoomInput"
                                  name="name"
                                  aria-label="New room name"
                                  placeholder="New room name..."
                                  required;
                            button class="cf-btn cf-btn-reversed cf-btn-circle cf-btn-sm"
                                   type="submit"
                                   title="Create room"
                                   aria-label="Create room" {
                                (_icons::arrow_right("cf-icon-sm"))
                            }
                        }
                        div id="new-room-error" class="cf-auth-error text-left" x-show="addingRoom" x-cloak="" {}
                    }

                    @if let Some(ref join_code) = admin_join_code {
                        div class="cf-join-chip" title=(join_code) { "Join: " (join_code) }
                    }
                }

                div class="cf-sidebar-tools" {
                    div class="cf-user-chip" {
                        span class=(user_av_cls) aria-hidden="true" { (user_initials) }
                        div class="min-w-0" {
                            div class="cf-user-name" { (user_name) }
                            div class="cf-user-handle" { "@" (user_handle) " · " (user_role) }
                        }
                    }
                    div class="cf-sidebar-tool-actions" {
                        @if admin_join_code.is_some() {
                            button class="cf-btn cf-btn-circle cf-btn-sm"
                                   type="button"
                                   popovertarget="campfire-info-popover"
                                   title="Workspace invite code"
                                   aria-label="Workspace invite code" {
                                (_icons::settings("cf-icon-sm"))
                            }
                        }
                        form class="inline-flex"
                             method="post"
                             action=(crate::routes::web::sign_out_form())
                             hx-post=(crate::routes::web::sign_out_form())
                             hx-swap="none" {
                            button class="cf-btn cf-btn-circle cf-btn-sm"
                                   type="submit"
                                   title="Sign out"
                                   aria-label="Sign out" {
                                (_icons::logout("cf-icon-sm"))
                            }
                        }
                    }
                }
            }
        }
    };

    let description = format!("Live room {} in {account_name}.", active_room.name);
    Ok((
        jar,
        [(header::CACHE_CONTROL, "private, no-store")],
        _layout::page(
            &ctx,
            &format!("{} · {}", active_room.name, account_name),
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
        assert_eq!(
            admin_page.headers[axum::http::header::CACHE_CONTROL],
            "private, no-store"
        );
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
        // History restores reconnect the room and refresh only the feed.
        assert_eq!(html.matches("sse-connect=").count(), 1);
        assert!(html.contains(&format!(r#"sse-connect="/rooms/{room_id}/events""#)));
        assert!(html.contains(r#"sse-swap="message-created""#));
        assert!(html.contains(r#"sse-swap="boost-updated""#));
        assert!(html.contains(r##"slabs:sse-restored from:#main-content" hx-target="#feed""##));
        assert!(html.contains("cf-composer"));
        assert!(html.contains("cf-boost-pill"));
        assert!(html.contains("cf-room-current"));
        assert!(html.contains("cf-msg cf-msg-me"));
        assert!(html.contains("cf-day-sep"));
        assert!(html.contains("cf-room-pill"));
        assert!(
            html.contains(
                r#"hx-vals="{&quot;emoji&quot;:&quot;x\&quot;,\&quot;a\&quot;:\&quot;b&quot;}""#
            ),
            "expected properly JSON-escaped hx-vals in room HTML, got: {html}"
        );

        // Regular member sees Alice's message as another user's bubble (not cf-msg-me)
        let member_after = app
            .get_with_cookie(&format!("/rooms/{room_id}"), &member_cookie)
            .await;
        assert_eq!(member_after.status, StatusCode::OK);
        let member_html = member_after.text();
        assert!(member_html.contains("Testing boost serialization"));
        assert!(!member_html.contains("cf-msg cf-msg-me"));
        assert!(member_html.contains("hx-target=\"#new-room-error\""));
        assert!(member_html.contains("id=\"new-room-error\""));
        assert!(member_html.contains("if(event.detail.successful) this.reset()"));

        // Demoting admin in users.role immediately hides join_code even with an existing admin session cookie.
        let admin_id = setup["admin_user_id"].as_str().unwrap();
        sqlx::query("UPDATE users SET role = 'member' WHERE id = ?")
            .bind(admin_id)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        let demoted_page = app
            .get_with_cookie(&format!("/rooms/{room_id}"), &admin_cookie)
            .await;
        assert_eq!(demoted_page.status, StatusCode::OK);
        assert!(
            !demoted_page.text().contains(join_code),
            "demoted admin must not see workspace join_code from stale session.role"
        );
    }
}
