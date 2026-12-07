use axum::extract::State;
use axum::response::Response;
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

use super::_helpers::{
    apply_bound_session, bind_session_in_tx, list_memberships, sanitize_switch_next,
};

pub fn slab() -> SlabDef {
    SlabDef::post("/organizations/switch", handle)
        .name("organizations.switch")
        .summary("Switch the signed-in user to another organization they belong to")
}

#[derive(Debug, Deserialize)]
struct SwitchInput {
    #[serde(default)]
    organization_id: String,
    #[serde(default)]
    next: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    SlabForm(input): SlabForm<SwitchInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    let organization_id = input.organization_id.trim().to_string();
    if organization_id.is_empty() {
        return Err(SlabError::validation(
            "organization_id",
            "Choose an organization.",
        ));
    }

    ctx.rate_limit
        .check(&format!("org_switch:{}", session.user_id), 60, 300)?;

    let memberships = list_memberships(ctx.db.reader(), &session.user_id).await?;
    let Some(target) = memberships
        .iter()
        .find(|membership| membership.organization_id == organization_id)
    else {
        return Err(SlabError::not_found("organization not found"));
    };
    let target_name = target.name.clone();
    let target_id = target.organization_id.clone();

    let mut tx = ctx.db.begin().await?;
    let bound = bind_session_in_tx(
        &ctx,
        &mut tx,
        &jar,
        &session.user_id,
        &session.role,
        Some(&target_id),
    )
    .await?;
    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "organization.switched",
            "organization",
            &target_id,
            &json!({ "role": bound.role }),
        )
        .await?;
    let jar = apply_bound_session(&ctx, jar, bound);
    tx.commit().await?;

    let destination = sanitize_switch_next(&input.next)
        .unwrap_or_else(|| crate::routes::organizations::show_organization().to_string());

    Ok(htmx::flash_redirect(
        &ctx.auth,
        jar,
        &destination,
        &Flash::success(format!("Switched to {target_name}.")),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::header;

    fn cookie_header(response: &slabs::test::TestResponse) -> String {
        response
            .headers
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .filter_map(|value| value.split(';').next())
            .filter(|pair| pair.split_once('=').is_some_and(|(_, raw)| !raw.is_empty()))
            .collect::<Vec<_>>()
            .join("; ")
    }

    #[tokio::test]
    async fn switching_changes_who_can_add_monitors() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let user_id = id::new("usr");
        sqlx::query(
            "INSERT INTO users (id, email, name, password_hash, role, created_at) \
             VALUES (?, 'switch@example.com', 'Switcher', 'hash', 'admin', ?)",
        )
        .bind(&user_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let admin_org = id::new("org");
        let member_org = id::new("org");
        for (org_id, name, slug) in [
            (admin_org.as_str(), "Alpha", "alpha-switch"),
            (member_org.as_str(), "Beta", "beta-switch"),
        ] {
            sqlx::query(
                "INSERT INTO organizations (id, name, slug, created_at) VALUES (?, ?, ?, ?)",
            )
            .bind(org_id)
            .bind(name)
            .bind(slug)
            .bind(&now)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        }
        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at) \
             VALUES (?, ?, 'admin', ?), (?, ?, 'member', ?)",
        )
        .bind(&admin_org)
        .bind(&user_id)
        .bind("2020-01-01T00:00:00Z")
        .bind(&member_org)
        .bind(&user_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let home = app.acting_as(&user_id, "member").await;
        let created = app
            .post_plain_form_with_cookie(
                "/monitors",
                &home,
                "name=Alpha+API&url=https%3A%2F%2Fexample.com%2Fhealth",
            )
            .await;
        assert!(
            created.status.is_success() || created.status.is_redirection(),
            "create status {} body {}",
            created.status,
            created.text()
        );
        let (in_alpha,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM monitors WHERE organization_id = ?")
                .bind(&admin_org)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(in_alpha, 1);

        let switched = app
            .post_form_with_cookie(
                "/organizations/switch",
                &home,
                &format!("organization_id={member_org}"),
            )
            .await;
        switched.assert_redirect("/organization");
        let member_cookie = cookie_header(&switched);
        app.post_plain_form_with_cookie(
            "/monitors",
            &member_cookie,
            "name=Beta+API&url=https%3A%2F%2Fexample.com%2Fhealth",
        )
        .await
        .assert_forbidden();

        let member_page = app.get_with_cookie("/organization", &member_cookie).await;
        member_page.assert_ok().assert_contains("Beta");
        assert!(!member_page.text().contains("Invite by email"));

        let back = app
            .post_form_with_cookie(
                "/organizations/switch",
                &member_cookie,
                &format!("organization_id={admin_org}"),
            )
            .await;
        back.assert_redirect("/organization");
        app.post_plain_form_with_cookie(
            "/monitors",
            &cookie_header(&back),
            "name=Alpha+Two&url=https%3A%2F%2Fexample.com%2Fstatus",
        )
        .await;
        let (in_alpha_after,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM monitors WHERE organization_id = ?")
                .bind(&admin_org)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(in_alpha_after, 2);

        // Switching with a `next` path returns to that same page for the target org,
        // maps org-scoped monitor detail URLs back to /monitors, and ignores unsafe redirects.
        let stay_on_monitors = app
            .post_form_with_cookie(
                "/organizations/switch",
                &cookie_header(&back),
                &format!("organization_id={member_org}&next=/monitors"),
            )
            .await;
        stay_on_monitors.assert_redirect("/monitors");

        let from_monitor_detail = app
            .post_form_with_cookie(
                "/organizations/switch",
                &cookie_header(&stay_on_monitors),
                &format!("organization_id={admin_org}&next=/monitors/mon_123"),
            )
            .await;
        from_monitor_detail.assert_redirect("/monitors");

        let unsafe_next = app
            .post_form_with_cookie(
                "/organizations/switch",
                &cookie_header(&from_monitor_detail),
                &format!("organization_id={member_org}&next=https://evil.example"),
            )
            .await;
        unsafe_next.assert_redirect("/organization");
    }
}
