use axum::{extract::State, http::HeaderMap, response::Response};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;
use std::collections::BTreeMap;

use crate::discovered_slabs::_layout;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/rooms", handle)
        .name("web.create_room_form")
        .summary("HTMX form action creating a new room, setting a signed flash cookie, and redirecting via flash_redirect")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct CreatedRoom {
    id: String,
    account_id: String,
    name: String,
    kind: String,
    creator_id: String,
    created_at: String,
}

fn render_create_room_error(
    ctx: &AppCtx,
    headers: &HeaderMap,
    errors: &BTreeMap<String, Vec<String>>,
) -> Response {
    let partial = maud! {
        div class="space-y-1.5 text-left" {
            (error_summary(errors))
            (field_error(errors, "name"))
        }
    };
    let full_page = _layout::auth(
        ctx,
        "Create room · Campfire",
        None,
        maud! {
            section class="cf-panel cf-shadow space-y-4" {
                h1 class="cf-auth-title" { "Could not create room" }
                (partial)
                div class="pt-2" {
                    a class="cf-btn w-full" href=(crate::routes::rooms::show_home()) { "Back to Campfire" }
                }
            }
        },
    );
    htmx::form_error_response(headers, partial, full_page)
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<Input>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    let name = input.name.trim();
    let mut v = Validate::new();
    v.required("name", name).max_len("name", name, 80);
    if !v.is_empty() {
        return Ok(render_create_room_error(&ctx, &headers, v.errors()));
    }

    let mut tx = ctx.db.begin().await?;
    let (account_id,): (String,) = sqlx::query_as("SELECT account_id FROM users WHERE id = ?")
        .bind(&session.user_id)
        .fetch_one(&mut *tx)
        .await?;

    let room_id = id::new("rm");
    sqlx::query(
        "INSERT INTO rooms (id, account_id, name, kind, creator_id) VALUES (?, ?, ?, 'open', ?)",
    )
    .bind(&room_id)
    .bind(&account_id)
    .bind(name)
    .bind(&session.user_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO memberships (id, room_id, user_id, involvement) VALUES (?, ?, ?, 'everything')",
    )
    .bind(id::new("mem"))
    .bind(&room_id)
    .bind(&session.user_id)
    .execute(&mut *tx)
    .await?;

    let mut cache_users_to_bust = vec![session.user_id.clone()];
    let account_users: Vec<(String,)> = sqlx::query_as("SELECT id FROM users WHERE account_id = ?")
        .bind(&account_id)
        .fetch_all(&mut *tx)
        .await?;
    for (uid,) in account_users {
        if uid == session.user_id {
            continue;
        }
        sqlx::query(
            "INSERT OR IGNORE INTO memberships (id, room_id, user_id, involvement) VALUES (?, ?, ?, 'everything')",
        )
        .bind(id::new("mem"))
        .bind(&room_id)
        .bind(&uid)
        .execute(&mut *tx)
        .await?;
        cache_users_to_bust.push(uid);
    }

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "room.created",
            "room",
            &room_id,
            &json!({ "account_id": account_id, "name": name, "kind": "open" }),
        )
        .await?;

    let room: CreatedRoom = sqlx::query_as(
        "SELECT id, account_id, name, kind, creator_id, created_at FROM rooms WHERE id = ?",
    )
    .bind(&room_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;

    for uid in &cache_users_to_bust {
        ctx.cache.scoped(uid).delete("rooms_list").await?;
    }
    ctx.realtime
        .scoped(&account_id)
        .publish_json("rooms", "room.created", &room);

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        &crate::routes::rooms::show_room(&room_id),
        &Flash::success(format!("Created room #{name}.")),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::{header, StatusCode};
    use serde_json::{json, Value};

    #[tokio::test]
    async fn create_room_form_validates_creates_room_and_sets_hx_redirect() {
        let app = crate::test_app().await;

        let anon = app.post_form("/web/rooms", "name=Engineering").await;
        assert_eq!(anon.status, StatusCode::UNAUTHORIZED);

        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Web Rooms",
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

        let blank = app
            .post_form_with_cookie("/web/rooms", &cookie, "name=+++")
            .await;
        assert_eq!(blank.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(blank.text().contains("data-form-errors=\"true\""));
        assert!(blank.text().contains("data-field-error=\"name\""));

        let blank_plain = app
            .post_plain_form_with_cookie("/web/rooms", &cookie, "name=+++")
            .await;
        assert_eq!(blank_plain.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(blank_plain.text().contains("<!DOCTYPE html>"));

        // Warm the cached room list and subscribe to account events before creation
        let before: Value = app.get_with_cookie("/api/rooms", &cookie).await.json();
        assert_eq!(before["rooms"].as_array().unwrap().len(), 1);
        let mut rx = app.ctx.realtime.scoped(account_id).subscribe("rooms");

        let ok = app
            .post_form_with_cookie("/web/rooms", &cookie, "name=Engineering")
            .await;
        // HTMX gets 200 with HX-Redirect and no Location, so HTMX loads the page itself.
        assert_eq!(ok.status, StatusCode::OK);
        let redirect = ok
            .headers
            .get("hx-redirect")
            .and_then(|v| v.to_str().ok())
            .unwrap();
        assert!(redirect.starts_with("/rooms/rm_"));
        assert!(ok.headers.get(header::LOCATION).is_none());
        assert!(ok.cookie("slabs_flash").is_some());

        let evt = rx.try_recv().expect("expected room.created event");
        assert_eq!(evt.event, "room.created");

        let after: Value = app.get_with_cookie("/api/rooms", &cookie).await.json();
        assert_eq!(after["rooms"].as_array().unwrap().len(), 2);

        let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM rooms WHERE name = ?")
            .bind("Engineering")
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(count, 1);

        // A plain form post still gets the 303 so the slab works with JavaScript off.
        let plain = app
            .post_plain_form_with_cookie("/web/rooms", &cookie, "name=Plain+Form")
            .await;
        assert_eq!(plain.status, StatusCode::SEE_OTHER);
        assert!(plain
            .headers
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|l| l.starts_with("/rooms/rm_")));

        // Existing workspace members are enrolled automatically in web-created rooms.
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
        let bob_before: Value = app.get_with_cookie("/api/rooms", &bob_cookie).await.json();
        let before_len = bob_before["rooms"].as_array().unwrap().len();

        let web_room = app
            .post_form_with_cookie("/web/rooms", &cookie, "name=Watercooler")
            .await;
        assert_eq!(web_room.status, StatusCode::OK);
        let new_room_path = web_room
            .headers
            .get("hx-redirect")
            .and_then(|v| v.to_str().ok())
            .unwrap();

        let bob_after: Value = app.get_with_cookie("/api/rooms", &bob_cookie).await.json();
        assert_eq!(bob_after["rooms"].as_array().unwrap().len(), before_len + 1);
        let bob_view = app.get_with_cookie(new_room_path, &bob_cookie).await;
        assert_eq!(bob_view.status, StatusCode::OK);
        assert!(bob_view.text().contains("Watercooler"));
    }
}
