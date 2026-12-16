use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;
use time::{format_description::FormatItem, macros::format_description, Date};

const DUE_ON_FORMAT: &[FormatItem<'static>] = format_description!("[year]-[month]-[day]");

pub fn slab() -> SlabDef {
    SlabDef::post("/api/boards/{board_id}/cards", handle)
        .name("cards.create_card")
        .summary("Create a card with an atomic per-account sequential number, record event & audit log, dispatch webhooks, and broadcast SSE")
        .input_schema(json!({
            "type": "object",
            "required": ["title"],
            "properties": {
                "title": { "type": "string", "minLength": 1, "maxLength": 200 },
                "description": { "type": "string", "maxLength": 20000 },
                "column_id": { "type": ["string", "null"] },
                "due_on": { "type": ["string", "null"] }
            }
        }))
        .output_schema(json!({
            "type": "object",
            "required": ["id", "board_id", "number", "title", "status"],
            "properties": {
                "id": { "type": "string" },
                "board_id": { "type": "string" },
                "number": { "type": "integer" },
                "title": { "type": "string" },
                "status": { "type": "string" }
            }
        }))
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub column_id: Option<String>,
    pub due_on: Option<String>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Output {
    pub id: String,
    pub account_id: String,
    pub board_id: String,
    pub column_id: Option<String>,
    pub creator_id: String,
    pub number: i64,
    pub status: String,
    pub title: String,
    pub description: String,
    pub due_on: Option<String>,
    pub last_active_at: String,
    pub created_at: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(board_id): Path<String>,
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;
    let title = input.title.trim();
    let description = input.description.trim();
    let due_on = input
        .due_on
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let mut v = Validate::new();
    v.required("title", title)
        .max_len("title", title, 200)
        .max_len("description", description, 20_000);
    if let Some(ref due) = due_on {
        v.check(
            "due_on",
            due.len() == 10 && Date::parse(due, DUE_ON_FORMAT).is_ok(),
            "must be a valid YYYY-MM-DD date",
        );
    }
    v.finish()?;

    let mut tx = ctx.db.begin().await?;

    let board: Option<(String, String)> = sqlx::query_as(
        "SELECT b.account_id, b.name
         FROM boards b
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE b.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&principal.user_id)
    .bind(&board_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((account_id, board_name)) = board else {
        return Err(SlabError::forbidden("board not found or no access"));
    };

    if let Some(col_id) = &input.column_id {
        let valid_col: Option<(i64,)> = sqlx::query_as(
            "SELECT 1 FROM columns WHERE id = ? AND board_id = ? AND account_id = ?",
        )
        .bind(col_id)
        .bind(&board_id)
        .bind(&account_id)
        .fetch_optional(&mut *tx)
        .await?;
        if valid_col.is_none() {
            return Err(SlabError::validation(
                "column_id",
                "column does not belong to this board",
            ));
        }
    }

    // Atomic per-account card number increment (just like Fizzy's accounts.cards_count)
    let (number,): (i64,) = sqlx::query_as(
        "UPDATE accounts SET cards_count = cards_count + 1 WHERE id = ? RETURNING cards_count",
    )
    .bind(&account_id)
    .fetch_one(&mut *tx)
    .await?;

    let card_id = id::new("crd");
    let now_str = ctx.clock.now_rfc3339();

    sqlx::query(
        "INSERT INTO cards
            (id, account_id, board_id, column_id, creator_id, number, status, title, description, due_on, last_active_at, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, 'published', ?, ?, ?, ?, ?, ?)",
    )
    .bind(&card_id)
    .bind(&account_id)
    .bind(&board_id)
    .bind(&input.column_id)
    .bind(&principal.user_id)
    .bind(number)
    .bind(title)
    .bind(description)
    .bind(&due_on)
    .bind(&now_str)
    .bind(&now_str)
    .bind(&now_str)
    .execute(&mut *tx)
    .await?;

    let event_id = id::new("evt");
    let particulars = json!({ "title": title, "number": number }).to_string();
    sqlx::query(
        "INSERT INTO events (id, account_id, board_id, card_id, creator_id, action, particulars_json, created_at)
         VALUES (?, ?, ?, ?, ?, 'card_published', ?, ?)",
    )
    .bind(&event_id)
    .bind(&account_id)
    .bind(&board_id)
    .bind(&card_id)
    .bind(&principal.user_id)
    .bind(&particulars)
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
                "action": "card_published",
                "summary": format!("New card #{number} in {board_name}: {title}"),
            }),
        )
        .await?;

    let board_scope = ctx.scoped(&board_id);
    board_scope
        .webhooks
        .dispatch_in_tx(
            &mut tx,
            "card_published",
            &json!({ "card_id": card_id, "number": number, "title": title }),
        )
        .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&principal.user_id),
            "card.created",
            "card",
            &card_id,
            &json!({ "board_id": board_id, "title": title }),
        )
        .await?;

    let card: Output = sqlx::query_as(
        "SELECT id, account_id, board_id, column_id, creator_id, number, status, title,
                description, due_on, last_active_at, created_at
         FROM cards WHERE id = ? AND account_id = ?",
    )
    .bind(&card_id)
    .bind(&account_id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;

    board_scope
        .realtime
        .publish_json("events", "card.created", &card);

    Ok((StatusCode::CREATED, Json(card)))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn creates_sequential_cards_and_validates_board_and_column() {
        let app = crate::test_app().await;

        assert_eq!(
            app.post_json("/api/boards/brd_x/cards", &json!({ "title": "Anon" }))
                .await
                .status,
            StatusCode::UNAUTHORIZED
        );

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "cards@example.com" }),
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
                &json!({ "email": "cards@example.com", "code": code, "name": "Cards" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let board_id = auth_res.json::<Value>()["default_board_id"]
            .as_str()
            .unwrap()
            .to_string();

        let blank = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/cards"),
                &cookie,
                &json!({ "title": "  " }),
            )
            .await;
        assert_eq!(blank.status, StatusCode::UNPROCESSABLE_ENTITY);

        let bad_col = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/cards"),
                &cookie,
                &json!({ "title": "Bad col", "column_id": "col_other" }),
            )
            .await;
        assert_eq!(bad_col.status, StatusCode::UNPROCESSABLE_ENTITY);

        let bad_due = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/cards"),
                &cookie,
                &json!({ "title": "Bad due", "due_on": "not-a-date" }),
            )
            .await;
        assert_eq!(bad_due.status, StatusCode::UNPROCESSABLE_ENTITY);

        let bad_board = app
            .post_json_with_cookie(
                "/api/boards/brd_missing/cards",
                &cookie,
                &json!({ "title": "Nope" }),
            )
            .await;
        assert_eq!(bad_board.status, StatusCode::FORBIDDEN);

        let mut rx = app.ctx.realtime.scoped(&board_id).subscribe("events");
        let c1_res = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/cards"),
                &cookie,
                &json!({ "title": "First card", "description": "Details" }),
            )
            .await;
        assert_eq!(c1_res.status, StatusCode::CREATED);
        let c1: Value = c1_res.json();
        assert_eq!(c1["number"], 1);
        assert_eq!(rx.try_recv().unwrap().event, "card.created");

        let c2: Value = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/cards"),
                &cookie,
                &json!({ "title": "Second card" }),
            )
            .await
            .json();
        assert_eq!(c2["number"], 2);
    }
}
