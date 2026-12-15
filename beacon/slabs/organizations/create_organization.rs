use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

use super::_helpers::{
    apply_bound_session, bind_session_in_tx, create_organization_form, error_flash_message,
    has_created_organization, list_memberships, load_optional_organization, prefers_html_page,
    render_organizations_body, settings_id_for_org, unique_org_slug,
};
use crate::discovered_slabs::_layout::{
    load_brand_for_viewer, resolve_theme, shell_themed, Brand, ShellNav,
};
use crate::discovered_slabs::_limits::{max_organizations_global, organization_limit_message};
use crate::discovered_slabs::_organizations::require_verified_email;

pub fn slab() -> SlabDef {
    SlabDef::post("/organizations", handle)
        .name("organizations.create")
        .summary("Create one organization for the signed-in user")
}

#[derive(Debug, Deserialize)]
struct CreateOrganizationInput {
    #[serde(default)]
    name: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<CreateOrganizationInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    if let Err(err) = require_verified_email(&ctx, &session.user_id, "creating an organization")
        .await
        .and_then(|()| {
            ctx.rate_limit
                .check_in("org_create", &session.user_id, 3, 86_400)
        })
    {
        if prefers_html_page(&headers) {
            return Ok(htmx::flash_redirect(
                &ctx.auth,
                &headers,
                jar,
                crate::routes::organizations::list_organizations(),
                &Flash::error(error_flash_message(&err)),
            ));
        }
        return Err(err);
    }

    let name = input.name.trim().to_string();
    let mut v = Validate::new();
    v.required("name", &name)
        .min_len("name", &name, 2)
        .max_len("name", &name, 80);
    if !v.is_empty() {
        if wants_json(&headers) {
            return Err(SlabError::ValidationErrors(v.errors().clone()));
        }
        let partial = create_organization_form(&name, v.errors());
        let memberships = list_memberships(ctx.db.reader(), &session.user_id).await?;
        let current_org = load_optional_organization(&ctx, &jar, Some(&session)).await;
        let theme = resolve_theme(&ctx, &jar);
        let brand = load_brand_for_viewer(&ctx, current_org.as_ref()).await;
        let full_page = shell_themed(
            &ctx,
            &brand,
            &ShellNav::new(
                Some(&session),
                current_org.as_ref(),
                crate::routes::status::show_status(),
            ),
            theme,
            "Organizations",
            None,
            render_organizations_body(
                &memberships,
                current_org.as_ref().map(|o| o.id.as_str()),
                true,
                None,
                &name,
                v.errors(),
            ),
        );
        return Ok(htmx::form_error_response(&headers, partial, full_page));
    }

    let mut tx = ctx.db.begin().await?;
    if has_created_organization(&mut *tx, &session.user_id).await? {
        let err = SlabError::conflict("You already have an active organization that you created.");
        if prefers_html_page(&headers) {
            drop(tx);
            return Ok(htmx::flash_redirect(
                &ctx.auth,
                &headers,
                jar,
                crate::routes::organizations::list_organizations(),
                &Flash::error(error_flash_message(&err)),
            ));
        }
        return Err(err);
    }
    let (org_count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM organizations")
        .fetch_one(&mut *tx)
        .await?;
    if org_count >= max_organizations_global() {
        let err = SlabError::too_many_requests(300, organization_limit_message());
        if prefers_html_page(&headers) {
            drop(tx);
            return Ok(htmx::flash_redirect(
                &ctx.auth,
                &headers,
                jar,
                crate::routes::organizations::list_organizations(),
                &Flash::error(error_flash_message(&err)),
            ));
        }
        return Err(err);
    }

    // Clear stale created_by references on organizations this user no longer belongs to
    // so the unique index allows creating one active organization.
    sqlx::query(
        "UPDATE organizations \
         SET created_by = NULL \
         WHERE created_by = ? \
           AND created_by IS NOT NULL \
           AND NOT EXISTS ( \
               SELECT 1 FROM organization_members m \
               WHERE m.organization_id = organizations.id AND m.user_id = ? \
           )",
    )
    .bind(&session.user_id)
    .bind(&session.user_id)
    .execute(&mut *tx)
    .await?;

    let org_id = id::new("org");
    let slug = unique_org_slug(&mut *tx, &name, &org_id).await?;
    let now = ctx.clock.now_rfc3339();

    sqlx::query(
        "INSERT INTO organizations (id, name, slug, created_at, created_by) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&org_id)
    .bind(&name)
    .bind(&slug)
    .bind(&now)
    .bind(&session.user_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO settings (id, site_name, tagline, logo_blob_id, updated_at) \
         VALUES (?, ?, ?, NULL, ?)",
    )
    .bind(settings_id_for_org(&org_id))
    .bind(&name)
    .bind(Brand::default().tagline)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO organization_members (organization_id, user_id, role, created_at) \
         VALUES (?, ?, 'admin', ?)",
    )
    .bind(&org_id)
    .bind(&session.user_id)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "organization.created",
            "organization",
            &org_id,
            &json!({ "name": name }),
        )
        .await?;

    let bound = bind_session_in_tx(
        &ctx,
        &mut tx,
        &jar,
        &session.user_id,
        "admin",
        Some(&org_id),
    )
    .await?;
    let jar = apply_bound_session(&ctx, jar, bound);
    tx.commit().await?;

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::status::show_status(),
        &Flash::success(format!("Created {name}.")),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    #[tokio::test]
    async fn user_can_create_at_most_one_organization() {
        let app = crate::test_app().await;
        app.post_form("/organizations", "name=Anon")
            .await
            .assert_unauthorized();

        let cookie = app.acting_as("usr_member", "member").await;
        let bad = app
            .post_form_with_cookie("/organizations", &cookie, "name=A")
            .await;
        bad.assert_status(StatusCode::UNPROCESSABLE_ENTITY)
            .assert_contains("data-field-error=\"name\"")
            .assert_contains("value=\"A\"");

        let first = app
            .post_plain_form_with_cookie("/organizations", &cookie, "name=Acme+Ops")
            .await;
        first.assert_redirect("/dashboard");
        let new_cookie = first.session_cookie().expect("rotated session cookie");

        let (role,): (String,) = sqlx::query_as(
            "SELECT m.role FROM organization_members m \
             JOIN organizations o ON o.id = m.organization_id \
             WHERE o.name = 'Acme Ops' AND m.user_id = 'usr_member'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(role, "admin");

        // Second attempt fails with 409 Conflict
        app.post_plain_form_with_cookie("/organizations", &new_cookie, "name=Second+Org")
            .await
            .assert_status(StatusCode::CONFLICT);

        let (created_count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM organizations WHERE created_by = 'usr_member'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(created_count, 1);

        // User who already started an organization during direct signup cannot create another one
        let signup = app
            .post_form(
                "/signup",
                "name=Alice&email=alice@example.com&password=strong-password-1",
            )
            .await;
        let alice_cookie = signup.session_cookie().expect("alice session");
        sqlx::query("UPDATE users SET email_verified_at = ? WHERE email = 'alice@example.com'")
            .bind(app.ctx.clock.now_rfc3339())
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
        app.post_plain_form_with_cookie("/organizations", &alice_cookie, "name=Extra+Org")
            .await
            .assert_status(StatusCode::CONFLICT);
    }
}
