use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
};
use serde_json::{json, Value};
use slabs::time::OffsetDateTime;
use slabs::webhooks::Webhooks;

#[tokio::test]
async fn fizzy_full_workflow_magic_link_bearer_filters_webhooks_and_entropy() {
    let app = fizzy::test_app().await;

    // 1. Magic-link sign-up bootstraps workspace, admin, and Product board with 3 columns
    app.post_json(
        "/api/auth/magic-link",
        &json!({ "email": "dhh@37signals.com" }),
    )
    .await;
    let code = app.sent_emails().await[0]
        .subject
        .rsplit(": ")
        .next()
        .unwrap()
        .to_string();

    let auth_res = app
        .post_json(
            "/api/auth/magic-link/consume",
            &json!({ "email": "dhh@37signals.com", "code": code, "name": "David", "account_name": "37signals" }),
        )
        .await;
    assert_eq!(auth_res.status, StatusCode::OK);
    let cookie = auth_res.session_cookie().unwrap();
    let user: Value = auth_res.json();
    let user_id = user["user_id"].as_str().unwrap().to_string();
    let board_id = user["default_board_id"].as_str().unwrap().to_string();

    // 2. Issue a Personal Access Token (Bearer) for CLI / AI agent parity
    let pat_res = app
        .post_json_with_cookie(
            "/api/my/access-tokens",
            &cookie,
            &json!({ "description": "fizzy-cli", "permission": "write" }),
        )
        .await;
    assert_eq!(pat_res.status, StatusCode::CREATED);
    let pat: Value = pat_res.json();
    let bearer = pat["token"].as_str().unwrap().to_string();

    // Read boards using Bearer token (no cookie!)
    let boards: Value = app.get_with_bearer("/api/boards", &bearer).await.json();
    let columns = boards["boards"][0]["columns"].as_array().unwrap();
    assert_eq!(columns.len(), 3);
    let in_progress_col_id = columns[1]["id"].as_str().unwrap().to_string();

    // 3. Register a signed outbound webhook on the board
    let wh_res = app
        .post_json_with_bearer(
            &format!("/api/boards/{board_id}/webhooks"),
            &bearer,
            &json!({
                "name": "Campfire Bridge",
                "url": "https://chat.example.com/webhooks/fizzy",
                "subscribed_actions": ["card_published", "card_triaged", "card_closed", "card_auto_postponed"]
            }),
        )
        .await;
    assert_eq!(wh_res.status, StatusCode::CREATED);
    let wh: Value = wh_res.json();
    let webhook_id = wh["id"].as_str().unwrap().to_string();
    let signing_secret = wh["signing_secret"].as_str().unwrap().to_string();

    // 4. Create two cards via Bearer token; check atomic sequential numbers #1 and #2
    let card1: Value = app
        .post_json_with_bearer(
            &format!("/api/boards/{board_id}/cards"),
            &bearer,
            &json!({
                "title": "Build Slabs Transaction Script framework",
                "description": "Extract reusable batteries from Campfire and Fizzy"
            }),
        )
        .await
        .json();
    assert_eq!(card1["number"], 1);
    let card1_id = card1["id"].as_str().unwrap().to_string();

    let card2: Value = app
        .post_json_with_bearer(
            &format!("/api/boards/{board_id}/cards"),
            &bearer,
            &json!({ "title": "Stale idea that should auto-postpone" }),
        )
        .await
        .json();
    assert_eq!(card2["number"], 2);
    let card2_id = card2["id"].as_str().unwrap().to_string();

    // 5. Exercise card lifecycle slabs: triage, tag, assign, gold, pin, steps, comment
    let triage_res = app
        .post_json_with_cookie(
            &format!("/api/cards/{card1_id}/triage"),
            &cookie,
            &json!({ "column_id": in_progress_col_id }),
        )
        .await;
    assert_eq!(triage_res.status, StatusCode::OK);

    app.post_json_with_cookie(
        &format!("/api/cards/{card1_id}/tags"),
        &cookie,
        &json!({ "title": "rust" }),
    )
    .await;
    app.post_json_with_cookie(
        &format!("/api/cards/{card1_id}/assignments"),
        &cookie,
        &json!({ "assignee_id": user_id }),
    )
    .await;
    app.post_empty_with_cookie(&format!("/api/cards/{card1_id}/goldness"), &cookie)
        .await;
    app.post_empty_with_cookie(&format!("/api/cards/{card1_id}/pin"), &cookie)
        .await;

    let step: Value = app
        .post_json_with_cookie(
            &format!("/api/cards/{card1_id}/steps"),
            &cookie,
            &json!({ "content": "Extract slabs-webhooks" }),
        )
        .await
        .json();
    let step_id = step["id"].as_str().unwrap();
    let step_patch = app
        .patch_json_with_cookie(
            &format!("/api/cards/{card1_id}/steps/{step_id}"),
            &cookie,
            &json!({ "completed": true }),
        )
        .await;
    assert_eq!(step_patch.status, StatusCode::OK);

    app.post_json_with_cookie(
        &format!("/api/cards/{card1_id}/comments"),
        &cookie,
        &json!({ "body": "Zero ORM and zero model concerns!" }),
    )
    .await;

    // 6. Test multi-dimensional raw SQL filter (board + column + tag + assignee + golden + pinned + FTS5!)
    let filtered: Value = app
        .get_with_bearer(
            &format!(
                "/api/cards?board_id={board_id}&column_id={in_progress_col_id}&tag=rust&assignee_id={user_id}&golden=true&pinned=true&q=batteries"
            ),
            &bearer,
        )
        .await
        .json();
    let hits = filtered["cards"].as_array().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["id"], card1_id);
    assert_eq!(hits[0]["steps_done"], 1);
    assert_eq!(hits[0]["comments_count"], 1);

    // 7. Close & Reopen card1
    let close_res = app
        .post_empty_with_cookie(&format!("/api/cards/{card1_id}/closure"), &cookie)
        .await;
    assert_eq!(close_res.status, StatusCode::OK);
    let closed_list: Value = app
        .get_with_bearer("/api/cards?state=closed", &bearer)
        .await
        .json();
    assert_eq!(closed_list["cards"].as_array().unwrap().len(), 1);

    let reopen_res = app
        .delete_with_cookie(&format!("/api/cards/{card1_id}/closure"), &cookie)
        .await;
    assert_eq!(reopen_res.status, StatusCode::OK);

    // 8. Run Fizzy entropy sweep simulating 35 days elapsed -> both active cards auto-postpone to Not Now
    app.run_job_now(
        "auto_postpone_stale_cards",
        json!({ "simulate_days_elapsed": 35 }),
    )
    .await;

    let not_now: Value = app
        .get_with_bearer("/api/cards?state=not_now", &bearer)
        .await
        .json();
    assert_eq!(not_now["cards"].as_array().unwrap().len(), 2);
    assert!(not_now["cards"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["id"] == card2_id));

    // 9. Drain queued webhook delivery jobs and verify HMAC-SHA256 signature integrity!
    let drained = app.drain_jobs().await;
    assert!(drained > 0);

    let deliveries_res: Value = app
        .get_with_bearer(
            &format!("/api/boards/{board_id}/webhooks/{webhook_id}/deliveries"),
            &bearer,
        )
        .await
        .json();
    let deliveries = deliveries_res["deliveries"].as_array().unwrap();
    assert!(deliveries.len() >= 4);
    for d in deliveries {
        assert_eq!(d["status"], "delivered");
        let expected_sig = slabs::webhooks::Webhooks::sign_payload(
            &signing_secret,
            d["payload_json"].as_str().unwrap(),
        );
        assert_eq!(d["signature"].as_str().unwrap(), expected_sig);
    }

    // 10. Activity timeline recorded every transition explicitly
    let events: Value = app
        .get_with_bearer(&format!("/api/events?board_id={board_id}"), &bearer)
        .await
        .json();
    assert!(events["events"].as_array().unwrap().len() >= 6);

    // 11. Request ID header is attached automatically + rate limiter enforces 429 + Retry-After
    let health = app.get("/_slabs/health").await;
    let req_id = health
        .headers
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .expect("x-request-id header");
    assert!(req_id.starts_with("req_"));

    // 12. PWA manifest, service worker, and OpenAPI 3.1 export
    let pwa_manifest = app.get("/manifest.webmanifest").await;
    assert_eq!(pwa_manifest.status, StatusCode::OK);
    let pwa_json: Value = pwa_manifest.json();
    assert_eq!(pwa_json["name"], "Fizzy");
    assert_eq!(pwa_json["display"], "standalone");

    let sw = app.get("/sw.js").await;
    assert_eq!(sw.status, StatusCode::OK);
    let sw_text = sw.text();
    assert!(sw_text.contains("fizzy-v1"));
    assert!(sw_text.contains("url.origin !== self.location.origin"));

    let openapi: Value = app.get("/_slabs/openapi.json").await.json();
    assert_eq!(openapi["openapi"], "3.1.0");
    assert_eq!(openapi["info"]["title"], "fizzy");
    assert_eq!(
        openapi["paths"]["/api/boards/{board_id}/cards"]["post"]["requestBody"]["content"]
            ["application/json"]["schema"]["required"][0],
        "title"
    );

    // 13. Multi-field Validate 422 response & transactional card audit log
    let invalid_card = app
        .post_json_with_bearer(
            &format!("/api/boards/{board_id}/cards"),
            &bearer,
            &json!({ "title": "   " }),
        )
        .await;
    assert_eq!(invalid_card.status, StatusCode::UNPROCESSABLE_ENTITY);
    let invalid_body: Value = invalid_card.json();
    assert_eq!(invalid_body["error"], "validation_error");
    assert!(invalid_body["fields"]["title"].is_array());

    let audit_res: Value = app
        .get_with_bearer(&format!("/api/cards/{card1_id}/audit"), &bearer)
        .await
        .json();
    let audit_entries = audit_res["entries"].as_array().unwrap();
    assert_eq!(audit_entries.len(), 1);
    assert_eq!(audit_entries[0]["action"], "card.created");
    assert_eq!(audit_entries[0]["target_id"], card1_id);

    // 14. Inbound webhook timestamp-bound HMAC verification, timestamp window, and replay idempotency
    let inbound_secret = std::env::var("SLABS_INBOUND_WEBHOOK_SECRET")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "whsec_fizzy_test_inbound_secret".to_string());
    let inbound_body = json!({
        "event_id": "evt_inbound_001",
        "event_type": "external.sync",
        "data": { "board_id": board_id }
    })
    .to_string();
    let now_ts_unix = OffsetDateTime::now_utc().unix_timestamp();
    let now_ts = now_ts_unix.to_string();
    let inbound_sig = Webhooks::sign_payload(&inbound_secret, &format!("{now_ts}.{inbound_body}"));

    let inbound_first = app
        .request(
            Request::builder()
                .method(Method::POST)
                .uri("/api/webhooks/inbound")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-slabs-timestamp", &now_ts)
                .header("x-slabs-signature", &inbound_sig)
                .body(Body::from(inbound_body.clone()))
                .unwrap(),
        )
        .await;
    assert_eq!(inbound_first.status, StatusCode::OK);
    let inbound_first_json: Value = inbound_first.json();
    assert_eq!(inbound_first_json["status"], "processed");

    let inbound_replay = app
        .request(
            Request::builder()
                .method(Method::POST)
                .uri("/api/webhooks/inbound")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-slabs-timestamp", &now_ts)
                .header("x-slabs-signature", &inbound_sig)
                .body(Body::from(inbound_body.clone()))
                .unwrap(),
        )
        .await;
    assert_eq!(inbound_replay.status, StatusCode::OK);
    let inbound_replay_json: Value = inbound_replay.json();
    assert_eq!(inbound_replay_json["status"], "duplicate");

    let inbound_bad_sig = app
        .request(
            Request::builder()
                .method(Method::POST)
                .uri("/api/webhooks/inbound")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-slabs-timestamp", &now_ts)
                .header("x-slabs-signature", "sha256=0000")
                .body(Body::from(inbound_body.clone()))
                .unwrap(),
        )
        .await;
    assert_eq!(inbound_bad_sig.status, StatusCode::UNAUTHORIZED);

    let stale_ts = (OffsetDateTime::now_utc().unix_timestamp() - 900).to_string();
    let inbound_stale = app
        .request(
            Request::builder()
                .method(Method::POST)
                .uri("/api/webhooks/inbound")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-slabs-timestamp", &stale_ts)
                .header("x-slabs-signature", &inbound_sig)
                .body(Body::from(inbound_body))
                .unwrap(),
        )
        .await;
    assert_eq!(inbound_stale.status, StatusCode::UNAUTHORIZED);

    for _ in 0..5 {
        let ok = app
            .post_json(
                "/api/auth/magic-link",
                &json!({ "email": "spam@example.com" }),
            )
            .await;
        assert_eq!(ok.status, StatusCode::CREATED);
    }
    let throttled = app
        .post_json(
            "/api/auth/magic-link",
            &json!({ "email": "spam@example.com" }),
        )
        .await;
    assert_eq!(throttled.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(throttled.headers.contains_key("retry-after"));
}
