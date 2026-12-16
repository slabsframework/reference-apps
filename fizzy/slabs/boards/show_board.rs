use axum::{
    extract::{Path, State},
    http::header,
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_board_ui::{
    render_board_columns_stage, user_initials, CardSummary, ColInfo,
};
use crate::discovered_slabs::_icons as icons;

pub fn slab() -> SlabDef {
    SlabDef::get("/boards/{board_id}", handle)
        .name("boards.show_board")
        .summary("Hypermedia SSR Kanban board using Tailwind v4 + Basecoat shadcn + HTMX SSE + Alpine.js")
        .public()
}

#[derive(sqlx::FromRow)]
struct BoardLink {
    id: String,
    name: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(board_id): Path<String>,
) -> SlabResult<Response> {
    let Some(session) = ctx.auth.optional_session(&jar).await? else {
        return Ok(Redirect::to(crate::routes::boards::show_home()).into_response());
    };

    let (user_name, user_handle): (String, String) =
        sqlx::query_as("SELECT name, handle FROM users WHERE id = ?")
            .bind(&session.user_id)
            .fetch_one(ctx.db.reader())
            .await?;

    let boards: Vec<BoardLink> = sqlx::query_as(
        "SELECT b.id, b.name FROM boards b
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)
         ORDER BY b.created_at ASC",
    )
    .bind(&session.user_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let active = boards
        .iter()
        .find(|b| b.id == board_id)
        .ok_or_else(|| SlabError::forbidden("board not found or no access"))?;

    let columns: Vec<ColInfo> = sqlx::query_as(
        "SELECT id, name, color FROM columns WHERE board_id = ? ORDER BY position ASC, created_at ASC",
    )
    .bind(&board_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let all_cards: Vec<CardSummary> = sqlx::query_as(
        "SELECT c.id, c.column_id, c.number, c.title,
                cu.name AS creator_name,
                c.created_at, c.last_active_at,
                COALESCE((SELECT GROUP_CONCAT(t.title, ', ') FROM taggings tg JOIN tags t ON t.id = tg.tag_id WHERE tg.card_id = c.id), '') AS tags_csv,
                COALESCE((SELECT GROUP_CONCAT(au.name, ', ') FROM assignments asg JOIN users au ON au.id = asg.assignee_id WHERE asg.card_id = c.id), '') AS assignees_csv,
                (g.id IS NOT NULL) AS is_golden,
                (cl.id IS NOT NULL) AS is_closed,
                cl.created_at AS closed_at,
                clu.name AS closed_by_name,
                (nn.id IS NOT NULL) AS is_postponed,
                nn.created_at AS postponed_at,
                nnu.name AS postponed_by_name,
                (SELECT COUNT(*) FROM steps s WHERE s.card_id = c.id) AS steps_total,
                (SELECT COUNT(*) FROM steps s WHERE s.card_id = c.id AND s.completed = 1) AS steps_done,
                (SELECT COUNT(*) FROM comments cm WHERE cm.card_id = c.id AND cm.is_system = 0) AS comments_count
         FROM cards c
         LEFT JOIN users cu ON cu.id = c.creator_id
         LEFT JOIN closures cl ON cl.card_id = c.id
         LEFT JOIN users clu ON clu.id = cl.user_id
         LEFT JOIN card_not_nows nn ON nn.card_id = c.id
         LEFT JOIN users nnu ON nnu.id = nn.user_id
         LEFT JOIN card_goldnesses g ON g.card_id = c.id
         WHERE c.board_id = ? AND c.status = 'published'
         ORDER BY c.last_active_at DESC, c.id DESC",
    )
    .bind(&board_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let mut open_cards = Vec::new();
    let mut not_now_cards = Vec::new();
    let mut closed_cards = Vec::new();

    for card in all_cards {
        if card.is_closed {
            closed_cards.push(card);
        } else if card.is_postponed {
            not_now_cards.push(card);
        } else {
            open_cards.push(card);
        }
    }

    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let initials = user_initials(&user_name);
    let icon_url = ctx.assets.url("icon.svg");

    let body = maud! {
        div class="fz-canvas min-h-screen flex flex-col"
            x-data="{}"
            "@keydown.window"="if ($event.key === 'c' && !$event.metaKey && !$event.ctrlKey && !$event.altKey && !['INPUT','TEXTAREA','SELECT'].includes($event.target.tagName) && !$event.target.isContentEditable && !document.querySelector('dialog[open]')) { $event.preventDefault(); $refs.newCard.focus(); }"
            hx-ext="sse"
            sse-connect=(crate::routes::boards::board_sse(&board_id)) {
            // Hidden SSE sink applies standard HTMX hx-swap-oob updates for live multi-user Kanban sync
            div class="hidden" sse-swap="board-oob" hx-swap="none" {}

            header class="fz-topbar" {
                div class="flex flex-wrap items-center gap-2.5" {
                    a href=(crate::routes::boards::show_board(&board_id)) class="flex items-center gap-2 font-black tracking-tight text-base" {
                        span class="fz-brand-mark" aria-hidden="true" {
                            img src=(icon_url) alt="" class="w-full h-full";
                        }
                        span { "Fizzy" }
                    }
                    nav class="flex flex-wrap items-center gap-1.5" aria-label="Boards" {
                        @for b in &boards {
                            a class=(if b.id == board_id {
                                "fz-board-pill fz-board-pill-active"
                            } else {
                                "fz-board-pill"
                            })
                              href=(crate::routes::boards::show_board(&b.id)) {
                                (icons::board("opacity-75"))
                                span { (b.name) }
                            }
                        }
                    }
                }

                div class="flex items-center gap-1.5 text-sm" {
                    @if ctx.config.env.is_dev_or_test() {
                        a class="fz-board-pill" href="/_slabs/manifest" target="_blank" { "Manifest" }
                        a class="fz-board-pill" href="/_slabs/mail" target="_blank" { "Dev Mail" }
                    }
                    button class="fz-board-pill"
                           type="button"
                           title="Keyboard shortcuts"
                           popovertarget="fizzy-shortcuts-popover" { "?" }
                    div class="fz-user-chip" title=(format!("{user_name} (@{user_handle})")) {
                        span class="fz-avatar" aria-hidden="true" { (initials) }
                        span class="hidden sm:inline" { (user_name) }
                    }
                    form method="post" action=(crate::routes::web::sign_out_form()) hx-post=(crate::routes::web::sign_out_form()) {
                        button class="fz-board-pill" type="submit" title="Sign out" aria-label="Sign out" {
                            (icons::logout(""))
                        }
                    }
                }
            }

            // Signature Fizzy centered heavy board title flanked by fading hairlines
            section class="fz-board-header" {
                h1 class="fz-board-title fz-divider fz-divider-fade" {
                    span { (active.name) }
                }
            }

            // Centered pill filter bar + inline quick-add composer
            section class="fz-filters-bar" aria-label="Filter and add cards" {
                form id="board-filter-form"
                     class="fz-filter-group"
                     hx-get=(crate::routes::web::filter_board_fragment(&board_id))
                     hx-trigger="change, input delay:200ms from:input, slabs:sse-restored from:closest .fz-canvas"
                     hx-target="#board-columns"
                     hx-swap="morph:innerHTML" {
                    label class="fz-search-wrap" {
                        (icons::search("opacity-70"))
                        input name="q"
                              class="fz-search-input"
                              placeholder="Search cards…";
                    }
                    select name="state" class="fz-pill-select" aria-label="Card status" {
                        option value="open" { "Active Board" }
                        option value="awaiting_triage" { "Maybe? (Triage)" }
                        option value="not_now" { "Not Now" }
                        option value="closed" { "Done" }
                    }
                    label class="fz-search-wrap" {
                        (icons::tag_outline("opacity-70"))
                        input name="tag"
                              class="fz-search-input w-24"
                              placeholder="Tag…";
                    }
                    button type="reset"
                           class="fz-btn fz-btn-plain text-xs"
                           hx-get=(format!("{}?state=open", crate::routes::web::filter_board_fragment(&board_id)))
                           hx-target="#board-columns"
                           hx-swap="morph:innerHTML" {
                        "Clear"
                    }
                }

                form class="fz-composer"
                     method="post"
                     action=(crate::routes::web::create_card_form(&board_id))
                     hx-post=(crate::routes::web::create_card_form(&board_id))
                     hx-swap="none"
                     "hx-on::after-request"="if (event.detail.successful) this.reset()" {
                    input class="fz-composer-input"
                          name="title"
                          placeholder="Add a card… (press c)"
                          x-ref="newCard"
                          required;
                    button class="fz-btn fz-btn-link text-xs" type="submit" {
                        (icons::add(""))
                        span { "Add card" }
                    }
                }
            }
            div id="board-form-error" class="mx-auto max-w-[var(--main-width)] px-[var(--main-padding)] pb-2 text-center text-xs font-semibold text-destructive empty:hidden" role="alert" {}

            div id="fizzy-shortcuts-popover"
                popover="auto"
                class="fz-popover space-y-2.5" {
                h3 class="text-sm font-black tracking-tight" { "Keyboard Shortcuts" }
                div class="flex items-center justify-between text-xs text-muted-foreground" {
                    span { "Add a new card" }
                    kbd class="fz-kbd" { "c" }
                }
                div class="flex items-center justify-between text-xs text-muted-foreground" {
                    span { "Close modal / popover" }
                    kbd class="fz-kbd" { "Esc" }
                }
            }

            dialog id="card-dialog" class="fz-dialog" aria-label="Card details" {
                div id="card-dialog-body" {
                    p class="p-6 text-sm text-muted-foreground" { "Loading card…" }
                }
            }

            main id="board-columns" class="fz-board-stage flex-1" {
                (render_board_columns_stage(
                    &board_id,
                    &active.name,
                    &columns,
                    &open_cards,
                    &not_now_cards,
                    &closed_cards,
                ))
            }
        }
    };

    let description = format!("Kanban board {} on Fizzy.", active.name);
    Ok((
        jar,
        [(header::CACHE_CONTROL, "private, no-store")],
        crate::discovered_slabs::_layout::page(
            &ctx,
            &format!("{} · Fizzy", active.name),
            Some(&description),
            flash.as_ref(),
            body,
        ),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use axum::http::{header, StatusCode};
    use serde_json::{json, Value};

    #[tokio::test]
    async fn renders_board_html_redirects_guests_and_blocks_inaccessible_boards() {
        let app = crate::test_app().await;

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "show@example.com" }),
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
                &json!({ "email": "show@example.com", "code": code, "name": "Show" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let user: Value = auth_res.json();
        let board_id = user["default_board_id"].as_str().unwrap();

        let guest = app.get(&format!("/boards/{board_id}")).await;
        assert_eq!(guest.status, StatusCode::SEE_OTHER);
        assert_eq!(guest.headers.get(header::LOCATION).unwrap(), "/");

        let denied = app.get_with_cookie("/boards/brd_missing", &cookie).await;
        assert_eq!(denied.status, StatusCode::FORBIDDEN);

        app.post_json_with_cookie(
            &format!("/api/boards/{board_id}/cards"),
            &cookie,
            &json!({ "title": "Ship board SSR" }),
        )
        .await;

        let page = app
            .get_with_cookie(&format!("/boards/{board_id}"), &cookie)
            .await;
        assert_eq!(page.status, StatusCode::OK);
        assert_eq!(page.headers[header::CACHE_CONTROL], "private, no-store");
        let html = page.text();
        assert!(html.contains("slabs:sse-restored from:closest .fz-canvas"));
        assert!(html.contains("Product · Fizzy"));
        assert!(html.contains(r#"<meta name="robots" content="noindex, nofollow">"#));
        assert!(html.contains("Ship board SSR"));
        assert!(html.contains("Up Next"));
        assert!(html.contains(r#"id="card-dialog" class="fz-dialog" aria-label="Card details""#));
        assert!(html.contains(r#"id="board-form-error""#));
        assert!(html.contains("!$event.metaKey &amp;&amp; !$event.ctrlKey"));
        assert!(html.contains(r#"rel="manifest" href="/manifest.webmanifest""#));
    }
}
