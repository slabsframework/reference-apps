use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/messages/{message_id}/boosts", handle)
        .name("messages.toggle_boost")
        .summary("Toggle an emoji boost on a message and broadcast realtime update")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub emoji: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub message_id: String,
    pub emoji: String,
    pub active: bool,
    pub count: i64,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(message_id): Path<String>,
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let session = ctx.auth.require_session(&jar).await?;
    let emoji = input.emoji.trim();
    if emoji.is_empty() || emoji.chars().count() > 16 {
        return Err(SlabError::validation("emoji", "must be 1..=16 characters"));
    }

    let mut tx = ctx.db.begin().await?;

    let room_id: Option<(String,)> = sqlx::query_as(
        "SELECT m.room_id
         FROM messages m
         JOIN rooms r ON r.id = m.room_id
         JOIN users u ON u.id = ?
         JOIN memberships mem ON mem.room_id = m.room_id AND mem.user_id = u.id
         WHERE m.id = ? AND r.account_id = u.account_id",
    )
    .bind(&session.user_id)
    .bind(&message_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((room_id,)) = room_id else {
        return Err(SlabError::not_found("message not found or inaccessible"));
    };

    let existing: Option<(String,)> =
        sqlx::query_as("SELECT id FROM boosts WHERE message_id = ? AND user_id = ? AND emoji = ?")
            .bind(&message_id)
            .bind(&session.user_id)
            .bind(emoji)
            .fetch_optional(&mut *tx)
            .await?;

    let active = if let Some((boost_id,)) = existing {
        sqlx::query("DELETE FROM boosts WHERE id = ?")
            .bind(&boost_id)
            .execute(&mut *tx)
            .await?;
        false
    } else {
        let boost_id = id::new("bst");
        sqlx::query("INSERT INTO boosts (id, message_id, user_id, emoji) VALUES (?, ?, ?, ?)")
            .bind(&boost_id)
            .bind(&message_id)
            .bind(&session.user_id)
            .bind(emoji)
            .execute(&mut *tx)
            .await?;
        true
    };

    let (count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM boosts WHERE message_id = ? AND emoji = ?")
            .bind(&message_id)
            .bind(emoji)
            .fetch_one(&mut *tx)
            .await?;

    let boosts: Vec<(String, i64)> = sqlx::query_as(
        "SELECT emoji, COUNT(*) FROM boosts WHERE message_id = ? GROUP BY emoji ORDER BY emoji ASC",
    )
    .bind(&message_id)
    .fetch_all(&mut *tx)
    .await?;

    tx.commit().await?;

    let output = Output {
        message_id: message_id.clone(),
        emoji: emoji.to_string(),
        active,
        count,
    };

    let topic = format!("room:{room_id}");
    ctx.realtime.publish_json(&topic, "boost.updated", &output);

    let oob_markup = crate::discovered_slabs::_layout::render_boosts(&message_id, &boosts, true);
    ctx.realtime
        .publish_html(&topic, "boost-updated", oob_markup.into_string());

    Ok((StatusCode::OK, Json(output)))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn toggle_boost_adds_removes_broadcasts_and_guards_input() {
        let app = crate::test_app().await;

        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Boost HQ",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let cookie = setup_res.session_cookie().unwrap();
        let setup: Value = setup_res.json();
        let room_id = setup["general_room_id"].as_str().unwrap();

        let msg: Value = app
            .post_json_with_cookie(
                &format!("/api/rooms/{room_id}/messages"),
                &cookie,
                &json!({ "body": "Ship it!" }),
            )
            .await
            .json();
        let msg_id = msg["id"].as_str().unwrap();

        let anon = app
            .post_json(
                &format!("/api/messages/{msg_id}/boosts"),
                &json!({ "emoji": "🔥" }),
            )
            .await;
        assert_eq!(anon.status, StatusCode::UNAUTHORIZED);

        let bad_emoji = app
            .post_json_with_cookie(
                &format!("/api/messages/{msg_id}/boosts"),
                &cookie,
                &json!({ "emoji": "   " }),
            )
            .await;
        assert_eq!(bad_emoji.status, StatusCode::UNPROCESSABLE_ENTITY);

        let missing = app
            .post_json_with_cookie(
                "/api/messages/msg_nonexistent/boosts",
                &cookie,
                &json!({ "emoji": "🔥" }),
            )
            .await;
        assert_eq!(missing.status, StatusCode::NOT_FOUND);

        let mut rx = app.ctx.realtime.subscribe(&format!("room:{room_id}"));

        let add_res = app
            .post_json_with_cookie(
                &format!("/api/messages/{msg_id}/boosts"),
                &cookie,
                &json!({ "emoji": "🔥" }),
            )
            .await;
        assert_eq!(add_res.status, StatusCode::OK);
        let added: Value = add_res.json();
        assert_eq!(added["active"], true);
        assert_eq!(added["count"], 1);
        let evt = rx.try_recv().expect("expected boost.updated event");
        assert_eq!(evt.event, "boost.updated");
        let html_evt = rx.try_recv().expect("expected SSE boost-updated OOB event");
        assert_eq!(html_evt.event, "boost-updated");
        assert!(html_evt.data.contains("hx-swap-oob=\"outerHTML\""));
        assert!(html_evt.data.contains("🔥 1"));

        let remove_res = app
            .post_json_with_cookie(
                &format!("/api/messages/{msg_id}/boosts"),
                &cookie,
                &json!({ "emoji": "🔥" }),
            )
            .await;
        assert_eq!(remove_res.status, StatusCode::OK);
        let removed: Value = remove_res.json();
        assert_eq!(removed["active"], false);
        assert_eq!(removed["count"], 0);
    }

    #[tokio::test]
    async fn concurrent_boost_toggles_keep_exact_unique_count_and_twin_isolation() {
        let app = crate::test_app().await;

        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Boost Race HQ",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let admin_cookie = setup_res.session_cookie().unwrap();
        let setup: Value = setup_res.json();
        let admin_id = setup["admin_user_id"].as_str().unwrap();
        let general_id = setup["general_room_id"].as_str().unwrap();
        let join_code = setup["join_code"].as_str().unwrap();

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

        let msg: Value = app
            .post_json_with_cookie(
                &format!("/api/rooms/{general_id}/messages"),
                &admin_cookie,
                &json!({ "body": "Concurrent boost target" }),
            )
            .await
            .json();
        let msg_id = msg["id"].as_str().unwrap();

        // Race API and HTML boost handlers from two different members simultaneously
        let api_uri = format!("/api/messages/{msg_id}/boosts");
        let web_uri = format!("/web/messages/{msg_id}/boosts");
        let boost_payload = json!({ "emoji": "🔥" });
        let (api_res, web_res) = tokio::join!(
            app.post_json_with_cookie(&api_uri, &admin_cookie, &boost_payload),
            app.post_form_with_cookie(&web_uri, &bob_cookie, "emoji=%F0%9F%94%A5"),
        );
        assert_eq!(api_res.status, StatusCode::OK);
        assert_eq!(web_res.status, StatusCode::OK);

        let (count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM boosts WHERE message_id = ? AND emoji = ?")
                .bind(msg_id)
                .bind("🔥")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(count, 2);

        // Database UNIQUE(message_id, user_id, emoji) backstop blocks duplicate inserts directly
        let dup_insert = sqlx::query(
            "INSERT INTO boosts (id, message_id, user_id, emoji) VALUES ('bst_dup', ?, ?, ?)",
        )
        .bind(msg_id)
        .bind(admin_id)
        .bind("🔥")
        .execute(app.ctx.db.writer())
        .await;
        assert!(dup_insert.is_err());

        // Non-member of a closed room is rejected identically by both API and HTML twins
        let closed: Value = app
            .post_json_with_cookie(
                "/api/rooms",
                &admin_cookie,
                &json!({ "name": "Exec", "kind": "closed" }),
            )
            .await
            .json();
        let closed_id = closed["id"].as_str().unwrap();
        let closed_msg: Value = app
            .post_json_with_cookie(
                &format!("/api/rooms/{closed_id}/messages"),
                &admin_cookie,
                &json!({ "body": "Private note" }),
            )
            .await
            .json();
        let closed_msg_id = closed_msg["id"].as_str().unwrap();

        let api_denied = app
            .post_json_with_cookie(
                &format!("/api/messages/{closed_msg_id}/boosts"),
                &bob_cookie,
                &json!({ "emoji": "🔥" }),
            )
            .await;
        let web_denied = app
            .post_form_with_cookie(
                &format!("/web/messages/{closed_msg_id}/boosts"),
                &bob_cookie,
                "emoji=%F0%9F%94%A5",
            )
            .await;
        assert_eq!(api_denied.status, StatusCode::NOT_FOUND);
        assert_eq!(web_denied.status, StatusCode::NOT_FOUND);
    }
}
