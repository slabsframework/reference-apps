use axum::{
    extract::{Path, State},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use slabs::prelude::*;
use std::collections::HashMap;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/rooms/{room_id}/messages", handle)
        .name("messages.list_messages")
        .summary(
            "List recent messages in a room with cursor pagination and aggregated emoji boosts",
        )
}

#[derive(Debug, Serialize)]
pub struct BoostCount {
    pub emoji: String,
    pub count: i64,
}

#[derive(Debug, Serialize)]
pub struct MessageItem {
    pub id: String,
    pub room_id: String,
    pub author_name: String,
    pub body: String,
    pub attachment_blob_id: Option<String>,
    pub created_at: String,
    pub boosts: Vec<BoostCount>,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub messages: Vec<MessageItem>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
}

#[derive(sqlx::FromRow)]
struct MessageRow {
    id: String,
    room_id: String,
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
    SlabQuery(page): SlabQuery<Pagination>,
) -> SlabResult<Json<Output>> {
    let session = ctx.auth.require_session(&jar).await?;
    let limit = usize::try_from(page.clamped_limit(50, 200)).unwrap_or(50);
    let fetch_limit = page.fetch_limit(50, 200);

    let allowed: Option<(i64,)> = sqlx::query_as(
        "SELECT 1 FROM rooms r
         JOIN users u ON u.id = ?
         LEFT JOIN memberships m ON m.room_id = r.id AND m.user_id = u.id
         WHERE r.id = ?
           AND r.account_id = u.account_id
           AND (r.kind = 'open' OR m.id IS NOT NULL)",
    )
    .bind(&session.user_id)
    .bind(&room_id)
    .fetch_optional(ctx.db.reader())
    .await?;

    if allowed.is_none() {
        return Err(SlabError::forbidden("no access to this room"));
    }

    let rows: Vec<MessageRow> = if let Some(cursor) = page.cursor.as_deref() {
        sqlx::query_as(
            "SELECT id, room_id, author_name, body, attachment_blob_id, created_at
             FROM messages
             WHERE room_id = ? AND id < ?
             ORDER BY id DESC
             LIMIT ?",
        )
        .bind(&room_id)
        .bind(cursor)
        .bind(fetch_limit)
        .fetch_all(ctx.db.reader())
        .await?
    } else {
        sqlx::query_as(
            "SELECT id, room_id, author_name, body, attachment_blob_id, created_at
             FROM messages
             WHERE room_id = ?
             ORDER BY id DESC
             LIMIT ?",
        )
        .bind(&room_id)
        .bind(fetch_limit)
        .fetch_all(ctx.db.reader())
        .await?
    };

    let mut cursor_page = CursorPage::from_rows(rows, limit, |r| r.id.clone());
    cursor_page.items.reverse();

    let boost_rows: Vec<BoostRow> = if cursor_page.items.is_empty() {
        Vec::new()
    } else {
        let mut qb: QueryBuilder<'_, sqlx::Sqlite> = QueryBuilder::new(
            "SELECT message_id, emoji, COUNT(*) AS count FROM boosts WHERE message_id IN (",
        );
        let mut separated = qb.separated(", ");
        for msg in &cursor_page.items {
            separated.push_bind(&msg.id);
        }
        separated.push_unseparated(") GROUP BY message_id, emoji ORDER BY emoji ASC");
        qb.build_query_as::<BoostRow>()
            .fetch_all(ctx.db.reader())
            .await?
    };

    let mut boost_map: HashMap<String, Vec<BoostCount>> = HashMap::new();
    for br in boost_rows {
        boost_map
            .entry(br.message_id)
            .or_default()
            .push(BoostCount {
                emoji: br.emoji,
                count: br.count,
            });
    }

    let messages = cursor_page
        .items
        .into_iter()
        .map(|r| {
            let boosts = boost_map.remove(&r.id).unwrap_or_default();
            MessageItem {
                id: r.id,
                room_id: r.room_id,
                author_name: r.author_name,
                body: r.body,
                attachment_blob_id: r.attachment_blob_id,
                created_at: r.created_at,
                boosts,
            }
        })
        .collect();

    Ok(Json(Output {
        messages,
        next_cursor: cursor_page.next_cursor,
        has_more: cursor_page.has_more,
    }))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn list_messages_paginates_with_boosts_and_enforces_room_access() {
        let app = crate::test_app().await;

        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "List HQ",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let admin_cookie = setup_res.session_cookie().unwrap();
        let setup: Value = setup_res.json();
        let general_id = setup["general_room_id"].as_str().unwrap();
        let join_code = setup["join_code"].as_str().unwrap();

        let anon = app.get(&format!("/api/rooms/{general_id}/messages")).await;
        assert_eq!(anon.status, StatusCode::UNAUTHORIZED);

        let closed_room: Value = app
            .post_json_with_cookie(
                "/api/rooms",
                &admin_cookie,
                &json!({ "name": "Private", "kind": "closed" }),
            )
            .await
            .json();
        let closed_id = closed_room["id"].as_str().unwrap();

        let bob_res = app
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
        let bob_cookie = bob_res.session_cookie().unwrap();

        let denied = app
            .get_with_cookie(&format!("/api/rooms/{closed_id}/messages"), &bob_cookie)
            .await;
        assert_eq!(denied.status, StatusCode::FORBIDDEN);

        for (idx, body) in ["first", "second", "third"].into_iter().enumerate() {
            let posted = app
                .post_json_with_cookie(
                    &format!("/api/rooms/{general_id}/messages"),
                    &admin_cookie,
                    &json!({ "body": body }),
                )
                .await;
            assert_eq!(posted.status, StatusCode::CREATED);
            let msg: Value = posted.json();
            let generated_id = msg["id"].as_str().unwrap();
            let deterministic_id = format!("msg_0000000000000000000000000{}", idx + 1);
            sqlx::query("UPDATE messages SET id = ? WHERE id = ?")
                .bind(&deterministic_id)
                .bind(generated_id)
                .execute(app.ctx.db.writer())
                .await
                .unwrap();
            if body == "second" {
                let boost = app
                    .post_json_with_cookie(
                        &format!("/api/messages/{deterministic_id}/boosts"),
                        &admin_cookie,
                        &json!({ "emoji": "🔥" }),
                    )
                    .await;
                assert_eq!(boost.status, StatusCode::OK);
            }
        }

        let page1_res = app
            .get_with_cookie(
                &format!("/api/rooms/{general_id}/messages?limit=2"),
                &bob_cookie,
            )
            .await;
        assert_eq!(page1_res.status, StatusCode::OK);
        let page1: Value = page1_res.json();
        assert_eq!(page1["has_more"], true);
        let msgs1 = page1["messages"].as_array().unwrap();
        assert_eq!(msgs1.len(), 2);
        assert_eq!(msgs1[0]["body"], "second");
        assert_eq!(msgs1[0]["boosts"][0]["emoji"], "🔥");
        assert_eq!(msgs1[0]["boosts"][0]["count"], 1);
        assert_eq!(msgs1[1]["body"], "third");

        let cursor = page1["next_cursor"].as_str().unwrap();
        let page2_res = app
            .get_with_cookie(
                &format!("/api/rooms/{general_id}/messages?limit=2&cursor={cursor}"),
                &bob_cookie,
            )
            .await;
        assert_eq!(page2_res.status, StatusCode::OK);
        let page2: Value = page2_res.json();
        assert_eq!(page2["has_more"], false);
        assert_eq!(page2["messages"].as_array().unwrap().len(), 1);
        assert_eq!(page2["messages"][0]["body"], "first");
    }

    #[tokio::test]
    async fn room_messages_query_uses_index() {
        let app = crate::test_app().await;
        let plan = app
            .ctx
            .db
            .explain_query_plan(
                "SELECT id, room_id, author_name, body, attachment_blob_id, created_at
                 FROM messages
                 WHERE room_id = ?
                 ORDER BY id DESC
                 LIMIT ?",
            )
            .await
            .unwrap();
        assert!(
            plan.iter().any(|step| step.contains("USING INDEX")),
            "expected indexed lookup for room messages, got: {plan:?}"
        );
    }
}
