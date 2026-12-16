use axum::{
    extract::State,
    http::HeaderMap,
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_limits::STATUS_SUMMARY_CACHE_KEY;

pub fn slab() -> SlabDef {
    SlabDef::post("/setup", handle)
        .name("auth.complete_setup")
        .summary("Claim a fresh instance with the first team member and sign them in")
        .public()
}

#[derive(Debug, Deserialize)]
struct SetupInput {
    #[serde(default)]
    site_name: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    email: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<SetupInput>,
) -> SlabResult<Response> {
    ctx.rate_limit.check_in("setup_ip", &ip, 10, 300)?;

    let site_name = input.site_name.trim();
    let name = input.name.trim();
    let email = input.email.trim().to_ascii_lowercase();

    let mut v = Validate::new();
    v.min_len("site_name", site_name, 2)
        .max_len("site_name", site_name, 80)
        .min_len("name", name, 2)
        .max_len("name", name, 100)
        .email("email", &email);
    if let Err(err) = v.finish() {
        if htmx::wants_html(&headers) {
            return Ok(htmx::flash_redirect(
                &ctx.auth,
                &headers,
                jar,
                crate::routes::auth::show_setup(),
                &Flash::error("Enter a valid status page name, your name, and your email address."),
            ));
        }
        return Err(err);
    }

    let now = ctx.clock.now_rfc3339();
    let user_id = id::new("usr");
    let join_code = ctx.auth.generate_short_code(12);

    let mut tx = ctx.db.begin().await?;
    let (user_count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
        .fetch_one(&mut *tx)
        .await?;
    if user_count > 0 {
        return Ok(Redirect::to(crate::routes::auth::show_login()).into_response());
    }

    sqlx::query("INSERT INTO users (id, email, name, created_at) VALUES (?, ?, ?, ?)")
        .bind(&user_id)
        .bind(&email)
        .bind(name)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

    sqlx::query(
        "INSERT INTO settings (id, site_name, tagline, logo_blob_id, join_code, updated_at) \
         VALUES ('default', ?, 'Live website checks and incident updates.', NULL, ?, ?) \
         ON CONFLICT(id) DO UPDATE SET site_name = excluded.site_name, join_code = COALESCE(settings.join_code, excluded.join_code), updated_at = excluded.updated_at",
    )
    .bind(site_name)
    .bind(&join_code)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    let (_session, session_cookie) = ctx
        .auth
        .rotate_session_in_tx(&mut tx, &jar, &user_id, "member", 30)
        .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&user_id),
            "instance.setup",
            "user",
            &user_id,
            &json!({ "email": email, "site_name": site_name }),
        )
        .await?;

    for notify_to in crate::signup_notify_emails() {
        ctx.jobs
            .enqueue_in_tx(
                &mut tx,
                "send_alert_email",
                json!({
                    "is_auth_email": true,
                    "to": notify_to,
                    "subject": format!("New status page setup: {site_name}"),
                    "headline": format!("{name} set up {site_name}"),
                    "body": format!("Email: {email}"),
                }),
            )
            .await?;
    }

    tx.commit().await?;
    ctx.cache.delete(STATUS_SUMMARY_CACHE_KEY).await?;

    let jar = jar.add(session_cookie);
    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::status::show_status(),
        &Flash::success(format!("Welcome to {site_name}.")),
    ))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn first_person_claims_instance_and_second_attempt_redirects_to_login() {
        let app = crate::empty_test_app().await;

        let res = app
            .post_plain_form(
                "/setup",
                "site_name=Proofwrite+Status&name=Alex+Rivera&email=alex@proofwrite.com",
            )
            .await;
        res.assert_redirect("/");
        assert!(res.session_cookie().is_some());

        let (site_name, join_code): (String, Option<String>) =
            sqlx::query_as("SELECT site_name, join_code FROM settings WHERE id = 'default'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(site_name, "Proofwrite Status");
        assert!(join_code.as_deref().is_some_and(|c| c.len() == 12));

        app.post_plain_form("/setup", "site_name=Hijack&name=Eve&email=eve@example.com")
            .await
            .assert_redirect("/login");
    }
}
