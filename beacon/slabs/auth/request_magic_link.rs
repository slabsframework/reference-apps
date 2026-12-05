use axum::{extract::State, response::Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

const MAGIC_LINK_PURPOSE: &str = "login";
const MAGIC_LINK_TTL_MINUTES: i64 = 15;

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
    jar: CookieJar,
    SlabForm(input): SlabForm<MagicLinkRequest>,
) -> SlabResult<Response> {
    let email = input.email.trim().to_lowercase();

    let mut v = Validate::new();
    v.email("email", &email);
    v.finish()?;

    ctx.rate_limit.check_pair(
        &format!("magic_link:ip:{ip}"),
        20,
        &format!("magic_link:email:{email}"),
        5,
        300,
    )?;

    let user: Option<(String,)> = sqlx::query_as("SELECT id FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(ctx.db.reader())
        .await?;

    if user.is_some() {
        let issued = ctx
            .auth
            .issue_magic_link(&email, MAGIC_LINK_PURPOSE, MAGIC_LINK_TTL_MINUTES)
            .await?;

        let mut tx = ctx.db.begin().await?;
        let _job_id = ctx
            .jobs
            .enqueue_in_tx(
                &mut tx,
                "send_alert_email",
                json!({
                    "to": email,
                    "subject": "Your Beacon sign-in code",
                    "headline": "Sign in to Beacon",
                    "body": format!("Use code {} within 15 minutes.", issued.code),
                }),
            )
            .await?;
        tx.commit().await?;
    }

    Ok(htmx::flash_redirect(
        &ctx.auth,
        jar,
        crate::routes::auth::show_login(),
        &Flash::info("If an account exists for that email address, a sign-in code has been sent."),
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
        assert!(jobs[0].payload_json.contains("Your Beacon sign-in code"));
    }
}
