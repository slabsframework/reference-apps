use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/cards/{card_id}/comments", handle)
        .name("cards.create_comment")
        .summary("Add a comment to a card, touch last_active_at, record event, notify watchers, and dispatch webhooks")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub body: String,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Output {
    pub id: String,
    pub card_id: String,
    pub creator_id: Option<String>,
    pub body: String,
    pub created_at: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(card_id): Path<String>,
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;
    let body = input.body.trim();
    let mut v = Validate::new();
    v.required("body", body).max_len("body", body, 10_000);
    v.finish()?;

    let mut tx = ctx.db.begin().await?;

    let card: Option<(String, String, i64, String)> = sqlx::query_as(
        "SELECT c.account_id, c.board_id, c.number, c.title
         FROM cards c
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE c.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&principal.user_id)
    .bind(&card_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((account_id, board_id, number, title)) = card else {
        return Err(SlabError::not_found("card not found or no access"));
    };

    let now_str = ctx.clock.now_rfc3339();
    let comment_id = id::new("cmt");

    sqlx::query(
        "INSERT INTO comments (id, account_id, card_id, creator_id, body, is_system, created_at)
         VALUES (?, ?, ?, ?, ?, 0, ?)",
    )
    .bind(&comment_id)
    .bind(&account_id)
    .bind(&card_id)
    .bind(&principal.user_id)
    .bind(body)
    .bind(&now_str)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE cards SET last_active_at = ?, updated_at = ? WHERE id = ? AND account_id = ?",
    )
    .bind(&now_str)
    .bind(&now_str)
    .bind(&card_id)
    .bind(&account_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO events (id, account_id, board_id, card_id, creator_id, action, particulars_json, created_at)
         VALUES (?, ?, ?, ?, ?, 'comment_created', ?, ?)",
    )
    .bind(id::new("evt"))
    .bind(&account_id)
    .bind(&board_id)
    .bind(&card_id)
    .bind(&principal.user_id)
    .bind(json!({ "comment_id": comment_id }).to_string())
    .bind(&now_str)
    .execute(&mut *tx)
    .await?;

    ctx.jobs
        .enqueue_in_tx(
            &mut tx,
            "notify_card_watchers",
            json!({
                "account_id": account_id,
                "board_id": board_id,
                "card_id": card_id,
                "actor_id": principal.user_id,
                "action": "comment_created",
                "summary": format!("New comment on #{number} ({title})"),
            }),
        )
        .await?;

    let board_scope = ctx.scoped(&board_id);
    board_scope
        .webhooks
        .dispatch_in_tx(
            &mut tx,
            "comment_created",
            &json!({ "card_id": card_id, "comment_id": comment_id, "number": number, "body": body }),
        )
        .await?;

    let comment: Output = sqlx::query_as(
        "SELECT id, card_id, creator_id, body, created_at FROM comments WHERE id = ? AND account_id = ?",
    )
    .bind(&comment_id)
    .bind(&account_id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;

    board_scope
        .realtime
        .publish_json("events", "comment.created", &comment);

    Ok((StatusCode::CREATED, Json(comment)))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn creates_comment_records_event_and_validates_input() {
        let app = crate::test_app().await;

        assert_eq!(
            app.post_json("/api/cards/crd_x/comments", &json!({ "body": "hi" }))
                .await
                .status,
            StatusCode::UNAUTHORIZED
        );

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "cmt@example.com" }),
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
                &json!({ "email": "cmt@example.com", "code": code, "name": "Commenter" }),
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
                &json!({ "title": "Discuss" }),
            )
            .await
            .json();
        let card_id = card["id"].as_str().unwrap();

        let empty = app
            .post_json_with_cookie(
                &format!("/api/cards/{card_id}/comments"),
                &cookie,
                &json!({ "body": "   " }),
            )
            .await;
        assert_eq!(empty.status, StatusCode::UNPROCESSABLE_ENTITY);

        let missing = app
            .post_json_with_cookie(
                "/api/cards/crd_missing/comments",
                &cookie,
                &json!({ "body": "Hello" }),
            )
            .await;
        assert_eq!(missing.status, StatusCode::NOT_FOUND);

        let created = app
            .post_json_with_cookie(
                &format!("/api/cards/{card_id}/comments"),
                &cookie,
                &json!({ "body": "Looks great!" }),
            )
            .await;
        assert_eq!(created.status, StatusCode::CREATED);
        let body: Value = created.json();
        assert_eq!(body["body"], "Looks great!");
        assert_eq!(body["card_id"], card_id);

        let (evt_count,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM events WHERE card_id = ? AND action = 'comment_created'",
        )
        .bind(card_id)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(evt_count, 1);
    }
}
