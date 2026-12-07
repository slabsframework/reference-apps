use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/rooms/{room_id}/join", handle)
        .name("rooms.join_room")
        .summary("Join an open room idempotently and invalidate room list cache")
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub room_id: String,
    pub user_id: String,
    pub joined: bool,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(room_id): Path<String>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let session = ctx.auth.require_session(&jar).await?;

    let mut tx = ctx.db.begin().await?;

    let room: Option<(String,)> = sqlx::query_as(
        "SELECT r.kind
         FROM rooms r
         JOIN users u ON u.id = ?
         WHERE r.id = ? AND r.account_id = u.account_id",
    )
    .bind(&session.user_id)
    .bind(&room_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((kind,)) = room else {
        return Err(SlabError::not_found("room not found"));
    };

    if kind != "open" {
        return Err(SlabError::forbidden(
            "cannot self-join a closed or direct room",
        ));
    }

    let mem_id = id::new("mem");
    sqlx::query(
        "INSERT OR IGNORE INTO memberships (id, room_id, user_id, involvement)
         VALUES (?, ?, ?, 'everything')",
    )
    .bind(&mem_id)
    .bind(&room_id)
    .bind(&session.user_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    ctx.cache
        .scoped(&session.user_id)
        .delete("rooms_list")
        .await?;

    Ok((
        StatusCode::OK,
        Json(Output {
            room_id,
            user_id: session.user_id,
            joined: true,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn join_room_allows_idempotent_open_join_and_blocks_closed_rooms() {
        let app = crate::test_app().await;

        let anon = app.post_json("/api/rooms/rm_any/join", &json!({})).await;
        assert_eq!(anon.status, StatusCode::UNAUTHORIZED);

        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Join HQ",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let admin_cookie = setup_res.session_cookie().unwrap();
        let setup: Value = setup_res.json();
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

        let open_room: Value = app
            .post_json_with_cookie(
                "/api/rooms",
                &admin_cookie,
                &json!({ "name": "Watercooler", "kind": "open" }),
            )
            .await
            .json();
        let open_id = open_room["id"].as_str().unwrap();

        let closed_room: Value = app
            .post_json_with_cookie(
                "/api/rooms",
                &admin_cookie,
                &json!({ "name": "Exec", "kind": "closed" }),
            )
            .await
            .json();
        let closed_id = closed_room["id"].as_str().unwrap();

        let missing = app
            .post_empty_with_cookie("/api/rooms/rm_missing/join", &bob_cookie)
            .await;
        assert_eq!(missing.status, StatusCode::NOT_FOUND);

        let forbidden = app
            .post_empty_with_cookie(&format!("/api/rooms/{closed_id}/join"), &bob_cookie)
            .await;
        assert_eq!(forbidden.status, StatusCode::FORBIDDEN);

        let join1 = app
            .post_empty_with_cookie(&format!("/api/rooms/{open_id}/join"), &bob_cookie)
            .await;
        assert_eq!(join1.status, StatusCode::OK);
        let j1: Value = join1.json();
        assert_eq!(j1["joined"], true);

        let join2 = app
            .post_empty_with_cookie(&format!("/api/rooms/{open_id}/join"), &bob_cookie)
            .await;
        assert_eq!(join2.status, StatusCode::OK);
    }
}
