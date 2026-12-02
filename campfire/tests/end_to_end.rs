use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
};
use serde_json::{json, Value};

#[tokio::test]
async fn full_campfire_batteries_end_to_end() {
    let app = campfire::test_app().await;

    // 1. Health, Manifest, PWA, and OpenAPI 3.1 introspection
    let health = app.get("/_slabs/health").await;
    assert_eq!(health.status, StatusCode::OK);
    let manifest: Value = app.get("/_slabs/manifest").await.json();
    assert_eq!(manifest["app_name"], "campfire");
    assert!(manifest["routes"].as_array().unwrap().len() >= 20);
    assert_eq!(manifest["jobs"].as_array().unwrap().len(), 2);

    let pwa_manifest = app.get("/manifest.webmanifest").await;
    assert_eq!(pwa_manifest.status, StatusCode::OK);
    let pwa_json: Value = pwa_manifest.json();
    assert_eq!(pwa_json["display"], "standalone");
    assert_eq!(pwa_json["name"], "Campfire");

    let sw = app.get("/service-worker.js").await;
    assert_eq!(sw.status, StatusCode::OK);
    assert!(sw.text().contains("campfire-v1"));

    let openapi: Value = app.get("/_slabs/openapi.json").await.json();
    assert_eq!(openapi["openapi"], "3.1.0");
    assert_eq!(openapi["info"]["title"], "campfire");
    assert_eq!(
        openapi["paths"]["/api/rooms"]["post"]["requestBody"]["content"]["application/json"]
            ["schema"]["required"][0],
        "name"
    );
    assert_eq!(
        openapi["paths"]["/api/rooms"]["post"]["responses"]["200"]["content"]["application/json"]
            ["schema"]["properties"]["id"]["type"],
        "string"
    );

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

    // 3. Multi-field Validate 422 response on sign-up and room creation
    let bad_signup = app
        .post_json(
            "/api/auth/sign-up",
            &json!({
                "join_code": join_code,
                "name": "   ",
                "handle": "bad handle!",
                "email": "not-an-email",
                "password": "short"
            }),
        )
        .await;
    assert_eq!(bad_signup.status, StatusCode::UNPROCESSABLE_ENTITY);
    let bad_signup_body: Value = bad_signup.json();
    assert_eq!(bad_signup_body["error"], "validation_error");
    assert!(bad_signup_body["fields"]["name"].is_array());
    assert!(bad_signup_body["fields"]["handle"].is_array());
    assert!(bad_signup_body["fields"]["email"].is_array());
    assert!(bad_signup_body["fields"]["password"].is_array());

    let bad_room = app
        .post_json_with_cookie(
            "/api/rooms",
            &dhh_cookie,
            &json!({ "name": "   ", "kind": "secret" }),
        )
        .await;
    assert_eq!(bad_room.status, StatusCode::UNPROCESSABLE_ENTITY);
    let bad_room_body: Value = bad_room.json();
    assert!(bad_room_body["fields"]["name"].is_array());
    assert!(bad_room_body["fields"]["kind"].is_array());

    // 4. Create a new open room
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

    // 5. Sign up a second member (auto-joins open rooms + enqueues welcome email)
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

    // 6. Post a message mentioning @jason and toggle an emoji boost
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
    assert_eq!(feed["has_more"], false);
    assert!(feed["next_cursor"].is_null());

    // 7. Toggle boost off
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

    // 8. Cursor pagination across multiple messages
    for idx in 1..=3 {
        let extra = app
            .post_json_with_cookie(
                &format!("/api/rooms/{eng_room_id}/messages"),
                &dhh_cookie,
                &json!({ "body": format!("Paginated update #{idx}") }),
            )
            .await;
        assert_eq!(extra.status, StatusCode::CREATED);
    }

    let page1: Value = app
        .get_with_cookie(
            &format!("/api/rooms/{eng_room_id}/messages?limit=2"),
            &jason_cookie,
        )
        .await
        .json();
    assert_eq!(page1["messages"].as_array().unwrap().len(), 2);
    assert_eq!(page1["has_more"], true);
    let cursor = page1["next_cursor"].as_str().expect("next_cursor");

    let page2: Value = app
        .get_with_cookie(
            &format!("/api/rooms/{eng_room_id}/messages?limit=2&cursor={cursor}"),
            &jason_cookie,
        )
        .await
        .json();
    assert_eq!(page2["messages"].as_array().unwrap().len(), 2);
    assert_eq!(page2["has_more"], false);
    assert!(page2["next_cursor"].is_null());
    assert_ne!(page1["messages"][0]["id"], page2["messages"][0]["id"]);
    assert_ne!(page1["messages"][0]["id"], page2["messages"][1]["id"]);

    // 9. Multipart upload returns signed_url usable without a session cookie
    let boundary = "----CampfireUploadBoundary";
    let mp_body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"hello.txt\"\r\nContent-Type: text/plain\r\n\r\nsigned campfire bytes\r\n--{boundary}--\r\n"
    );
    let upload_req = Request::builder()
        .method(Method::POST)
        .uri("/api/uploads")
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .header(header::COOKIE, &dhh_cookie)
        .body(Body::from(mp_body))
        .unwrap();
    let upload_res = app.request(upload_req).await;
    assert_eq!(upload_res.status, StatusCode::CREATED);
    let uploaded: Value = upload_res.json();
    let signed_url = uploaded["signed_url"].as_str().expect("signed_url");
    let blob_id = uploaded["id"].as_str().expect("blob id");

    let unauth_dl = app.get(&format!("/uploads/{blob_id}")).await;
    assert_eq!(unauth_dl.status, StatusCode::UNAUTHORIZED);

    let signed_dl = app.get(signed_url).await;
    assert_eq!(signed_dl.status, StatusCode::OK);
    assert_eq!(signed_dl.text(), "signed campfire bytes");

    let bad_token_dl = app
        .get(&format!("/uploads/{blob_id}?token=bad.token"))
        .await;
    assert_eq!(bad_token_dl.status, StatusCode::UNAUTHORIZED);

    // 10. Flash cookie roundtrip via HTMX room creation -> room page render
    let create_form = app
        .post_form_with_cookie("/web/rooms", &dhh_cookie, "name=Launch+Pad")
        .await;
    assert_eq!(create_form.status, StatusCode::OK);
    let redirect_path = create_form
        .headers
        .get("hx-redirect")
        .and_then(|v| v.to_str().ok())
        .expect("hx-redirect header")
        .to_string();
    let flash_cookie = create_form
        .headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .filter_map(|s| s.split(';').next())
        .find(|pair| pair.starts_with("slabs_flash="))
        .expect("slabs_flash cookie")
        .to_string();

    let room_page = app
        .get_with_cookie(&redirect_path, &format!("{dhh_cookie}; {flash_cookie}"))
        .await;
    assert_eq!(room_page.status, StatusCode::OK);
    assert!(room_page.text().contains("Created room #Launch Pad."));

    // 11. Drain background jobs (welcome email + mention notification)
    let processed = app.drain_jobs().await;
    assert_eq!(processed, 2);
    let outbox: Value = app.get("/_slabs/mail").await.json();
    assert_eq!(outbox["emails"].as_array().unwrap().len(), 2);

    // 12. Sign out invalidates session
    let signout = app
        .post_empty_with_cookie("/api/auth/sign-out", &jason_cookie)
        .await;
    assert_eq!(signout.status, StatusCode::OK);
    let me_after = app.get_with_cookie("/api/auth/me", &jason_cookie).await;
    assert_eq!(me_after.status, StatusCode::UNAUTHORIZED);

    // 13. Schema dump produces deterministic SQL ground truth
    let schema = app.ctx.db.dump_schema_sql().await.unwrap();
    assert!(schema.contains("CREATE TABLE messages"));
    assert!(schema.contains("messages_fts"));
}
