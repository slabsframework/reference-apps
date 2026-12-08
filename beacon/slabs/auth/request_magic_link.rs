use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

const MAGIC_LINK_PURPOSE: &str = "login";
const MAGIC_LINK_TTL_MINUTES: i64 = 15;
/// Gmail's copy-code extractor skips an all-letter token, so reissue until the
/// code contains a digit. Each issue replaces the previous code for this email.
const SIGN_IN_CODE_ATTEMPTS: usize = 16;

pub fn slab() -> SlabDef {
    SlabDef::post("/auth/magic-link", handle)
        .name("auth.request_magic_link")
        .summary("Issue a one-time passwordless sign-in code and enqueue delivery")
        .public()
}

#[derive(Debug, Deserialize)]
struct MagicLinkRequest {
    #[serde(default)]
    email: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<MagicLinkRequest>,
) -> SlabResult<Response> {
    let email = input.email.trim().to_lowercase();

    let mut v = Validate::new();
    v.email("email", &email);
    v.finish()?;

    ctx.rate_limit.check_in("magic_link_ip", &ip, 10, 300)?;
    ctx.rate_limit
        .check_in("magic_link_email", &email, 3, 900)?;

    let user: Option<(String,)> = sqlx::query_as("SELECT id FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(ctx.db.reader())
        .await?;

    if user.is_some() {
        let mut issued = ctx
            .auth
            .issue_magic_link(&email, MAGIC_LINK_PURPOSE, MAGIC_LINK_TTL_MINUTES)
            .await?;
        for _ in 1..SIGN_IN_CODE_ATTEMPTS {
            if issued.code.bytes().any(|b| b.is_ascii_digit()) {
                break;
            }
            issued = ctx
                .auth
                .issue_magic_link(&email, MAGIC_LINK_PURPOSE, MAGIC_LINK_TTL_MINUTES)
                .await?;
        }

        let mut tx = ctx.db.begin().await?;
        let _job_id = ctx
            .jobs
            .enqueue_in_tx(
                &mut tx,
                "send_alert_email",
                json!({
                    "is_auth_email": true,
                    "to": email,
                    "subject": "Your Beacon Probes verification code",
                    "headline": "Sign in to Beacon Probes",
                    "code": issued.code,
                    "body": "This code expires in 15 minutes. If you did not ask for it, you can ignore this email.",
                }),
            )
            .await?;
        tx.commit().await?;
    }

    let message = "If an account exists for that email address, we sent a sign-in code.";

    if wants_json(&headers) {
        return Ok((
            StatusCode::OK,
            Json(json!({
                "status": "sent",
                "message": message,
            })),
        )
            .into_response());
    }

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::auth::show_login(),
        &Flash::info(message),
    ))
}

#[cfg(test)]
mod tests {
    use slabs::prelude::*;

    #[tokio::test]
    async fn enqueues_email_only_for_existing_users_without_enumerating() {
        let app = crate::test_app().await;

        let unknown = app
            .post_form("/auth/magic-link", "email=nobody@example.com")
            .await;
        unknown.assert_redirect("/login");
        assert!(app.enqueued_jobs().await.is_empty());

        let hash = app.ctx.auth.hash_password("password-1234").await.unwrap();
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO users (id, email, name, password_hash, role, created_at)
             VALUES (?, 'ops@example.com', 'Ops', ?, 'admin', ?)",
        )
        .bind(id::new("usr"))
        .bind(hash)
        .bind(now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let known = app
            .post_form("/auth/magic-link", "email=ops@example.com")
            .await;
        known.assert_redirect("/login");

        let jobs = app.enqueued_jobs().await;
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].job_name, "send_alert_email");
        assert!(jobs[0].payload_json.contains("ops@example.com"));
        let payload: serde_json::Value = serde_json::from_str(&jobs[0].payload_json).unwrap();
        assert_eq!(payload["subject"], "Your Beacon Probes verification code");
        assert_eq!(payload["headline"], "Sign in to Beacon Probes");
        let code = payload["code"].as_str().unwrap();
        assert_eq!(code.len(), 6);
        assert!(
            code.bytes().any(|b| b.is_ascii_digit()),
            "sign-in code should contain a digit so Gmail extracts it: {code}"
        );
        assert!(!payload["body"].as_str().unwrap().contains(code));

        // JSON clients (used by the single-card sign-in code flow) receive 200 OK JSON.
        let json_req = axum::http::Request::builder()
            .method(axum::http::Method::POST)
            .uri("/auth/magic-link")
            .header(axum::http::header::ACCEPT, "application/json")
            .header(
                axum::http::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(axum::body::Body::from("email=ops@example.com"))
            .unwrap();
        let json_res = app.request(json_req).await;
        json_res
            .assert_ok()
            .assert_contains("If an account exists for that email address");
    }
}
