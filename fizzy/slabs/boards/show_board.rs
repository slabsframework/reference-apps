use axum::{
    extract::{Path, State},
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::CookieJar;
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/boards/{board_id}", handle)
        .name("boards.show_board")
        .summary("Hypermedia SSR Kanban board using Tailwind v4 + Basecoat shadcn + HTMX SSE + Alpine.js")
        .public()
}

fn column_theme_classes(color: &str) -> (&'static str, &'static str, &'static str) {
    match color.trim().to_ascii_lowercase().as_str() {
        "#2563eb" | "#3b82f6" | "#7aa2f7" => ("col-accent-blue", "col-header-blue", "col-dot-blue"),
        "#d97706" | "#f59e0b" | "#e0af68" => {
            ("col-accent-amber", "col-header-amber", "col-dot-amber")
        }
        "#7c3aed" | "#8b5cf6" | "#bb9af7" => {
            ("col-accent-violet", "col-header-violet", "col-dot-violet")
        }
        "#059669" | "#10b981" | "#9ece6a" => (
            "col-accent-emerald",
            "col-header-emerald",
            "col-dot-emerald",
        ),
        "#e11d48" | "#ef4444" | "#f7768e" => ("col-accent-rose", "col-header-rose", "col-dot-rose"),
        _ => ("col-accent-slate", "col-header-slate", "col-dot-slate"),
    }
}

fn user_initials(name: &str) -> String {
    let out: String = name
        .split_whitespace()
        .filter_map(|word| word.chars().next())
        .take(2)
        .map(|ch| ch.to_ascii_uppercase())
        .collect();
    if out.is_empty() {
        "?".to_string()
    } else {
        out
    }
}

#[derive(sqlx::FromRow)]
struct BoardLink {
    id: String,
    name: String,
}

#[derive(sqlx::FromRow)]
struct ColRow {
    id: String,
    name: String,
    color: String,
}

#[derive(sqlx::FromRow)]
struct CardRow {
    id: String,
    column_id: Option<String>,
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
    Path(board_id): Path<String>,
) -> SlabResult<Response> {
    let Some(session) = ctx.auth.optional_session(&jar).await? else {
        return Ok(Redirect::to("/").into_response());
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

    let columns: Vec<ColRow> = sqlx::query_as(
        "SELECT id, name, color FROM columns WHERE board_id = ? ORDER BY position ASC, created_at ASC",
    )
    .bind(&board_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let cards: Vec<CardRow> = sqlx::query_as(
        "SELECT c.id, c.column_id, c.number, c.title,
                (g.id IS NOT NULL) AS is_golden,
                (SELECT COUNT(*) FROM steps s WHERE s.card_id = c.id) AS steps_total,
                (SELECT COUNT(*) FROM steps s WHERE s.card_id = c.id AND s.completed = 1) AS steps_done,
                (SELECT COUNT(*) FROM comments cm WHERE cm.card_id = c.id AND cm.is_system = 0) AS comments_count
         FROM cards c
         LEFT JOIN closures cl ON cl.card_id = c.id
         LEFT JOIN card_not_nows nn ON nn.card_id = c.id
         LEFT JOIN card_goldnesses g ON g.card_id = c.id
         WHERE c.board_id = ? AND c.status = 'published' AND cl.id IS NULL AND nn.id IS NULL
         ORDER BY c.last_active_at DESC, c.id DESC",
    )
    .bind(&board_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let initials = user_initials(&user_name);
    let triage_count = cards.iter().filter(|c| c.column_id.is_none()).count();

    let render_card = |c: &CardRow| -> Markup {
        maud! {
            article id=(format!("card-{}", c.id))
                    class=(if c.is_golden {
                        "fz-card fz-card-golden border-yellow-500/70"
                    } else {
                        "fz-card"
                    }) {
                div class="flex items-center justify-between gap-2" {
                    span class="fz-stamp" { "#" (c.number) }
                    @if c.is_golden {
                        span class="fz-gold-pill" title="Golden Ticket" { "★ Golden" }
                    }
                }
                div class="mt-2 text-[0.9375rem] font-medium leading-snug" {
                    button type="button"
                           class="text-left font-medium hover:underline cursor-pointer"
                           hx-get=(format!("/web/cards/{}", c.id))
                           hx-target="#card-dialog-body"
                           hx-swap="morph:innerHTML"
                           data-open-dialog="card-dialog" {
                        (c.title)
                    }
                }
                @if c.steps_total > 0 || c.comments_count > 0 {
                    div class="mt-2.5 flex flex-wrap items-center gap-1.5" {
                        @if c.steps_total > 0 {
                            span class=(if c.steps_done == c.steps_total {
                                "fz-meta-pill fz-meta-pill-done"
                            } else {
                                "fz-meta-pill"
                            }) {
                                "✓ " (c.steps_done) "/" (c.steps_total)
                            }
                        }
                        @if c.comments_count > 0 {
                            span class="fz-meta-pill" {
                                "💬 " (c.comments_count)
                            }
                        }
                    }
                }
                div class="fz-actions mt-3 flex flex-wrap items-center gap-1 border-t border-border/60 pt-2" {
                    @for col in &columns {
                        button type="button"
                               class="fz-action-pill"
                               hx-post=(format!("/web/cards/{}/triage", c.id))
                               hx-vals=(json!({ "column_id": col.id }).to_string())
                               hx-swap="none" {
                            "→ " (col.name)
                        }
                    }
                    button type="button"
                           class=(if c.is_golden {
                               "fz-action-pill fz-action-pill-gold-active"
                           } else {
                               "fz-action-pill fz-action-pill-gold"
                           })
                           title="Toggle Golden Ticket"
                           hx-post=(format!("/web/cards/{}/goldness", c.id))
                           hx-swap="none" { "★" }
                    button type="button"
                           class="fz-action-pill"
                           hx-post=(format!("/web/cards/{}/not-now", c.id))
                           hx-swap="none" { "Not Now" }
                    button type="button"
                           class="fz-action-pill fz-action-pill-done"
                           hx-post=(format!("/web/cards/{}/closure", c.id))
                           hx-swap="none" { "Done" }
                }
            }
        }
    };

    let body = maud! {
        div class="fz-canvas min-h-screen flex flex-col"
            x-data="{}"
            "@keydown.window"="if ($event.key === 'c' && !['INPUT','TEXTAREA','SELECT'].includes($event.target.tagName)) { $event.preventDefault(); $refs.newCard.focus(); }"
            hx-ext="sse"
            sse-connect=(format!("/boards/{board_id}/events")) {
            // Hidden SSE sink applies standard HTMX hx-swap-oob updates for live multi-user Kanban sync
            div class="hidden" sse-swap="board-oob" hx-swap="none" {}

            header class="fz-topbar flex flex-wrap items-center justify-between gap-3 px-5 py-3" {
                div class="flex flex-wrap items-center gap-3" {
                    a href=(format!("/boards/{board_id}")) class="flex items-center gap-2 font-bold tracking-tight text-base" {
                        span class="text-lg leading-none" aria-hidden="true" { "🫧" }
                        span { "Fizzy" }
                    }
                    span class="h-4 w-px bg-border" aria-hidden="true" {}
                    nav class="flex flex-wrap items-center gap-1.5" aria-label="Boards" {
                        @for b in &boards {
                            a class=(if b.id == board_id {
                                "fz-board-pill fz-board-pill-active"
                            } else {
                                "fz-board-pill"
                            })
                              href=(format!("/boards/{}", b.id)) { (b.name) }
                        }
                    }
                }
                div class="flex items-center gap-2 text-sm" {
                    @if ctx.config.env.is_dev_or_test() {
                        a class="fz-board-pill text-xs" href="/_slabs/manifest" target="_blank" { "Manifest" }
                        a class="fz-board-pill text-xs" href="/_slabs/mail" target="_blank" { "Dev Mail" }
                    }
                    button class="fz-board-pill text-xs cursor-pointer"
                           type="button"
                           popovertarget="fizzy-shortcuts-popover" { "? Keys" }
                    div class="fz-user-chip" title=(format!("{user_name} (@{user_handle})")) {
                        span class="fz-avatar" aria-hidden="true" { (initials) }
                        span class="hidden sm:inline font-medium" { (user_name) }
                    }
                }
            }

            div id="fizzy-shortcuts-popover"
                popover="auto"
                class="fz-popover max-w-xs w-72 p-4 space-y-2.5" {
                h3 class="text-sm font-bold tracking-tight" { "Keyboard Shortcuts" }
                div class="flex items-center justify-between text-xs text-muted-foreground" {
                    span { "Add a new card" }
                    kbd class="rounded-md border border-border bg-muted px-2 py-0.5 font-mono text-foreground" { "c" }
                }
                div class="flex items-center justify-between text-xs text-muted-foreground" {
                    span { "Close modal / popover" }
                    kbd class="rounded-md border border-border bg-muted px-2 py-0.5 font-mono text-foreground" { "Esc" }
                }
            }

            dialog id="card-dialog" class="fz-dialog" {
                div id="card-dialog-body" class="p-6" {
                    p class="text-sm text-muted-foreground" { "Loading card..." }
                }
            }

            div class="fz-toolbar flex flex-wrap items-center gap-2.5 px-5 py-3" {
                form class="flex flex-wrap items-center gap-2"
                     hx-get=(format!("/web/boards/{board_id}/cards"))
                     hx-trigger="change, input delay:200ms from:input"
                     hx-target="#board-columns"
                     hx-swap="morph:innerHTML" {
                    select name="state" class="fz-pill-select cursor-pointer" {
                        option value="open" { "Active Board" }
                        option value="awaiting_triage" { "Maybe? (Triage)" }
                        option value="not_now" { "Not Now" }
                        option value="closed" { "Done" }
                    }
                    input name="q" class="fz-pill-input w-52" placeholder="Search cards...";
                    input name="tag" class="fz-pill-input w-36" placeholder="# Tag...";
                }
                form class="fz-composer ml-auto"
                     hx-post=(format!("/web/boards/{board_id}/cards"))
                     hx-swap="none"
                     "hx-on::after-request"="this.reset()" {
                    input class="fz-composer-input"
                          name="title"
                          placeholder="Add a card... (press c)"
                          x-ref="newCard"
                          required;
                    button class="fz-btn-add" type="submit" { "+ Add a card" }
                }
            }

            main id="board-columns" class="fz-board flex-1" {
                section class="fz-col fz-col-triage" {
                    header class="fz-col-header fz-col-header-triage" {
                        div class="flex items-center gap-2" {
                            span class="font-bold text-sm tracking-tight" { "Maybe?" }
                            span class="text-xs text-muted-foreground" { "Triage" }
                        }
                        span class="fz-count-pill" { (triage_count) }
                    }
                    div id="col-triage-cards" class="fz-col-body" {
                        @for c in cards.iter().filter(|c| c.column_id.is_none()) {
                            (render_card(c))
                        }
                    }
                }
                @for col in &columns {
                    @let (accent_class, header_class, dot_class) = column_theme_classes(&col.color);
                    @let col_count = cards.iter().filter(|c| c.column_id.as_deref() == Some(col.id.as_str())).count();
                    @let is_done_col = col.name.eq_ignore_ascii_case("done");
                    section class=(if is_done_col {
                        format!("fz-col fz-col-done {accent_class}")
                    } else {
                        format!("fz-col {accent_class}")
                    }) {
                        header class=(format!("fz-col-header {header_class}")) {
                            div class="flex items-center gap-2 min-w-0" {
                                span class=(format!("col-dot {dot_class}")) aria-hidden="true" {}
                                h2 class="text-sm font-bold tracking-tight truncate" { (col.name) }
                            }
                            span class="fz-count-pill" { (col_count) }
                        }
                        div id=(format!("col-{}-cards", col.id)) class="fz-col-body" {
                            @for c in cards.iter().filter(|c| c.column_id.as_deref() == Some(col.id.as_str())) {
                                (render_card(c))
                            }
                        }
                    }
                }
            }

        }
    };

    let description = format!("Kanban board {} on Fizzy.", active.name);
    Ok(crate::discovered_slabs::_layout::page(
        &ctx,
        &format!("{} · Fizzy", active.name),
        Some(&description),
        body,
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
        let html = page.text();
        assert!(html.contains("Product · Fizzy"));
        assert!(html.contains("Ship board SSR"));
        assert!(html.contains("Up Next"));
    }
}
