use axum::{
    extract::{Path, State},
    http::HeaderMap,
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

const MAX_MESSAGE_BODY_CHARS: usize = 10_000;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/rooms/{room_id}/messages", handle)
        .name("web.post_message_form")
        .summary("HTMX Transaction Script: insert message, enqueue @mention job, and broadcast HTML over SSE `message-created`")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub body: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    Path(room_id): Path<String>,
    SlabForm(input): SlabForm<Input>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    let body = input.body.trim();
    if body.is_empty() {
        if !htmx::is_htmx(&headers) {
            return Ok(Redirect::to(&crate::routes::rooms::show_room(&room_id)).into_response());
        }
        return Ok(maud! {}.into_response());
    }
    let mut v = Validate::new();
    v.max_len("body", body, MAX_MESSAGE_BODY_CHARS);
    v.finish()?;

    let mut tx = ctx.db.begin().await?;
    let member: Option<(String,)> = sqlx::query_as(
        "SELECT u.name
         FROM memberships m
         JOIN users u ON u.id = m.user_id
         JOIN rooms r ON r.id = m.room_id
         WHERE m.room_id = ? AND m.user_id = ? AND r.account_id = u.account_id",
    )
    .bind(&room_id)
    .bind(&session.user_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((author_name,)) = member else {
        return Err(SlabError::forbidden(
            "you must join this room before posting",
        ));
    };

    let message_id = id::new("msg");
    sqlx::query(
        "INSERT INTO messages (id, room_id, user_id, author_name, body) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&message_id)
    .bind(&room_id)
    .bind(&session.user_id)
    .bind(&author_name)
    .bind(body)
    .execute(&mut *tx)
    .await?;

    let (created_at,): (String,) = sqlx::query_as("SELECT created_at FROM messages WHERE id = ?")
        .bind(&message_id)
        .fetch_one(&mut *tx)
        .await?;

    if body.contains('@') {
        ctx.jobs
            .enqueue_in_tx(
                &mut tx,
                "notify_mentions",
                json!({
                    "message_id": message_id,
                    "room_id": room_id,
                    "author_id": session.user_id,
                    "author_name": author_name,
                    "body": body,
                }),
            )
            .await?;
    }
    tx.commit().await?;

    let markup = crate::discovered_slabs::_layout::render_message(
        &crate::discovered_slabs::_layout::MessageView {
            id: &message_id,
            author_id: Some(&session.user_id),
            author_name: &author_name,
            body,
            created_at: &created_at,
            attachment_blob_id: None,
            boosts: Some(&[]),
            is_me: false,
            is_threaded: false,
            day_separator: None,
        },
    );

    let topic = format!("room:{room_id}");
    ctx.realtime
        .publish_html(&topic, "message-created", markup.clone().into_string());
    ctx.realtime.publish_json(
        &topic,
        "message.created",
        &json!({
            "id": message_id,
            "room_id": room_id,
            "user_id": session.user_id,
            "author_name": author_name,
            "body": body,
            "attachment_blob_id": Option::<String>::None,
            "created_at": created_at,
        }),
    );

    if !htmx::is_htmx(&headers) {
        return Ok(Redirect::to(&crate::routes::rooms::show_room(&room_id)).into_response());
    }

    Ok(markup.into_response())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn htmx_post_returns_and_broadcasts_escaped_html_over_sse() {
        let app = crate::test_app().await;
        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Campfire",
                    "admin_name": "David",
                    "admin_handle": "dhh",
                    "admin_email": "dhh@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let cookie = setup_res.session_cookie().unwrap();
        let setup: Value = setup_res.json();
        let room_id = setup["general_room_id"].as_str().unwrap();

        let mut rx = app.ctx.realtime.subscribe(&format!("room:{room_id}"));

        let res = app
            .post_form_with_cookie(
                &format!("/web/rooms/{room_id}/messages"),
                &cookie,
                "body=Hello+%3Cb%3Ehtmx%3C%2Fb%3E",
            )
            .await;

        assert_eq!(res.status, StatusCode::OK);
        let html = res.text();
        assert!(html.contains("Hello &lt;b&gt;htmx&lt;/b&gt;"));
        assert!(html.contains("hx-post="));

        let evt = rx.try_recv().expect("expected SSE message-created event");
        assert_eq!(evt.event, "message-created");
        assert!(evt.data.contains("Hello &lt;b&gt;htmx&lt;/b&gt;"));

        let json_evt = rx
            .try_recv()
            .expect("expected JSON message.created event for WS clients");
        assert_eq!(json_evt.event, "message.created");

        // Plain non-HTMX form post redirects cleanly back to the room.
        let plain = app
            .post_plain_form_with_cookie(
                &format!("/web/rooms/{room_id}/messages"),
                &cookie,
                "body=No+JS+message",
            )
            .await;
        assert_eq!(plain.status, StatusCode::SEE_OTHER);
        assert_eq!(
            plain
                .headers
                .get(axum::http::header::LOCATION)
                .and_then(|v| v.to_str().ok()),
            Some(format!("/rooms/{room_id}").as_str())
        );
    }
}
