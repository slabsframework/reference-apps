use axum::extract::{Path, State};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/web/cards/{card_id}", handle)
        .name("web.show_card_dialog")
        .summary(
            "Render a card's details, steps, and comments inside Fizzy's native <dialog> modal",
        )
}

#[derive(sqlx::FromRow)]
struct CardDetail {
    id: String,
    number: i64,
    title: String,
    description: String,
    is_golden: bool,
}

#[derive(sqlx::FromRow)]
struct StepRow {
    id: String,
    content: String,
    completed: bool,
}

#[derive(sqlx::FromRow)]
struct CommentRow {
    id: String,
    author_name: Option<String>,
    body: String,
    created_at: String,
}

fn author_initials(name: &str) -> String {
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

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(card_id): Path<String>,
) -> SlabResult<Markup> {
    let session = ctx.auth.require_session(&jar).await?;

    let card: Option<CardDetail> = sqlx::query_as(
        "SELECT c.id, c.number, c.title, c.description, (g.id IS NOT NULL) AS is_golden
         FROM cards c
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         LEFT JOIN card_goldnesses g ON g.card_id = c.id
         WHERE c.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&session.user_id)
    .bind(&card_id)
    .fetch_optional(ctx.db.reader())
    .await?;

    let Some(card) = card else {
        return Err(SlabError::not_found("card not found"));
    };

    let steps: Vec<StepRow> = sqlx::query_as(
        "SELECT id, content, completed FROM steps WHERE card_id = ? ORDER BY position ASC, created_at ASC",
    )
    .bind(&card_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let comments: Vec<CommentRow> = sqlx::query_as(
        "SELECT cm.id, u.name AS author_name, cm.body, cm.created_at
         FROM comments cm
         LEFT JOIN users u ON u.id = cm.creator_id
         WHERE cm.card_id = ? AND cm.is_system = 0
         ORDER BY cm.created_at ASC",
    )
    .bind(&card_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let steps_done = steps.iter().filter(|s| s.completed).count();

    Ok(maud! {
        div class="space-y-5"
            x-data=(if card.is_golden { "{ golden: true }" } else { "{ golden: false }" }) {
            header class="flex items-start justify-between gap-4 border-b border-border pb-4" {
                div class="space-y-2 min-w-0" {
                    div class="flex flex-wrap items-center gap-2" {
                        span class="fz-stamp" { "#" (card.number) }
                        button type="button"
                               class="fz-action-pill fz-action-pill-gold"
                               ":class"="golden ? 'fz-action-pill-gold-active' : ''"
                               "@click"="golden = !golden"
                               hx-post=(format!("/web/cards/{}/goldness", card.id))
                               hx-swap="none" {
                            span x-text="golden ? '★ Golden Ticket' : '☆ Mark Golden'" {
                                (if card.is_golden { "★ Golden Ticket" } else { "☆ Mark Golden" })
                            }
                        }
                    }
                    h2 class="text-xl font-bold tracking-tight leading-snug" {
                        (card.title)
                    }
                }
                form method="dialog" {
                    button type="submit"
                           class="fz-board-pill h-8 w-8 justify-center p-0 cursor-pointer"
                           aria-label="Close dialog" { "✕" }
                }
            }

            @if !card.description.is_empty() {
                div class="rounded-xl border border-border bg-muted/50 px-4 py-3 text-sm leading-relaxed text-foreground/90" {
                    (card.description)
                }
            }

            section class="space-y-2.5" {
                div class="flex items-center justify-between" {
                    h3 class="text-xs font-bold uppercase tracking-wider text-muted-foreground" { "Steps" }
                    @if !steps.is_empty() {
                        span class=(if steps_done == steps.len() {
                            "fz-meta-pill fz-meta-pill-done"
                        } else {
                            "fz-meta-pill"
                        }) {
                            "✓ " (steps_done) "/" (steps.len())
                        }
                    }
                }
                @if steps.is_empty() {
                    p class="text-xs text-muted-foreground" { "No steps yet." }
                } @else {
                    ul class="space-y-1" {
                        @for s in &steps {
                            li id=(format!("step-{}", s.id)) class="fz-step-item text-sm" {
                                button type="button"
                                       class="cursor-pointer leading-none pt-0.5 shrink-0"
                                       hx-post=(format!("/web/cards/{}/steps/{}/toggle", card.id, s.id))
                                       hx-target="#card-dialog-body"
                                       hx-swap="morph:innerHTML" {
                                    (if s.completed { "✅" } else { "⬜" })
                                }
                                span class=(if s.completed {
                                    "line-through text-muted-foreground leading-snug"
                                } else {
                                    "leading-snug"
                                }) {
                                    (s.content)
                                }
                            }
                        }
                    }
                }
            }

            section class="space-y-3 border-t border-border pt-4" {
                div class="flex items-center justify-between" {
                    h3 class="text-xs font-bold uppercase tracking-wider text-muted-foreground" { "Comments" }
                    span class="fz-count-pill" { (comments.len()) }
                }
                div id=(format!("card-comments-{}", card.id)) class="space-y-2.5 max-h-64 overflow-y-auto pr-1" {
                    @if comments.is_empty() {
                        p class="text-xs text-muted-foreground" { "No comments yet. Start the thread below." }
                    } @else {
                        @for cm in &comments {
                            @let author = cm.author_name.as_deref().unwrap_or("Unknown");
                            @let date_label = cm.created_at.split('T').next().unwrap_or(cm.created_at.as_str());
                            div id=(format!("comment-{}", cm.id)) class="fz-comment-card space-y-1.5 text-sm" {
                                div class="flex items-center justify-between gap-2" {
                                    div class="flex items-center gap-2 min-w-0" {
                                        span class="fz-avatar-sm" aria-hidden="true" { (author_initials(author)) }
                                        strong class="text-xs font-semibold truncate" { (author) }
                                    }
                                    span class="font-mono text-[0.6875rem] text-muted-foreground shrink-0" { (date_label) }
                                }
                                p class="pl-8 leading-relaxed text-foreground/90" { (cm.body) }
                            }
                        }
                    }
                }
                form class="flex items-center gap-2 pt-1"
                     hx-post=(format!("/web/cards/{}/comments", card.id))
                     hx-target="#card-dialog-body"
                     hx-swap="morph:innerHTML"
                     "hx-on::after-request"="this.reset()" {
                    input class="fz-pill-input flex-1" name="body" placeholder="Write a comment..." required;
                    button class="fz-btn-add" type="submit" { "Post" }
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn renders_card_dialog_html_and_enforces_auth_and_missing_guards() {
        let app = crate::test_app().await;

        assert_eq!(
            app.get("/web/cards/crd_x").await.status,
            StatusCode::UNAUTHORIZED
        );

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "dialog@example.com" }),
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
                &json!({ "email": "dialog@example.com", "code": code, "name": "Dialog" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let board_id = auth_res.json::<Value>()["default_board_id"]
            .as_str()
            .unwrap()
            .to_string();

        assert_eq!(
            app.get_with_cookie("/web/cards/crd_missing", &cookie)
                .await
                .status,
            StatusCode::NOT_FOUND
        );

        let card: Value = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/cards"),
                &cookie,
                &json!({ "title": "Modal Card", "description": "Inspect steps and notes" }),
            )
            .await
            .json();
        let card_id = card["id"].as_str().unwrap();

        app.post_json_with_cookie(
            &format!("/api/cards/{card_id}/steps"),
            &cookie,
            &json!({ "content": "Check modal rendering" }),
        )
        .await;
        app.post_json_with_cookie(
            &format!("/api/cards/{card_id}/comments"),
            &cookie,
            &json!({ "body": "Visible dialog comment" }),
        )
        .await;

        let res = app
            .get_with_cookie(&format!("/web/cards/{card_id}"), &cookie)
            .await;
        assert_eq!(res.status, StatusCode::OK);
        let html = res.text();
        assert!(html.contains("Modal Card"));
        assert!(html.contains("Inspect steps and notes"));
        assert!(html.contains("Check modal rendering"));
        assert!(html.contains("Visible dialog comment"));
    }
}
