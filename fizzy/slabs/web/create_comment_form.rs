use axum::{
    extract::{Path, State},
    Form,
};
use axum_extra::extract::CookieJar;
use chrono::Utc;
use serde::Deserialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/cards/{card_id}/comments", handle)
        .name("web.create_comment_form")
        .summary(
            "HTMX modal Transaction Script: add comment and morph-refresh the Card Detail <dialog>",
        )
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub body: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(card_id): Path<String>,
    Form(input): Form<Input>,
) -> SlabResult<Markup> {
    let session = ctx.auth.require_session(&jar).await?;
    let body = input.body.trim();
    if !body.is_empty() && body.len() > 10_000 {
        return Err(SlabError::validation(
            "body",
            "comment body must be at most 10000 characters",
        ));
    }

    let mut tx = ctx.db.begin().await?;
    let card: Option<(String,)> = sqlx::query_as(
        "SELECT c.account_id FROM cards c
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE c.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&session.user_id)
    .bind(&card_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((account_id,)) = card else {
        return Err(SlabError::not_found("card not found"));
    };

    if !body.is_empty() {
        let now_str = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO comments (id, account_id, card_id, creator_id, body, is_system, created_at)
             VALUES (?, ?, ?, ?, ?, 0, ?)",
        )
        .bind(id::new("cmt"))
        .bind(&account_id)
        .bind(&card_id)
        .bind(&session.user_id)
        .bind(body)
        .bind(&now_str)
        .execute(&mut *tx)
        .await?;

        sqlx::query("UPDATE cards SET last_active_at = ?, updated_at = ? WHERE id = ?")
            .bind(&now_str)
            .bind(&now_str)
            .bind(&card_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;

    // Re-render authoritative card modal; Idiomorph morphs only the newly appended comment!
    render_card_dialog(&ctx, &card_id).await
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

async fn render_card_dialog(ctx: &AppCtx, card_id: &str) -> SlabResult<Markup> {
    let card: CardDetail = sqlx::query_as(
        "SELECT c.id, c.number, c.title, c.description, (g.id IS NOT NULL) AS is_golden
         FROM cards c LEFT JOIN card_goldnesses g ON g.card_id = c.id
         WHERE c.id = ?",
    )
    .bind(card_id)
    .fetch_one(ctx.db.reader())
    .await?;

    let steps: Vec<StepRow> = sqlx::query_as(
        "SELECT id, content, completed FROM steps WHERE card_id = ? ORDER BY position ASC, created_at ASC",
    )
    .bind(card_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let comments: Vec<CommentRow> = sqlx::query_as(
        "SELECT cm.id, u.name AS author_name, cm.body, cm.created_at
         FROM comments cm LEFT JOIN users u ON u.id = cm.creator_id
         WHERE cm.card_id = ? AND cm.is_system = 0
         ORDER BY cm.created_at ASC",
    )
    .bind(card_id)
    .fetch_all(ctx.db.reader())
    .await?;

    Ok(maud! {
        div class="space-y-4" {
            header class="flex items-start justify-between gap-3" {
                div {
                    div class="font-mono text-xs text-muted-foreground" { "#" (card.number) }
                    h2 class="text-lg font-semibold leading-tight" {
                        (card.title)
                        @if card.is_golden { " ⭐" }
                    }
                }
                form method="dialog" {
                    button type="submit" class="btn-sm-ghost" { "✕" }
                }
            }
            @if !card.description.is_empty() {
                p class="text-sm text-muted-foreground" { (card.description) }
            }
            section class="space-y-2" {
                h3 class="text-xs font-semibold uppercase tracking-wider text-muted-foreground" { "Steps" }
                @if steps.is_empty() {
                    p class="text-xs text-muted-foreground" { "No steps yet." }
                } @else {
                    ul class="space-y-1.5" {
                        @for s in &steps {
                            li id=(format!("step-{}", s.id)) class="flex items-center gap-2 text-sm" {
                                button type="button"
                                       class="cursor-pointer"
                                       hx-post=(format!("/web/cards/{}/steps/{}/toggle", card.id, s.id))
                                       hx-target="#card-dialog-body"
                                       hx-swap="morph:innerHTML" {
                                    (if s.completed { "✅" } else { "⬜" })
                                }
                                span class=(if s.completed { "line-through text-muted-foreground" } else { "" }) { (s.content) }
                            }
                        }
                    }
                }
            }
            section class="space-y-2" {
                h3 class="text-xs font-semibold uppercase tracking-wider text-muted-foreground" { "Comments" }
                div id=(format!("card-comments-{}", card.id)) class="space-y-2 max-h-56 overflow-y-auto" {
                    @for cm in &comments {
                        div id=(format!("comment-{}", cm.id)) class="rounded-md border border-border bg-background p-2.5 text-sm space-y-1" {
                            div class="flex justify-between text-xs text-muted-foreground" {
                                strong class="text-foreground" { (cm.author_name.as_deref().unwrap_or("Unknown")) }
                                span { (cm.created_at) }
                            }
                            p { (cm.body) }
                        }
                    }
                }
                form class="flex gap-2 pt-2"
                     hx-post=(format!("/web/cards/{}/comments", card.id))
                     hx-target="#card-dialog-body"
                     hx-swap="morph:innerHTML"
                     "hx-on::after-request"="this.reset()" {
                    input class="input flex-1 text-sm" name="body" placeholder="Add a comment..." required;
                    button class="btn-sm" type="submit" { "Post" }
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
    async fn blocks_idor_on_empty_comment_post_for_unauthorized_user() {
        let app = crate::test_app().await;

        // Owner signs up and creates a private board + secret card
        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "owner@example.com" }),
        )
        .await;
        let owner_code = app.sent_emails().await[0]
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let owner_res = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({ "email": "owner@example.com", "code": owner_code, "name": "Owner" }),
            )
            .await;
        let owner_cookie = owner_res.session_cookie().unwrap();
        let owner_body: Value = owner_res.json();
        let join_code = owner_body["join_code"].as_str().unwrap().to_string();

        let priv_board: Value = app
            .post_json_with_cookie(
                "/api/boards",
                &owner_cookie,
                &json!({ "name": "Secret Board", "all_access": false }),
            )
            .await
            .json();
        let priv_board_id = priv_board["id"].as_str().unwrap();

        let priv_card: Value = app
            .post_json_with_cookie(
                &format!("/api/boards/{priv_board_id}/cards"),
                &owner_cookie,
                &json!({ "title": "Top Secret Acquisition" }),
            )
            .await
            .json();
        let priv_card_id = priv_card["id"].as_str().unwrap();

        // Second member joins the workspace, but does NOT have access to Secret Board
        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "member@example.com" }),
        )
        .await;
        let member_code = app
            .sent_emails()
            .await
            .into_iter()
            .find(|e| e.to_addr == "member@example.com")
            .unwrap()
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let member_res = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({
                    "email": "member@example.com",
                    "code": member_code,
                    "name": "Member",
                    "join_code": join_code
                }),
            )
            .await;
        assert_eq!(member_res.status, StatusCode::OK);
        let member_cookie = member_res.session_cookie().unwrap();

        // Posting an empty comment body MUST fail with 404 and NOT render the private card modal
        let idor = app
            .post_form_with_cookie(
                &format!("/web/cards/{priv_card_id}/comments"),
                &member_cookie,
                "body=",
            )
            .await;
        assert_eq!(idor.status, StatusCode::NOT_FOUND);
        assert!(!idor.text().contains("Top Secret Acquisition"));
    }
}
