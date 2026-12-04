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

fn safe_column_accent_class(color: &str) -> &'static str {
    match color.trim().to_ascii_lowercase().as_str() {
        "#3b82f6" | "#7aa2f7" => "col-accent-blue",
        "#f59e0b" | "#e0af68" => "col-accent-amber",
        "#8b5cf6" | "#bb9af7" => "col-accent-violet",
        "#10b981" | "#9ece6a" => "col-accent-emerald",
        "#ef4444" | "#f7768e" => "col-accent-rose",
        _ => "col-accent-slate",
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

    let render_card = |c: &CardRow| -> Markup {
        maud! {
            article id=(format!("card-{}", c.id))
                    class=(if c.is_golden {
                        "rounded-lg border border-yellow-500/70 bg-background p-3 space-y-2 shadow-xs"
                    } else {
                        "rounded-lg border border-border bg-background p-3 space-y-2 shadow-xs"
                    }) {
                div class="text-sm leading-snug" {
                    span class="font-mono text-xs text-muted-foreground mr-1.5" { "#" (c.number) }
                    button type="button"
                           class="text-left font-medium hover:underline cursor-pointer"
                           hx-get=(format!("/web/cards/{}", c.id))
                           hx-target="#card-dialog-body"
                           hx-swap="morph:innerHTML"
                           data-open-dialog="card-dialog" {
                        (c.title)
                    }
                    @if c.is_golden { " ⭐" }
                }
                div class="text-xs text-muted-foreground" {
                    "Steps: " (c.steps_done) "/" (c.steps_total) " · Comments: " (c.comments_count)
                }
                div class="flex flex-wrap gap-1" {
                    @for col in &columns {
                        button class="badge-outline cursor-pointer hover:bg-accent"
                               hx-post=(format!("/web/cards/{}/triage", c.id))
                               hx-vals=(json!({ "column_id": col.id }).to_string())
                               hx-swap="none" {
                            "→ " (col.name)
                        }
                    }
                    button class="badge-outline cursor-pointer hover:bg-accent"
                           hx-post=(format!("/web/cards/{}/goldness", c.id))
                           hx-swap="none" { "⭐" }
                    button class="badge-outline cursor-pointer hover:bg-accent"
                           hx-post=(format!("/web/cards/{}/not-now", c.id))
                           hx-swap="none" { "Not Now" }
                    button class="badge-outline cursor-pointer hover:bg-accent"
                           hx-post=(format!("/web/cards/{}/closure", c.id))
                           hx-swap="none" { "Done" }
                }
            }
        }
    };

    let body = maud! {
        div class="min-h-screen flex flex-col bg-background text-foreground"
            x-data="{}"
            "@keydown.window"="if ($event.key === 'c' && !['INPUT','TEXTAREA','SELECT'].includes($event.target.tagName)) { $event.preventDefault(); $refs.newCard.focus(); }"
            hx-ext="sse"
            sse-connect=(format!("/boards/{board_id}/events")) {
            // Hidden SSE sink applies standard HTMX hx-swap-oob updates for live multi-user Kanban sync
            div class="hidden" sse-swap="board-oob" hx-swap="none" {}

            header class="flex items-center justify-between gap-4 border-b border-border bg-card px-5 py-3" {
                div class="flex items-center gap-3" {
                    strong class="text-base font-semibold tracking-tight" { "🫧 Fizzy on Slabs" }
                    nav class="flex items-center gap-1.5" {
                        @for b in &boards {
                            a class=(if b.id == board_id { "badge" } else { "badge-outline hover:bg-accent" })
                              href=(format!("/boards/{}", b.id)) { (b.name) }
                        }
                    }
                }
                div class="flex items-center gap-2 text-sm" {
                    span class="text-muted-foreground" { (user_name) " (@" (user_handle) ")" }
                    button class="badge-outline cursor-pointer hover:bg-accent"
                           type="button"
                           popovertarget="fizzy-shortcuts-popover" { "? Keys" }
                    @if ctx.config.env.is_dev_or_test() {
                        a class="badge-outline hover:bg-accent" href="/_slabs/manifest" target="_blank" { "Manifest" }
                        a class="badge-outline hover:bg-accent" href="/_slabs/mail" target="_blank" { "Dev Mail" }
                    }
                    button class="btn-sm-ghost"
                           type="button"
                           "@click"="document.documentElement.classList.toggle('dark')" { "◐" }
                }
            }

            div id="fizzy-shortcuts-popover"
                popover="auto"
                class="card m-auto max-w-xs p-4 space-y-2 shadow-lg" {
                h3 class="text-sm font-semibold" { "Keyboard Shortcuts" }
                div class="flex justify-between text-xs text-muted-foreground" {
                    span { "New card" }
                    kbd class="rounded border border-border px-1.5 py-0.5 font-mono" { "c" }
                }
                div class="flex justify-between text-xs text-muted-foreground" {
                    span { "Close modal / popover" }
                    kbd class="rounded border border-border px-1.5 py-0.5 font-mono" { "Esc" }
                }
            }

            dialog id="card-dialog" class="dialog max-w-lg w-full rounded-xl border border-border bg-card p-0 text-foreground backdrop:bg-black/60" {
                div id="card-dialog-body" class="p-6" {
                    p class="text-sm text-muted-foreground" { "Loading card..." }
                }
            }

            div class="flex flex-wrap items-center gap-2 border-b border-border px-5 py-3" {
                form class="flex flex-wrap items-center gap-2"
                     hx-get=(format!("/web/boards/{board_id}/cards"))
                     hx-trigger="change, input delay:200ms from:input"
                     hx-target="#board-columns"
                     hx-swap="morph:innerHTML" {
                    select name="state" class="select w-auto text-sm" {
                        option value="open" { "Active" }
                        option value="awaiting_triage" { "Awaiting Triage" }
                        option value="not_now" { "Not Now" }
                        option value="closed" { "Closed" }
                    }
                    input name="q" class="input w-56 text-sm" placeholder="FTS5 search...";
                    input name="tag" class="input w-36 text-sm" placeholder="Tag...";
                }
                form class="ml-auto flex items-center gap-2"
                     hx-post=(format!("/web/boards/{board_id}/cards"))
                     hx-swap="none"
                     "hx-on::after-request"="this.reset()" {
                    input class="input w-64 text-sm" name="title" placeholder="New card (press c)..." x-ref="newCard" required;
                    button class="btn-sm" type="submit" { "+ Card" }
                }
            }

            main id="board-columns" class="flex flex-1 items-start gap-4 overflow-x-auto p-5" {
                section class="card w-80 shrink-0 p-3 space-y-3" {
                    h2 class="text-sm font-semibold text-muted-foreground" { "Awaiting Triage" }
                    div id="col-triage-cards" class="flex flex-col gap-2" {
                        @for c in cards.iter().filter(|c| c.column_id.is_none()) {
                            (render_card(c))
                        }
                    }
                }
                @for col in &columns {
                    section class=(format!("card w-80 shrink-0 p-3 space-y-3 {}", safe_column_accent_class(&col.color))) {
                        h2 class="text-sm font-semibold" { (col.name) }
                        div id=(format!("col-{}-cards", col.id)) class="flex flex-col gap-2" {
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
