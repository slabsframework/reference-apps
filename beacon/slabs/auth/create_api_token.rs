use axum::{extract::State, http::StatusCode, Json};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;

use crate::discovered_slabs::_organizations::{
    load_current_organization, MAX_PERSONAL_ACCESS_TOKENS,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/api/tokens", handle)
        .name("auth.create_api_token")
        .summary("Issue a personal Bearer API access token for the current organization")
}

#[derive(Debug, Deserialize)]
struct CreateTokenInput {
    description: String,
    permission: String,
    #[serde(default)]
    ttl_days: Option<i64>,
}

#[derive(Debug, Serialize, Deserialize)]
struct CreatedTokenResponse {
    id: String,
    token: String,
    permission: String,
    description: String,
    organization_id: String,
    organization_name: String,
    active_token_count: i64,
    max_tokens: i64,
}

fn token_limit_error() -> SlabError {
    SlabError::conflict(format!(
        "You can have up to {MAX_PERSONAL_ACCESS_TOKENS} personal access tokens across all your organizations. Delete one to create another."
    ))
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    SlabJson(input): SlabJson<CreateTokenInput>,
) -> SlabResult<(StatusCode, Json<CreatedTokenResponse>)> {
    let session = ctx.auth.require_session(&jar).await?;
    ctx.rate_limit
        .check(&format!("api_token:{}", session.user_id), 20, 300)?;
    // The token can only act in the organization the user is signed in to right now.
    let org = load_current_organization(&ctx, &jar, &session.user_id, &session.role).await?;

    let description = input.description.trim();
    let mut v = Validate::new();
    v.required("description", description);
    v.max_len("description", description, 120);
    v.one_of("permission", &input.permission, &["read", "write"]);
    v.finish()?;

    // The limit counts tokens across every organization the user belongs to.
    let now = ctx.clock.now_rfc3339();
    let (active_tokens,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM slabs_access_tokens \
         WHERE user_id = ? AND (expires_at IS NULL OR expires_at > ?)",
    )
    .bind(&session.user_id)
    .bind(&now)
    .fetch_one(ctx.db.reader())
    .await?;
    if active_tokens >= MAX_PERSONAL_ACCESS_TOKENS {
        return Err(token_limit_error());
    }

    let issued = ctx
        .auth
        .issue_access_token_with_expiry(
            &session.user_id,
            &org.role,
            description,
            &input.permission,
            input.ttl_days,
        )
        .await?;

    let binding = IssuedToken {
        id: &issued.id,
        permission: &issued.permission,
        description: &issued.description,
        ttl_days: input.ttl_days,
    };
    match bind_issued_token(&ctx, &session.user_id, &org.id, &binding, &now).await {
        Ok(active_after) => Ok((
            StatusCode::CREATED,
            Json(CreatedTokenResponse {
                id: issued.id,
                token: issued.token,
                permission: issued.permission,
                description: issued.description,
                organization_id: org.id,
                organization_name: org.name,
                active_token_count: active_after,
                max_tokens: MAX_PERSONAL_ACCESS_TOKENS,
            }),
        )),
        Err(err) => {
            // The framework issues the token outside this transaction. Revoke it so a
            // failed binding never leaves an unusable token counting against the limit.
            if let Err(revoke_err) = ctx
                .auth
                .revoke_access_token(&issued.id, &session.user_id)
                .await
            {
                tracing::warn!(
                    error = %revoke_err,
                    token_id = %issued.id,
                    "failed to revoke personal access token after a failed organization binding"
                );
            }
            Err(err)
        }
    }
}

struct IssuedToken<'a> {
    id: &'a str,
    permission: &'a str,
    description: &'a str,
    ttl_days: Option<i64>,
}

/// Re-check the limit, bind the new token to `organization_id`, and audit it in
/// one `BEGIN IMMEDIATE` transaction. Returns the user's active token count.
async fn bind_issued_token(
    ctx: &AppCtx,
    user_id: &str,
    organization_id: &str,
    issued: &IssuedToken<'_>,
    now: &str,
) -> SlabResult<i64> {
    let mut tx = ctx.db.begin().await?;
    let (active_after,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM slabs_access_tokens \
         WHERE user_id = ? AND (expires_at IS NULL OR expires_at > ?)",
    )
    .bind(user_id)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    if active_after > MAX_PERSONAL_ACCESS_TOKENS {
        return Err(token_limit_error());
    }

    sqlx::query("INSERT INTO organization_access_tokens (token_id, organization_id) VALUES (?, ?)")
        .bind(issued.id)
        .bind(organization_id)
        .execute(&mut *tx)
        .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(user_id),
            "user.token_created",
            "access_token",
            issued.id,
            &json!({
                "permission": issued.permission,
                "description": issued.description,
                "organization_id": organization_id,
                "ttl_days": issued.ttl_days,
            }),
        )
        .await?;
    tx.commit().await?;
    Ok(active_after)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    async fn second_organization(app: &slabs::test::TestApp, user_id: &str) -> String {
        let org_id = id::new("org");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at) VALUES (?, 'North Ops', ?, ?)",
        )
        .bind(&org_id)
        .bind(&org_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at) \
             VALUES (?, ?, 'member', ?)",
        )
        .bind(&org_id)
        .bind(user_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        org_id
    }

    async fn create(
        app: &slabs::test::TestApp,
        cookie: &str,
        name: &str,
    ) -> slabs::test::TestResponse {
        app.post_json_with_cookie(
            "/api/tokens",
            cookie,
            &json!({ "description": name, "permission": "read" }),
        )
        .await
    }

    async fn bound_organization(app: &slabs::test::TestApp, token_id: &str) -> String {
        let (org_id,): (String,) = sqlx::query_as(
            "SELECT organization_id FROM organization_access_tokens WHERE token_id = ?",
        )
        .bind(token_id)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        org_id
    }

    #[tokio::test]
    async fn issues_prefixed_tokens_bound_to_the_current_organization() {
        let app = crate::test_app().await;

        app.post_json(
            "/api/tokens",
            &json!({ "description": "Unauth", "permission": "read" }),
        )
        .await
        .assert_unauthorized();

        let cookie = app.acting_as("usr_admin", "admin").await;

        let write_res = app
            .post_json_with_cookie(
                "/api/tokens",
                &cookie,
                &json!({
                    "description": "CI deployer",
                    "permission": "write",
                    "ttl_days": 30
                }),
            )
            .await;
        write_res.assert_created();
        let write_body: CreatedTokenResponse = write_res.json();
        assert!(write_body.token.starts_with("slb_"));
        assert_eq!(write_body.permission, "write");
        assert_eq!(write_body.description, "CI deployer");
        assert_eq!(write_body.organization_id, "org_beacon");
        assert_eq!(write_body.organization_name, "Beacon Probes");
        assert_eq!(bound_organization(&app, &write_body.id).await, "org_beacon");

        let read_res = create(&app, &cookie, "Status scraper").await;
        read_res.assert_created();
        let read_body: CreatedTokenResponse = read_res.json();
        assert!(read_body.token.starts_with("slb_"));
        assert_eq!(read_body.permission, "read");

        let entries = app.audit_entries(10).await;
        let created_events: Vec<_> = entries
            .iter()
            .filter(|e| e.action == "user.token_created")
            .collect();
        assert_eq!(created_events.len(), 2);
    }

    #[tokio::test]
    async fn binds_tokens_to_the_organization_selected_by_the_org_cookie() {
        let app = crate::test_app().await;
        let north = second_organization(&app, "usr_member").await;
        let cookie = app.acting_as("usr_member", "member").await;
        let north_cookie = crate::with_org_cookie(&app, &cookie, &north);

        let res = create(&app, &north_cookie, "North deploys").await;
        res.assert_created();
        let body: CreatedTokenResponse = res.json();
        assert_eq!(body.organization_id, north);
        assert_eq!(body.organization_name, "North Ops");
        assert_eq!(bound_organization(&app, &body.id).await, north);
    }

    #[tokio::test]
    async fn user_without_an_organization_cannot_create_tokens() {
        let app = crate::test_app().await;
        sqlx::query("DELETE FROM organization_members WHERE user_id = 'usr_member'")
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        let cookie = app.acting_as("usr_member", "member").await;

        create(&app, &cookie, "Orphan").await.assert_forbidden();
        let (count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM slabs_access_tokens WHERE user_id = 'usr_member'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(count, 0);
    }

    #[tokio::test]
    async fn limits_each_user_to_five_active_tokens_across_organizations() {
        let app = crate::test_app().await;
        let north = second_organization(&app, "usr_member").await;
        let member_cookie = app.acting_as("usr_member", "member").await;
        let north_cookie = crate::with_org_cookie(&app, &member_cookie, &north);
        let admin_cookie = app.acting_as("usr_admin", "admin").await;

        for idx in 1..=5 {
            let cookie = if idx <= 3 {
                &member_cookie
            } else {
                &north_cookie
            };
            let res = app
                .post_json_with_cookie(
                    "/api/tokens",
                    cookie,
                    &json!({
                        "description": format!("Token {idx}"),
                        "permission": "read",
                        "ttl_days": 1
                    }),
                )
                .await;
            res.assert_created();
            let body: CreatedTokenResponse = res.json();
            assert_eq!(body.active_token_count, idx);
            assert_eq!(body.max_tokens, 5);
        }

        // A sixth active token is rejected in either organization.
        for cookie in [&member_cookie, &north_cookie] {
            create(&app, cookie, "Token 6")
                .await
                .assert_status(StatusCode::CONFLICT)
                .assert_contains("up to 5 personal access tokens across all your organizations");
        }
        let (count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM slabs_access_tokens WHERE user_id = 'usr_member'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(count, 5);

        // Another user still has their own independent quota.
        create(&app, &admin_cookie, "Admin token 1")
            .await
            .assert_created();

        // Once the member's tokens expire, they can issue new ones again.
        app.advance_time(std::time::Duration::from_secs(25 * 3600));
        let renewed = create(&app, &member_cookie, "Renewed token").await;
        renewed.assert_created();
        let body: CreatedTokenResponse = renewed.json();
        assert_eq!(body.active_token_count, 1);
    }
}
