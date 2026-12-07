use axum::{extract::State, http::StatusCode, Json};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/rooms", handle)
        .name("rooms.create_room")
        .summary("Create an open, closed, or direct room, enroll creator, bust cache, and publish realtime event")
        .input_schema(json!({
            "type": "object",
            "required": ["name"],
            "properties": {
                "name": { "type": "string", "minLength": 1, "maxLength": 80 },
                "kind": { "type": "string", "enum": ["open", "closed", "direct"], "default": "open" }
            }
        }))
        .output_schema(json!({
            "type": "object",
            "required": ["id", "account_id", "name", "kind", "creator_id", "created_at"],
            "properties": {
                "id": { "type": "string" },
                "account_id": { "type": "string" },
                "name": { "type": "string" },
                "kind": { "type": "string" },
                "creator_id": { "type": "string" },
                "created_at": { "type": "string" }
            }
        }))
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub name: String,
    #[serde(default = "default_kind")]
    pub kind: String,
}

fn default_kind() -> String {
    "open".to_string()
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Output {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub kind: String,
    pub creator_id: String,
    pub created_at: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let session = ctx.auth.require_session(&jar).await?;
    let name = input.name.trim();
    let mut v = Validate::new();
    v.required("name", name).max_len("name", name, 80).one_of(
        "kind",
        &input.kind,
        &["open", "closed", "direct"],
    );
    v.finish()?;

    let mut tx = ctx.db.begin().await?;

    let (account_id,): (String,) = sqlx::query_as("SELECT account_id FROM users WHERE id = ?")
        .bind(&session.user_id)
        .fetch_one(&mut *tx)
        .await?;

    let room_id = id::new("rm");
    sqlx::query(
        "INSERT INTO rooms (id, account_id, name, kind, creator_id)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&room_id)
    .bind(&account_id)
    .bind(name)
    .bind(&input.kind)
    .bind(&session.user_id)
    .execute(&mut *tx)
    .await?;

    let mem_id = id::new("mem");
    sqlx::query(
        "INSERT INTO memberships (id, room_id, user_id, involvement)
         VALUES (?, ?, ?, 'everything')",
    )
    .bind(&mem_id)
    .bind(&room_id)
    .bind(&session.user_id)
    .execute(&mut *tx)
    .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "room.created",
            "room",
            &room_id,
            &json!({ "account_id": account_id, "name": name, "kind": input.kind }),
        )
        .await?;

    let room: Output = sqlx::query_as(
        "SELECT id, account_id, name, kind, creator_id, created_at FROM rooms WHERE id = ?",
    )
    .bind(&room_id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;

    ctx.cache
        .scoped(&session.user_id)
        .delete("rooms_list")
        .await?;
    ctx.realtime
        .scoped(&account_id)
        .publish_json("rooms", "room.created", &room);

    Ok((StatusCode::CREATED, Json(room)))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn create_room_validates_enrolls_creator_invalidates_cache_and_publishes() {
        let app = crate::test_app().await;

        let anon = app
            .post_json("/api/rooms", &json!({ "name": "Design" }))
            .await;
        assert_eq!(anon.status, StatusCode::UNAUTHORIZED);

        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Rooms HQ",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let cookie = setup_res.session_cookie().unwrap();
        let setup: Value = setup_res.json();
        let account_id = setup["account_id"].as_str().unwrap();

        let bad_kind = app
            .post_json_with_cookie(
                "/api/rooms",
                &cookie,
                &json!({ "name": "Design", "kind": "secret" }),
            )
            .await;
        assert_eq!(bad_kind.status, StatusCode::UNPROCESSABLE_ENTITY);

        // Warm the cached room list before creation
        let before: Value = app.get_with_cookie("/api/rooms", &cookie).await.json();
        assert_eq!(before["rooms"].as_array().unwrap().len(), 1);

        let mut rx = app.ctx.realtime.scoped(account_id).subscribe("rooms");

        let created = app
            .post_json_with_cookie(
                "/api/rooms",
                &cookie,
                &json!({ "name": "Design", "kind": "closed" }),
            )
            .await;
        assert_eq!(created.status, StatusCode::CREATED);
        let room: Value = created.json();
        assert!(room["id"].as_str().unwrap().starts_with("rm_"));
        assert_eq!(room["name"], "Design");
        assert_eq!(room["kind"], "closed");

        let evt = rx.try_recv().expect("expected room.created event");
        assert_eq!(evt.event, "room.created");

        let after: Value = app.get_with_cookie("/api/rooms", &cookie).await.json();
        assert_eq!(after["rooms"].as_array().unwrap().len(), 2);

        let room_id = room["id"].as_str().unwrap();
        let audits = app.audit_entries(10).await;
        assert!(audits
            .iter()
            .any(|entry| entry.action == "room.created" && entry.target_id == room_id));
    }
}
