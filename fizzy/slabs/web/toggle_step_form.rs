use axum::extract::{Path, State};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/cards/{card_id}/steps/{step_id}/toggle", handle)
        .name("web.toggle_step_form")
        .summary("HTMX modal Transaction Script: toggle checklist step and morph-refresh the Card Detail <dialog>")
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

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path((card_id, step_id)): Path<(String, String)>,
) -> SlabResult<Markup> {
    let session = ctx.auth.require_session(&jar).await?;

    let mut tx = ctx.db.begin().await?;
    let existing: Option<(bool,)> = sqlx::query_as(
        "SELECT s.completed FROM steps s
         JOIN cards c ON c.id = s.card_id
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE s.id = ? AND s.card_id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&session.user_id)
    .bind(&step_id)
    .bind(&card_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((completed,)) = existing else {
        return Err(SlabError::not_found("step not found"));
    };

    sqlx::query("UPDATE steps SET completed = ? WHERE id = ?")
        .bind(!completed)
        .bind(&step_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    let card: CardDetail = sqlx::query_as(
        "SELECT c.id, c.number, c.title, c.description, (g.id IS NOT NULL) AS is_golden
         FROM cards c LEFT JOIN card_goldnesses g ON g.card_id = c.id
         WHERE c.id = ?",
    )
    .bind(&card_id)
    .fetch_one(ctx.db.reader())
    .await?;

    let steps: Vec<StepRow> = sqlx::query_as(
        "SELECT id, content, completed FROM steps WHERE card_id = ? ORDER BY position ASC, created_at ASC",
    )
    .bind(&card_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let comments: Vec<CommentRow> = sqlx::query_as(
        "SELECT cm.id, u.name AS author_name, cm.body, cm.created_at
         FROM comments cm LEFT JOIN users u ON u.id = cm.creator_id
         WHERE cm.card_id = ? AND cm.is_system = 0
         ORDER BY cm.created_at ASC",
    )
    .bind(&card_id)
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
    async fn toggles_step_via_htmx_form_and_re_renders_dialog() {
        let app = crate::test_app().await;

        assert_eq!(
            app.post_form_with_cookie("/web/cards/crd_x/steps/stp_x/toggle", "", "")
                .await
                .status,
            StatusCode::UNAUTHORIZED
        );

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "wstep@example.com" }),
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
                &json!({ "email": "wstep@example.com", "code": code, "name": "Step" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let board_id = auth_res.json::<Value>()["default_board_id"]
            .as_str()
            .unwrap()
            .to_string();

        let card: Value = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/cards"),
                &cookie,
                &json!({ "title": "Dialog Steps" }),
            )
            .await
            .json();
        let card_id = card["id"].as_str().unwrap();

        let step: Value = app
            .post_json_with_cookie(
                &format!("/api/cards/{card_id}/steps"),
                &cookie,
                &json!({ "content": "Toggle me" }),
            )
            .await
            .json();
        let step_id = step["id"].as_str().unwrap();

        assert_eq!(
            app.post_form_with_cookie(
                &format!("/web/cards/{card_id}/steps/stp_missing/toggle"),
                &cookie,
                "",
            )
            .await
            .status,
            StatusCode::NOT_FOUND
        );

        let done = app
            .post_form_with_cookie(
                &format!("/web/cards/{card_id}/steps/{step_id}/toggle"),
                &cookie,
                "",
            )
            .await;
        assert_eq!(done.status, StatusCode::OK);
        let done_html = done.text();
        assert!(done_html.contains("✅"));
        assert!(done_html.contains("line-through"));

        let undone = app
            .post_form_with_cookie(
                &format!("/web/cards/{card_id}/steps/{step_id}/toggle"),
                &cookie,
                "",
            )
            .await;
        assert_eq!(undone.status, StatusCode::OK);
        assert!(undone.text().contains("⬜"));
    }
}
