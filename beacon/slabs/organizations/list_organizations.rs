use axum::extract::State;
use axum::response::{IntoResponse, Redirect, Response};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;
use std::collections::BTreeMap;

use super::_helpers::{
    has_created_organization, list_memberships, load_optional_organization,
    load_user_email_verification, render_organizations_body, sign_org_cookie,
};
use crate::discovered_slabs::_layout::{
    load_brand_for_viewer, resolve_theme, shell_themed, ShellNav,
};

pub fn slab() -> SlabDef {
    SlabDef::get("/organizations", handle)
        .name("organizations.list")
        .summary("Choose an organization to open, or create one if eligible")
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let memberships = list_memberships(ctx.db.reader(), &session.user_id).await?;

    if let [only_org] = memberships.as_slice() {
        let org_cookie = sign_org_cookie(&ctx, &only_org.organization_id)?;
        let jar = jar.add(org_cookie);
        return Ok((jar, Redirect::to(crate::routes::status::show_status())).into_response());
    }

    let can_create = !has_created_organization(ctx.db.reader(), &session.user_id).await?;
    let unverified_email = if can_create {
        let (email, verified) = load_user_email_verification(&ctx, &session.user_id).await?;
        (!verified).then_some(email)
    } else {
        None
    };
    let current_org = load_optional_organization(&ctx, &jar, Some(&session)).await;
    let theme = resolve_theme(&ctx, &jar);
    let brand = load_brand_for_viewer(&ctx, current_org.as_ref()).await;
    let empty_errors = BTreeMap::new();

    let page = shell_themed(
        &ctx,
        &brand,
        &ShellNav::new(
            Some(&session),
            current_org.as_ref(),
            crate::routes::status::show_status(),
        ),
        theme,
        "Organizations",
        flash.as_ref(),
        render_organizations_body(
            &memberships,
            current_org.as_ref().map(|o| o.id.as_str()),
            can_create,
            unverified_email.as_deref(),
            "",
            &empty_errors,
        ),
    );
    Ok((jar, page).into_response())
}

#[cfg(test)]
mod tests {
    use slabs::prelude::*;

    #[tokio::test]
    async fn single_org_user_is_redirected_straight_to_dashboard() {
        let app = crate::test_app().await;
        app.get("/organizations").await.assert_unauthorized();

        let cookie = app.acting_as("usr_member", "member").await;
        let res = app.get_with_cookie("/organizations", &cookie).await;
        res.assert_redirect("/dashboard");
    }

    #[tokio::test]
    async fn multi_org_user_sees_all_orgs_and_create_option_until_they_create_one() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let user_id = id::new("usr");
        sqlx::query(
            "INSERT INTO users (id, email, name, password_hash, role, email_verified_at, created_at) \
             VALUES (?, 'multi@example.com', 'Multi', 'hash', 'member', ?, ?)",
        )
        .bind(&user_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let org_two = id::new("org");
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at) VALUES (?, 'Second Team', 'second-team', ?)",
        )
        .bind(&org_two)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at) \
             VALUES ('org_beacon', ?, 'member', ?), (?, ?, 'admin', ?)",
        )
        .bind(&user_id)
        .bind(&now)
        .bind(&org_two)
        .bind(&user_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let cookie = app.acting_as(&user_id, "member").await;
        let before = app.get_with_cookie("/organizations", &cookie).await;
        before
            .assert_ok()
            .assert_contains("Beacon")
            .assert_contains("Second Team")
            .assert_contains("Create an organization")
            .assert_contains("action=\"/organizations\"")
            .assert_contains("Switch organization")
            .assert_contains("Log out");

        // After creating their one organization, the create form is no longer offered.
        let created = app
            .post_plain_form_with_cookie("/organizations", &cookie, "name=My+Own+Org")
            .await;
        created.assert_redirect("/dashboard");

        let after = app
            .get_with_cookie(
                "/organizations",
                &created.session_cookie().unwrap_or(cookie),
            )
            .await;
        after
            .assert_ok()
            .assert_contains("Beacon")
            .assert_contains("Second Team")
            .assert_contains("My Own Org");
        assert!(!after.text().contains("Create an organization"));
    }

    #[tokio::test]
    async fn zero_org_user_can_create_a_new_organization_even_if_removed_from_a_prior_one() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let user_id = id::new("usr");
        sqlx::query(
            "INSERT INTO users (id, email, name, password_hash, role, email_verified_at, created_at) \
             VALUES (?, 'noorg@example.com', 'No Org', 'hash', 'member', ?, ?)",
        )
        .bind(&user_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        // Simulate a stale created_by reference on an organization the user no longer belongs to
        let other_org = id::new("org");
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at, created_by) \
             VALUES (?, 'Old Team', 'old-team', ?, ?)",
        )
        .bind(&other_org)
        .bind(&now)
        .bind(&user_id)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let cookie = app.acting_as(&user_id, "member").await;
        let page = app.get_with_cookie("/organizations", &cookie).await;
        page.assert_ok()
            .assert_contains("You do not belong to an organization yet.")
            .assert_contains("Create an organization")
            .assert_contains("href=\"/organizations\"")
            .assert_contains("href=\"/account\"");
        assert!(!page.text().contains("href=\"/monitors\""));

        // Creating a fresh organization succeeds because they have no active created organization
        app.post_plain_form_with_cookie("/organizations", &cookie, "name=Fresh+Start")
            .await
            .assert_redirect("/dashboard");
    }
}
