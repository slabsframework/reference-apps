use axum::extract::{Path, State};
use axum::response::Response;
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

use super::_helpers::{bind_session_in_tx, load_current_organization};

pub fn slab() -> SlabDef {
    SlabDef::post("/organization/members/{user_id}", handle)
        .name("organizations.update_role")
        .summary("Grant or remove admin access for someone in the current organization")
}

#[derive(Debug, Deserialize)]
struct RoleInput {
    #[serde(default)]
    role: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(user_id): Path<String>,
    SlabForm(input): SlabForm<RoleInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    let org = load_current_organization(&ctx, &jar, &session.user_id, &session.role).await?;
    if !org.can_administer() {
        return Err(SlabError::forbidden(
            "Only an organization admin can change roles.",
        ));
    }

    let role = input.role.trim().to_string();
    let mut v = Validate::new();
    v.one_of("role", &role, &["admin", "member"]);
    v.finish()?;

    ctx.rate_limit
        .check(&format!("org_role:{}", session.user_id), 30, 300)?;

    let mut tx = ctx.db.begin().await?;
    let existing: Option<(String,)> = sqlx::query_as(
        "SELECT role FROM organization_members WHERE organization_id = ? AND user_id = ?",
    )
    .bind(&org.id)
    .bind(&user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((previous_role,)) = existing else {
        return Err(SlabError::not_found("member not found"));
    };

    if role == "member" && previous_role == "admin" {
        let (other_admins,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM organization_members \
             WHERE organization_id = ? AND role = 'admin' AND user_id != ?",
        )
        .bind(&org.id)
        .bind(&user_id)
        .fetch_one(&mut *tx)
        .await?;
        if other_admins == 0 {
            return Err(SlabError::conflict(
                "An organization needs at least one admin.",
            ));
        }
    }

    if previous_role != role {
        sqlx::query(
            "UPDATE organization_members SET role = ? WHERE organization_id = ? AND user_id = ?",
        )
        .bind(&role)
        .bind(&org.id)
        .bind(&user_id)
        .execute(&mut *tx)
        .await?;
        ctx.audit
            .record_in_tx(
                &mut tx,
                Some(&session.user_id),
                "member.role_changed",
                "organization_member",
                &user_id,
                &json!({
                    "organization_id": org.id,
                    "from": previous_role,
                    "to": role,
                }),
            )
            .await?;
    }

    let jar = if user_id == session.user_id {
        let bound =
            bind_session_in_tx(&ctx, &mut tx, &jar, &session.user_id, &role, Some(&org.id)).await?;
        jar.add(bound.session_cookie).add(bound.org_cookie)
    } else {
        jar
    };
    tx.commit().await?;

    Ok(htmx::flash_redirect(
        &ctx.auth,
        jar,
        crate::routes::organizations::show_organization(),
        &Flash::success("Role updated."),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    async fn seed_member(app: &slabs::test::TestApp, org_id: &str, role: &str) -> String {
        let user_id = id::new("usr");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO users (id, email, name, password_hash, role, created_at) \
             VALUES (?, ?, 'Operator', 'hash', 'member', ?)",
        )
        .bind(&user_id)
        .bind(format!("{user_id}@example.com"))
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at) \
             VALUES (?, ?, ?, ?)",
        )
        .bind(org_id)
        .bind(&user_id)
        .bind(role)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        user_id
    }

    #[tokio::test]
    async fn admin_can_promote_and_cannot_remove_the_last_admin() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let org_id = id::new("org");
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at) VALUES (?, 'Acme', ?, ?)",
        )
        .bind(&org_id)
        .bind(format!(
            "acme-{}",
            &org_id[org_id.len().saturating_sub(6)..]
        ))
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let alice = seed_member(&app, &org_id, "admin").await;
        let bob = seed_member(&app, &org_id, "member").await;
        let alice_cookie = app.acting_as(&alice, "member").await;

        app.post_form_with_cookie(
            &format!("/organization/members/{bob}"),
            &alice_cookie,
            "role=admin",
        )
        .await
        .assert_redirect("/organization");

        let (bob_role,): (String,) = sqlx::query_as(
            "SELECT role FROM organization_members WHERE organization_id = ? AND user_id = ?",
        )
        .bind(&org_id)
        .bind(&bob)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(bob_role, "admin");

        app.post_form_with_cookie(
            &format!("/organization/members/{alice}"),
            &alice_cookie,
            "role=member",
        )
        .await
        .assert_redirect("/organization");

        let bob_cookie = app.acting_as(&bob, "member").await;
        app.post_form_with_cookie(
            &format!("/organization/members/{bob}"),
            &bob_cookie,
            "role=member",
        )
        .await
        .assert_status(StatusCode::CONFLICT);

        let (still_admin,): (String,) = sqlx::query_as(
            "SELECT role FROM organization_members WHERE organization_id = ? AND user_id = ?",
        )
        .bind(&org_id)
        .bind(&bob)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(still_admin, "admin");

        let member_cookie = app.acting_as(&alice, "member").await;
        app.post_form_with_cookie(
            &format!("/organization/members/{bob}"),
            &member_cookie,
            "role=member",
        )
        .await
        .assert_forbidden();
    }
}
