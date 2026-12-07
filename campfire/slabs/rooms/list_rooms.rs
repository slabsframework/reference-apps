use axum::{extract::State, Json};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/rooms", handle)
        .name("rooms.list_rooms")
        .summary("List all rooms visible to the signed-in user (cached briefly via slabs-cache)")
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct RoomItem {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub is_member: bool,
    pub message_count: i64,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Output {
    pub rooms: Vec<RoomItem>,
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<Json<Output>> {
    let session = ctx.auth.require_session(&jar).await?;
    let user_cache = ctx.cache.scoped(&session.user_id);

    if let Some(cached) = user_cache.get_memory_json::<Output>("rooms_list")? {
        return Ok(Json(cached));
    }

    let rooms: Vec<RoomItem> = sqlx::query_as(
        "SELECT
            r.id,
            r.name,
            r.kind,
            (m.id IS NOT NULL) AS is_member,
            (SELECT COUNT(*) FROM messages msg WHERE msg.room_id = r.id) AS message_count,
            r.created_at
         FROM rooms r
         JOIN users u ON u.id = ?
         LEFT JOIN memberships m ON m.room_id = r.id AND m.user_id = u.id
         WHERE r.account_id = u.account_id
           AND (r.kind = 'open' OR m.id IS NOT NULL)
         ORDER BY r.created_at ASC",
    )
    .bind(&session.user_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let output = Output { rooms };
    user_cache.set_memory_json("rooms_list", &output, 30)?;

    Ok(Json(output))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn list_rooms_hides_closed_rooms_from_non_members_and_counts_messages() {
        let app = crate::test_app().await;

        let anon = app.get("/api/rooms").await;
        assert_eq!(anon.status, StatusCode::UNAUTHORIZED);

        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Rooms List HQ",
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

        app.post_json_with_cookie(
            &format!("/api/rooms/{general_id}/messages"),
            &admin_cookie,
            &json!({ "body": "Hello room" }),
        )
        .await;
        app.post_json_with_cookie(
            "/api/rooms",
            &admin_cookie,
            &json!({ "name": "Secret", "kind": "closed" }),
        )
        .await;

        let admin_rooms: Value = app
            .get_with_cookie("/api/rooms", &admin_cookie)
            .await
            .json();
        let admin_list = admin_rooms["rooms"].as_array().unwrap();
        assert_eq!(admin_list.len(), 2);
        let general = admin_list.iter().find(|r| r["name"] == "General").unwrap();
        assert_eq!(general["message_count"], 1);
        assert_eq!(general["is_member"], true);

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

        let bob_rooms: Value = app.get_with_cookie("/api/rooms", &bob_cookie).await.json();
        let bob_list = bob_rooms["rooms"].as_array().unwrap();
        assert_eq!(bob_list.len(), 1);
        assert_eq!(bob_list[0]["name"], "General");
    }
}
