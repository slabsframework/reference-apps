use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
};
use slabs::prelude::*;
use slabs::test::TestApp;
use std::time::Duration;

async fn boot_empty_app() -> TestApp {
    TestApp::boot(
        "beacon",
        &beacon::MIGRATOR,
        beacon::collect_slabs(),
        beacon::collect_jobs(),
    )
    .await
}

fn extract_csrf_token(html: &str) -> String {
    let marker = "name=\"csrf_token\" value=\"";
    let start = html.find(marker).expect("csrf_token hidden input") + marker.len();
    let end = html[start..].find('"').expect("closing quote");
    html[start..start + end].to_string()
}

fn extract_six_digit_code(text: &str) -> String {
    text.split_whitespace()
        .find(|tok| tok.len() == 6 && tok.chars().all(|c| c.is_ascii_digit()))
        .expect("6-digit verification code in email")
        .to_string()
}

#[tokio::test]
async fn once_first_run_setup_login_monitors_incidents_maintenance_and_subscribers() {
    let app = boot_empty_app().await;

    // 1. Fresh instance: visiting /login redirects straight to /setup.
    app.get("/login").await.assert_redirect("/setup");
    app.get("/setup")
        .await
        .assert_ok()
        .assert_contains("Set up your status page");

    // 2. Claim the instance in one form: no password required.
    let setup_res = app
        .post_plain_form(
            "/setup",
            "site_name=Acme+Status&name=Ada+Lovelace&email=ada@acme.test",
        )
        .await;
    setup_res.assert_redirect("/");
    let ada_cookie = setup_res
        .headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with(&format!("{SESSION_COOKIE_NAME}=")))
        .expect("session cookie")
        .split(';')
        .next()
        .unwrap()
        .to_string();

    // 3. Status page at / shows the configured brand name; /dashboard permanently redirects to /.
    app.get("/")
        .await
        .assert_ok()
        .assert_contains("Acme Status")
        .assert_contains("All systems operational");
    let dash_redirect = app.get("/dashboard").await;
    assert_eq!(dash_redirect.status, StatusCode::PERMANENT_REDIRECT);
    assert_eq!(
        dash_redirect
            .headers
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok()),
        Some("/")
    );

    // 4. Create a monitor with just a URL (one-field onboarding).
    app.post_plain_form_with_cookie("/monitors", &ada_cookie, "url=https://api.acme.test/health")
        .await
        .assert_redirect("/monitors");

    let (monitor_id, monitor_name, expected_status, ping_token_enc): (
        String,
        String,
        i64,
        Option<String>,
    ) = sqlx::query_as(
        "SELECT id, name, expected_status, ping_token_enc FROM monitors ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(app.ctx.db.reader())
    .await
    .unwrap();
    assert_eq!(monitor_name, "api.acme.test");
    assert_eq!(expected_status, 0);
    let ping_token = app
        .ctx
        .auth
        .decrypt_str("monitor_ping", ping_token_enc.as_deref().unwrap())
        .unwrap();

    // 5. Heartbeat /ping/{token} records an operational check without needing HMAC headers.
    let ping_req = Request::builder()
        .method(Method::POST)
        .uri(format!("/ping/{ping_token}"))
        .body(Body::empty())
        .unwrap();
    app.request(ping_req)
        .await
        .assert_ok()
        .assert_contains("\"ok\":true");

    // 6. Schedule a maintenance window and confirm it renders on the public status page.
    let start_at = app.ctx.clock.now_rfc3339();
    let end_at = format_rfc3339(app.ctx.clock.now() + slabs::time::Duration::hours(2));
    app.post_plain_form_with_cookie(
        "/maintenance",
        &ada_cookie,
        &format!(
            "title=Database+upgrade&body_md=Read+replicas+stay+online.&starts_at={start_at}&ends_at={end_at}"
        ),
    )
    .await
    .assert_redirect("/incidents");

    app.get("/")
        .await
        .assert_ok()
        .assert_contains("Database upgrade")
        .assert_contains("Maintenance in progress");

    // 7. Create an incident, post an append-only update, and verify signed inbox respond link.
    app.post_plain_form_with_cookie(
        "/incidents",
        &ada_cookie,
        &format!(
            "title=Checkout+timeouts&status=down&monitor_id={monitor_id}&body_md=Upstream+gateway+is+timing+out."
        ),
    )
    .await;

    let (inc_id,): (String,) =
        sqlx::query_as("SELECT id FROM status_incidents ORDER BY created_at DESC LIMIT 1")
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();

    let respond_path = app
        .ctx
        .auth
        .sign_url(
            &format!("/incidents/{inc_id}/respond"),
            Duration::from_secs(3600),
        )
        .unwrap();
    app.get(&respond_path)
        .await
        .assert_ok()
        .assert_contains("Checkout timeouts");

    app.post_plain_form(
        &respond_path,
        "status=resolved&body_md=Gateway+recovered+after+failover.",
    )
    .await
    .assert_redirect(&format!("/incidents/{inc_id}"));

    app.get(&format!("/incidents/{inc_id}"))
        .await
        .assert_ok()
        .assert_contains("Upstream gateway is timing out.")
        .assert_contains("Gateway recovered after failover.");

    // 8. Shareable /join/{code} lets a teammate join and then sign in via 6-digit email code.
    let (join_code,): (String,) =
        sqlx::query_as("SELECT join_code FROM settings WHERE id = 'default'")
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
    app.get(&format!("/join/{join_code}"))
        .await
        .assert_ok()
        .assert_contains("Join Acme Status");

    let join_res = app
        .post_plain_form(
            &format!("/join/{join_code}"),
            "name=Grace+Hopper&email=grace@acme.test",
        )
        .await;
    join_res.assert_redirect("/");

    // Grace requests a 6-digit login code and signs in without any password.
    app.post_plain_form("/auth/code", "email=grace@acme.test")
        .await
        .assert_redirect("/login");
    assert!(app.drain_jobs().await >= 1);
    let email = app.last_sent_email().await.expect("sign-in code email");
    assert_eq!(email.to_addr, "grace@acme.test");
    let code = extract_six_digit_code(&email.text_body);

    let verify_res = app
        .post_plain_form(
            "/auth/verify",
            &format!("email=grace@acme.test&code={code}"),
        )
        .await;
    verify_res.assert_redirect("/");
    assert!(verify_res.headers.get(header::SET_COOKIE).is_some());

    // 9. Public subscriber double opt-in and one-click unsubscribe.
    app.post_plain_form("/subscribe", "email=customer@acme.test")
        .await
        .assert_redirect("/");
    assert_eq!(app.drain_jobs().await, 1);

    let (sub_id,): (String,) =
        sqlx::query_as("SELECT id FROM subscribers WHERE email = 'customer@acme.test'")
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
    let confirm_signed = app
        .ctx
        .auth
        .sign_url(
            &format!("/subscribe/confirm?id={sub_id}"),
            Duration::from_secs(3600),
        )
        .unwrap();
    app.post_plain_form(&confirm_signed, "")
        .await
        .assert_redirect("/");

    let (confirmed,): (i64,) = sqlx::query_as("SELECT confirmed FROM subscribers WHERE id = ?")
        .bind(&sub_id)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
    assert_eq!(confirmed, 1);

    // 10. Settings page renders with CSRF tokens and bug report widget stays available to signed-in users.
    let settings_res = app.get_with_cookie("/settings", &ada_cookie).await;
    settings_res
        .assert_ok()
        .assert_contains("Acme Status")
        .assert_contains("data-bug-widget");
    let _csrf = extract_csrf_token(&settings_res.text());

    // 11. Built-in bug report endpoint still works for signed-in teammates.
    let boundary = "E2EBUGBOUNDARY";
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"description\"\r\n\r\nStatus strip alignment on mobile.\r\n--{boundary}--\r\n"
    );
    let bug_req = Request::builder()
        .method(Method::POST)
        .uri("/support/report_bug")
        .header(header::COOKIE, &ada_cookie)
        .header(header::ACCEPT, "application/json")
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .unwrap();
    let bug_res = app.request(bug_req).await;
    assert_eq!(bug_res.status, StatusCode::CREATED);
}
