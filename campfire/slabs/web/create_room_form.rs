use axum::{
    extract::State,
    response::{IntoResponse, Response},
    Form,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/rooms", handle)
        .name("web.create_room_form")
        .summary("HTMX form action creating a new room, setting a signed flash cookie, and redirecting via HX-Redirect")
}

#[derive(Debug, Deserialize)]
pub struct Input {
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

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Form(input): Form<Input>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    let name = input.name.trim();
    let mut v = Validate::new();
    v.required("name", name).max_len("name", name, 80);
    v.finish()?;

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

    let room: CreatedRoom = sqlx::query_as(
        "SELECT id, account_id, name, kind, creator_id, created_at FROM rooms WHERE id = ?",
    )
    .bind(&room_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;

    ctx.cache
        .delete(&format!("rooms:list:{}", session.user_id))
        .await?;
    ctx.realtime
        .publish_json(&format!("account:{account_id}"), "room.created", &room);

    let jar = htmx::set_flash(
        &ctx.auth,
        jar,
        &Flash::success(format!("Created room #{name}.")),
    );
    Ok((jar, htmx::redirect(&format!("/rooms/{room_id}"))).into_response())
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{header, Method, Request, StatusCode},
    };
    use serde_json::{json, Value};

    fn form_post(cookie: Option<&str>, body: &str) -> Request<Body> {
        let mut builder = Request::builder()
            .method(Method::POST)
            .uri("/web/rooms")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header("hx-request", "true")
            .header("sec-fetch-site", "same-origin");
        if let Some(c) = cookie {
            builder = builder.header(header::COOKIE, c);
        }
        builder.body(Body::from(body.to_string())).unwrap()
    }

    #[tokio::test]
    async fn create_room_form_validates_creates_room_and_sets_hx_redirect() {
        let app = crate::test_app().await;

        let anon = app.request(form_post(None, "name=Engineering")).await;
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

        let blank = app.request(form_post(Some(&cookie), "name=+++")).await;
        assert_eq!(blank.status, StatusCode::UNPROCESSABLE_ENTITY);

        // Warm the cached room list and subscribe to account events before creation
        let before: Value = app.get_with_cookie("/api/rooms", &cookie).await.json();
        assert_eq!(before["rooms"].as_array().unwrap().len(), 1);
        let mut rx = app.ctx.realtime.subscribe(&format!("account:{account_id}"));

        let ok = app
            .request(form_post(Some(&cookie), "name=Engineering"))
            .await;
        assert_eq!(ok.status, StatusCode::OK);
        let redirect = ok
            .headers
            .get("hx-redirect")
            .and_then(|v| v.to_str().ok())
            .unwrap();
        assert!(redirect.starts_with("/rooms/rm_"));
        assert!(ok.headers.get(header::SET_COOKIE).is_some());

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
    }
}
