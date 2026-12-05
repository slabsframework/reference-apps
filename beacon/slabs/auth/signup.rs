use axum::{extract::State, response::Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

const SESSION_TTL_DAYS: i64 = 30;

pub fn slab() -> SlabDef {
    SlabDef::post("/signup", handle)
        .name("auth.signup")
        .summary("Register a new operator account (first user becomes admin)")
        .public()
}

#[derive(Debug, Deserialize)]
struct SignupInput {
    #[serde(default)]
    name: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    password: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    ClientIp(ip): ClientIp,
    jar: CookieJar,
    SlabForm(input): SlabForm<SignupInput>,
) -> SlabResult<Response> {
    let name = input.name.trim().to_string();
    let email = input.email.trim().to_lowercase();

    let mut v = Validate::new();
    v.min_len("name", &name, 2);
    v.max_len("name", &name, 100);
    v.email("email", &email);
    v.min_len("password", &input.password, 8);
    v.max_len("password", &input.password, 128);
    v.finish()?;

    ctx.rate_limit.check_pair(
        &format!("signup:ip:{ip}"),
        20,
        &format!("signup:email:{email}"),
        5,
        300,
    )?;

    let password_hash = ctx.auth.hash_password(&input.password).await?;

    let mut tx = ctx.db.begin().await?;

    let existing: Option<(String,)> = sqlx::query_as("SELECT id FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(&mut *tx)
        .await?;
    if existing.is_some() {
        return Err(SlabError::conflict(
            "an account with that email address already exists",
        ));
    }

    let (user_count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
        .fetch_one(&mut *tx)
        .await?;
    let role = if user_count == 0 { "admin" } else { "member" };

    let user_id = id::new("usr");
    let created_at = ctx.clock.now_rfc3339();

    sqlx::query(
        "INSERT INTO users (id, email, name, password_hash, role, created_at)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&user_id)
    .bind(&email)
    .bind(&name)
    .bind(&password_hash)
    .bind(role)
    .bind(&created_at)
    .execute(&mut *tx)
    .await?;

    let subscriber_id = id::new("sub");
    sqlx::query(
        "INSERT INTO subscribers (id, email, confirmed, created_at, confirmed_at)
         VALUES (?, ?, 1, ?, ?)
         ON CONFLICT(email) DO UPDATE SET
             confirmed = 1,
             confirmed_at = COALESCE(confirmed_at, excluded.confirmed_at)",
    )
    .bind(&subscriber_id)
    .bind(&email)
    .bind(&created_at)
    .bind(&created_at)
    .execute(&mut *tx)
    .await?;

    let (_session, cookie) = ctx
        .auth
        .rotate_session_in_tx(&mut tx, &jar, &user_id, role, SESSION_TTL_DAYS)
        .await?;

    let _audit_id = ctx
        .audit
        .record_in_tx(
            &mut tx,
            Some(&user_id),
            "user.signup",
            "user",
            &user_id,
            &json!({ "role": role }),
        )
        .await?;

    tx.commit().await?;

    let jar = jar.add(cookie);
    Ok(htmx::flash_redirect(
        &ctx.auth,
        jar,
        crate::routes::monitors::list_monitors(),
        &Flash::success("Account created. You are subscribed to incident alerts."),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    #[tokio::test]
    async fn promotes_first_user_to_admin_and_records_audit_entries() {
        let app = crate::test_app().await;

        let first = app
            .post_form(
                "/signup",
                "name=Alice+Admin&email=alice@example.com&password=strong-password-1",
            )
            .await;
        first.assert_redirect("/monitors");
        assert!(first.session_cookie().is_some());

        let (first_role,): (String,) =
            sqlx::query_as("SELECT role FROM users WHERE email = 'alice@example.com'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(first_role, "admin");

        let (alice_sub_confirmed,): (i64,) =
            sqlx::query_as("SELECT confirmed FROM subscribers WHERE email = 'alice@example.com'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(alice_sub_confirmed, 1);

        let second = app
            .post_form(
                "/signup",
                "name=Bob+Member&email=bob@example.com&password=strong-password-2",
            )
            .await;
        second.assert_redirect("/monitors");
        assert!(second.session_cookie().is_some());

        let (second_role,): (String,) =
            sqlx::query_as("SELECT role FROM users WHERE email = 'bob@example.com'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(second_role, "member");

        let duplicate = app
            .post_form(
                "/signup",
                "name=Alice+Again&email=alice@example.com&password=strong-password-3",
            )
            .await;
        duplicate.assert_status(StatusCode::CONFLICT);

        let entries = app.audit_entries(10).await;
        let signup_events: Vec<_> = entries
            .iter()
            .filter(|e| e.action == "user.signup")
            .collect();
        assert_eq!(signup_events.len(), 2);
    }
}
