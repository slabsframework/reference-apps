use axum::{
    extract::{Path, State},
    http::HeaderMap,
    response::Response,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/join/{code}", handle)
        .name("team.accept_join")
        .summary("Create a team account through the active shareable join link")
        .public()
}

#[derive(Debug, Deserialize)]
struct JoinInput {
    #[serde(default)]
    name: String,
    #[serde(default)]
    email: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    Path(code): Path<String>,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<JoinInput>,
) -> SlabResult<Response> {
    ctx.rate_limit.check_in("team_join_ip", &ip, 10, 300)?;

    let name = input.name.trim();
    let email = input.email.trim().to_ascii_lowercase();

    let mut v = Validate::new();
    v.min_len("name", name, 2)
        .max_len("name", name, 100)
        .email("email", &email);
    if let Err(err) = v.finish() {
        if htmx::wants_html(&headers) {
            return Ok(htmx::flash_redirect(
                &ctx.auth,
                &headers,
                jar,
                &crate::routes::team::show_join(&code),
                &Flash::error("Enter your name and a valid email address."),
            ));
        }
        return Err(err);
    }

    let now = ctx.clock.now_rfc3339();
    let user_id = id::new("usr");

    let mut tx = ctx.db.begin().await?;
    let stored_code: Option<(Option<String>,)> =
        sqlx::query_as("SELECT join_code FROM settings WHERE id = 'default'")
            .fetch_optional(&mut *tx)
            .await?;
    let valid = stored_code
        .and_then(|(c,)| c)
        .is_some_and(|expected| expected == code.trim());
    if !valid {
        return Err(SlabError::not_found(
            "That invite link is no longer active. Ask a teammate for the current link.",
        ));
    }

    let existing: Option<(String,)> = sqlx::query_as("SELECT id FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(&mut *tx)
        .await?;
    if existing.is_some() {
        return Ok(htmx::flash_redirect(
            &ctx.auth,
            &headers,
            jar,
            crate::routes::auth::show_login(),
            &Flash::info("That email is already on this team. Sign in with a 6-digit code."),
        ));
    }

    sqlx::query("INSERT INTO users (id, email, name, created_at) VALUES (?, ?, ?, ?)")
        .bind(&user_id)
        .bind(&email)
        .bind(name)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

    sqlx::query(
        "UPDATE team_invitations SET accepted_at = ? WHERE email = ? AND accepted_at IS NULL",
    )
    .bind(&now)
    .bind(&email)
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
            "team.joined",
            "user",
            &user_id,
            &json!({ "email": email }),
        )
        .await?;
    tx.commit().await?;

    let jar = jar.add(session_cookie);
    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::status::show_status(),
        &Flash::success(format!("Welcome, {name}.")),
    ))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn joins_new_teammate_and_redirects_existing_email_to_login() {
        let app = crate::test_app().await;
        sqlx::query("UPDATE settings SET join_code = 'JOINCODE1234' WHERE id = 'default'")
            .execute(app.ctx.db.writer())
            .await
            .unwrap();

        let res = app
            .post_plain_form(
                "/join/JOINCODE1234",
                "name=Nora+Chen&email=nora@example.test",
            )
            .await;
        res.assert_redirect("/");
        assert!(res.session_cookie().is_some());

        // Existing teammate cannot be hijacked via the join link.
        app.post_plain_form(
            "/join/JOINCODE1234",
            "name=Impostor&email=usr_1@example.test",
        )
        .await
        .assert_redirect("/login");
    }
}
