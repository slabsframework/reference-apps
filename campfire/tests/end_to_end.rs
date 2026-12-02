use axum::http::StatusCode;
use serde_json::{json, Value};

#[tokio::test]
async fn full_campfire_batteries_end_to_end() {
    let app = campfire::test_app().await;

    // 1. Health & Manifest introspection
    let health = app.get("/_slabs/health").await;
    assert_eq!(health.status, StatusCode::OK);
    let manifest: Value = app.get("/_slabs/manifest").await.json();
    assert_eq!(manifest["app_name"], "campfire");
    assert!(manifest["routes"].as_array().unwrap().len() >= 18);
    assert_eq!(manifest["jobs"].as_array().unwrap().len(), 2);

    // 2. First-run setup
    let setup_res = app
        .post_json(
            "/api/setup",
            &json!({
                "account_name": "37signals",
                "admin_name": "David",
                "admin_handle": "dhh",
                "admin_email": "dhh@example.com",
                "password": "password123"
            }),
        )
        .await;
    assert_eq!(setup_res.status, StatusCode::CREATED);
    let dhh_cookie = setup_res.session_cookie().unwrap();
    let setup: Value = setup_res.json();
    let join_code = setup["join_code"].as_str().unwrap();

    // 3. Create a new open room
    let room_res = app
        .post_json_with_cookie(
            "/api/rooms",
            &dhh_cookie,
            &json!({ "name": "Engineering", "kind": "open" }),
        )
        .await;
    assert_eq!(room_res.status, StatusCode::CREATED);
    let room: Value = room_res.json();
    let eng_room_id = room["id"].as_str().unwrap();

    // 4. Sign up a second member (auto-joins open rooms + enqueues welcome email)
    let signup_res = app
        .post_json(
            "/api/auth/sign-up",
            &json!({
                "join_code": join_code,
                "name": "Jason",
                "handle": "jason",
                "email": "jason@example.com",
                "password": "password123"
            }),
        )
        .await;
    assert_eq!(signup_res.status, StatusCode::CREATED);
    let jason_cookie = signup_res.session_cookie().unwrap();

    // 5. Post a message mentioning @jason and toggle an emoji boost
    let msg_res = app
        .post_json_with_cookie(
            &format!("/api/rooms/{eng_room_id}/messages"),
            &dhh_cookie,
            &json!({ "body": "Shipping slabs framework today @jason!" }),
        )
        .await;
    assert_eq!(msg_res.status, StatusCode::CREATED);
    let msg: Value = msg_res.json();
    let msg_id = msg["id"].as_str().unwrap();

    let boost_on: Value = app
        .post_json_with_cookie(
            &format!("/api/messages/{msg_id}/boosts"),
            &jason_cookie,
            &json!({ "emoji": "🔥" }),
        )
        .await
        .json();
    assert_eq!(boost_on["active"], true);
    assert_eq!(boost_on["count"], 1);

    let feed: Value = app
        .get_with_cookie(&format!("/api/rooms/{eng_room_id}/messages"), &jason_cookie)
        .await
        .json();
    assert_eq!(feed["messages"].as_array().unwrap().len(), 1);
    assert_eq!(feed["messages"][0]["boosts"][0]["emoji"], "🔥");

    // 6. Toggle boost off
    let boost_off: Value = app
        .post_json_with_cookie(
            &format!("/api/messages/{msg_id}/boosts"),
            &jason_cookie,
            &json!({ "emoji": "🔥" }),
        )
        .await
        .json();
    assert_eq!(boost_off["active"], false);
    assert_eq!(boost_off["count"], 0);

    // 7. Drain background jobs (welcome email + mention notification)
    let processed = app.drain_jobs().await;
    assert_eq!(processed, 2);
    let outbox: Value = app.get("/_slabs/mail").await.json();
    assert_eq!(outbox["emails"].as_array().unwrap().len(), 2);

    // 8. Sign out invalidates session
    let signout = app
        .post_empty_with_cookie("/api/auth/sign-out", &jason_cookie)
        .await;
    assert_eq!(signout.status, StatusCode::OK);
    let me_after = app.get_with_cookie("/api/auth/me", &jason_cookie).await;
    assert_eq!(me_after.status, StatusCode::UNAUTHORIZED);

    // 9. Schema dump produces deterministic SQL ground truth
    let schema = app.ctx.db.dump_schema_sql().await.unwrap();
    assert!(schema.contains("CREATE TABLE messages"));
    assert!(schema.contains("messages_fts"));
}
