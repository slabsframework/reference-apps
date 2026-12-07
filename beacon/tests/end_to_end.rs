use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
};
use serde_json::Value;
use slabs::test::TestApp;

async fn boot_test_app() -> TestApp {
    TestApp::boot(
        "beacon",
        &beacon::MIGRATOR,
        beacon::collect_slabs(),
        beacon::collect_jobs(),
    )
    .await
}

#[tokio::test]
async fn beacon_end_to_end_monitoring_incidents_and_subscriptions_flow() {
    let app = boot_test_app().await;

    // 1. Signup starts an organization, makes that person its admin, and returns a session cookie.
    let signup = app
        .post_plain_form(
            "/signup",
            "name=Admin+Ops&email=admin%40beacon.test&password=super-secret-password",
        )
        .await;
    signup.assert_redirect("/dashboard");
    let admin_cookie = signup
        .session_cookie()
        .expect("signup must issue session cookie");

    // 2. Issue a write-scoped Bearer Personal Access Token and create a monitor via API.
    let token_res = app
        .post_json_with_cookie(
            "/api/tokens",
            &admin_cookie,
            &serde_json::json!({
                "description": "CI monitor sync",
                "permission": "write"
            }),
        )
        .await;
    token_res.assert_created();
    let token_body: Value = token_res.json();
    let bearer = token_body["token"]
        .as_str()
        .expect("token field")
        .to_string();
    assert!(bearer.starts_with("slb_"));

    let create_req = Request::builder()
        .method(Method::POST)
        .uri("/monitors")
        .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
        .header(header::ACCEPT, "application/json")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(
            "name=Public+API&url=https%3A%2F%2Fexample.com%2Fhealth&method=GET&expected_status=200&interval_secs=60&auth_header=Bearer+secret-probe",
        ))
        .expect("request builder");
    let created = app.request(create_req).await;
    created.assert_created();
    let created_json: Value = created.json();
    let monitor_id = created_json["id"].as_str().expect("monitor id").to_string();

    // 3. Public landing page (/) stays isolated to the default org, while the signed-in dashboard
    // (/dashboard) serves HTML and JSON including the new organization's monitor.
    let landing_html = app.get("/").await;
    landing_html.assert_ok();
    landing_html.assert_contains("data-theme=\"system\"");
    landing_html.assert_contains("Uptime monitoring");
    landing_html.assert_contains("on a live status page");
    landing_html.assert_contains("rel=\"canonical\"");
    landing_html.assert_contains("type=\"application/ld+json\"");
    landing_html.assert_contains("rel=\"icon\" type=\"image/x-icon\" href=\"/favicon.ico\"");
    landing_html.assert_contains("type=\"image/svg+xml\"");
    landing_html.assert_contains("rel=\"apple-touch-icon\"");

    app.get("/robots.txt")
        .await
        .assert_ok()
        .assert_header("content-type", "text/plain; charset=utf-8")
        .assert_contains("Sitemap:");

    app.get("/sitemap.xml")
        .await
        .assert_ok()
        .assert_header("content-type", "application/xml; charset=utf-8")
        .assert_contains("<urlset");

    app.get("/llms.txt")
        .await
        .assert_ok()
        .assert_header("content-type", "text/markdown; charset=utf-8")
        .assert_contains("# Beacon Probes");

    app.get("/favicon.ico")
        .await
        .assert_ok()
        .assert_header("content-type", "image/x-icon");

    let public_status_html = app.get("/dashboard").await;
    public_status_html.assert_ok();
    assert!(!public_status_html.text().contains("Public API"));

    let status_html = app.get_with_cookie("/dashboard", &admin_cookie).await;
    status_html.assert_ok();
    status_html.assert_contains("data-theme=\"system\"");
    status_html.assert_contains("Public API");

    let status_json_req = Request::builder()
        .method(Method::GET)
        .uri("/dashboard")
        .header(header::COOKIE, &admin_cookie)
        .header(header::ACCEPT, "application/json")
        .body(Body::empty())
        .expect("json status req");
    let status_json: Value = app.request(status_json_req).await.assert_ok().json();
    assert_eq!(status_json["monitors"].as_array().map(Vec::len), Some(1));

    // 3b. Pause and resume the monitor via HTMX and verify dashboard visibility toggles.
    let pause_req = Request::builder()
        .method(Method::POST)
        .uri(format!("/monitors/{monitor_id}/toggle?from=list"))
        .header(header::COOKIE, &admin_cookie)
        .header("hx-request", "true")
        .body(Body::empty())
        .expect("pause req");
    app.request(pause_req)
        .await
        .assert_ok()
        .assert_contains(">Resume</button>")
        .assert_contains("Paused");

    let paused_status_req = Request::builder()
        .method(Method::GET)
        .uri("/dashboard")
        .header(header::COOKIE, &admin_cookie)
        .header(header::ACCEPT, "application/json")
        .body(Body::empty())
        .expect("paused status req");
    let paused_status_json: Value = app.request(paused_status_req).await.assert_ok().json();
    assert_eq!(
        paused_status_json["monitors"].as_array().map(Vec::len),
        Some(0)
    );

    let resume_req = Request::builder()
        .method(Method::POST)
        .uri(format!("/monitors/{monitor_id}/toggle?from=show"))
        .header(header::COOKIE, &admin_cookie)
        .header("hx-request", "true")
        .body(Body::empty())
        .expect("resume req");
    app.request(resume_req)
        .await
        .assert_ok()
        .assert_contains(">Pause</button>");

    let resumed_status_req = Request::builder()
        .method(Method::GET)
        .uri("/dashboard")
        .header(header::COOKIE, &admin_cookie)
        .header(header::ACCEPT, "application/json")
        .body(Body::empty())
        .expect("resumed status req");
    let resumed_status_json: Value = app.request(resumed_status_req).await.assert_ok().json();
    assert_eq!(
        resumed_status_json["monitors"].as_array().map(Vec::len),
        Some(1)
    );

    // 4. Declare an incident, update it with matching version, and reject stale version (409).
    let inc_req = Request::builder()
        .method(Method::POST)
        .uri("/incidents")
        .header(header::COOKIE, &admin_cookie)
        .header(header::ACCEPT, "application/json")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(format!(
            "title=Elevated+API+Latency&severity=major&body_md=Investigating+edge+timeouts.&monitor_id={monitor_id}"
        )))
        .expect("incident req");
    let inc_res = app.request(inc_req).await;
    inc_res.assert_created();
    let inc_json: Value = inc_res.json();
    let incident_id = inc_json["id"].as_str().expect("incident id").to_string();

    let update_ok = app
        .post_plain_form_with_cookie(
            &format!("/incidents/{incident_id}/edit"),
            &admin_cookie,
            "status=monitoring&severity=major&body_md=Fix+deployed.&version=1",
        )
        .await;
    update_ok.assert_redirect(&format!("/incidents/{incident_id}"));

    let stale_update = app
        .post_plain_form_with_cookie(
            &format!("/incidents/{incident_id}/edit"),
            &admin_cookie,
            "status=resolved&severity=major&body_md=Stale+write.&version=1",
        )
        .await;
    stale_update.assert_status(StatusCode::CONFLICT);

    // 5. Subscribe an email, drain the confirmation email job, and confirm via signed URL.
    let sub_res = app
        .post_plain_form("/subscribe", "email=watcher%40example.com")
        .await;
    sub_res.assert_redirect("/dashboard");

    // Drain only send_alert_email for watcher@example.com (signup also enqueues a verification email).
    let enqueued = app.enqueued_jobs().await;
    let alert_job = enqueued
        .iter()
        .find(|j| {
            j.job_name == "send_alert_email" && j.payload_json.contains("watcher@example.com")
        })
        .expect("confirmation email job should be enqueued");
    let payload: Value = serde_json::from_str(&alert_job.payload_json).expect("valid job payload");
    let confirm_url = payload["cta_url"]
        .as_str()
        .expect("cta_url in confirmation payload")
        .to_string();
    assert!(
        confirm_url.starts_with("http://") || confirm_url.starts_with("https://"),
        "confirmation email must contain a full URL, got: {confirm_url}"
    );
    app.run_job_now("send_alert_email", payload).await;

    let sent = app.sent_emails().await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to_addr, "watcher@example.com");

    // GET renders confirmation page safely; POST confirms the subscription.
    app.get(&confirm_url)
        .await
        .assert_ok()
        .assert_contains("Confirm subscription");
    let confirm_res = app.post_plain_form(&confirm_url, "").await;
    confirm_res.assert_redirect("/dashboard");

    // 6. Verify audit log captured signup, token creation, monitor creation, and incident actions.
    let audits = app.audit_entries(20).await;
    assert!(audits.iter().any(|a| a.action == "user.signup"));
    assert!(audits.iter().any(|a| a.action == "monitor.created"));
    assert!(audits.iter().any(|a| a.action == "monitor.paused"));
    assert!(audits.iter().any(|a| a.action == "monitor.resumed"));
    assert!(audits.iter().any(|a| a.action == "incident.created"));
}
