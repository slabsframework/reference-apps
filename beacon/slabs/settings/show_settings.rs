use axum::extract::State;
use axum::http::Method;
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::render_email_verification_card;
use crate::discovered_slabs::_organizations::{
    load_optional_organization, MAX_PERSONAL_ACCESS_TOKENS,
};

use super::_helpers::{
    load_account_incident_subscriptions, load_account_organizations, load_account_tokens,
    render_change_password_dialog, render_delete_account_dialog,
    render_incident_subscriptions_content, render_token_edit_dialog, render_token_row,
    token_edit_href_template, ChangePasswordForm, DeleteAccountImpact, CHANGE_PASSWORD_DIALOG_ID,
};

pub fn slab() -> SlabDef {
    SlabDef::get("/account", handle)
        .name("settings.show_settings")
        .summary(
            "Account page for profile, incident notifications, API tokens, and account deletion",
        )
}

#[derive(Debug, sqlx::FromRow)]
struct AccountUser {
    name: String,
    email: String,
    email_verified_at: Option<String>,
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<(CookieJar, Markup)> {
    let session = ctx.auth.require_session(&jar).await?;
    let current_org = load_optional_organization(&ctx, &jar, Some(&session)).await;
    let has_org = current_org.is_some();
    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let theme = crate::discovered_slabs::_layout::resolve_theme(&ctx, &jar);

    let brand = match current_org.as_ref() {
        Some(org) => crate::discovered_slabs::_layout::load_brand_for_org(&ctx, org).await,
        None => crate::discovered_slabs::_layout::Brand::default(),
    };

    let user: AccountUser =
        sqlx::query_as("SELECT name, email, email_verified_at FROM users WHERE id = ?")
            .bind(&session.user_id)
            .fetch_optional(ctx.db.reader())
            .await?
            .ok_or_else(|| SlabError::not_found("Account not found."))?;

    let subscriptions =
        load_account_incident_subscriptions(ctx.db.reader(), &session.user_id, &user.email).await?;

    // Tokens are listed across every organization, so this card reads the same
    // whichever organization is active. Only new tokens use the active one.
    let now_rfc = ctx.clock.now_rfc3339();
    let tokens = load_account_tokens(ctx.db.reader(), &session.user_id, &now_rfc).await?;
    let token_count = i64::try_from(tokens.len()).unwrap_or(0);
    let at_token_limit = token_count >= MAX_PERSONAL_ACCESS_TOKENS;
    let show_tokens_card = has_org || !tokens.is_empty();

    let account_orgs = load_account_organizations(ctx.db.reader(), &session.user_id).await?;
    let delete_impact = DeleteAccountImpact::from_organizations(account_orgs);
    let csrf_token = html::action_token(
        &ctx.auth,
        &session.id,
        &Method::POST,
        crate::routes::settings::update_password(),
    );
    let delete_token = html::action_token(
        &ctx.auth,
        &session.id,
        &Method::POST,
        crate::routes::settings::delete_account(),
    );

    let subtitle = if !has_org {
        "Update your display name, manage incident notifications, or open Organizations to create one."
    } else {
        "Update your display name, manage organization incident notifications, and manage personal access tokens."
    };

    let body = maud! {
        section class="space-y-7" {
            header class="space-y-1" {
                h1 class="text-2xl font-semibold tracking-[-0.025em]" { "Account" }
                p class="text-sm text-muted-foreground" {
                    (subtitle)
                }
            }

            @if !has_org {
                article id="no-organization-card" class="card min-w-0" {
                    header {
                        h2 class="text-base font-semibold tracking-[-0.015em]" { "No organization" }
                        p { "You do not belong to an organization right now. Open Organizations to create one or wait for an invitation." }
                    }
                    section {
                        a href=(crate::routes::organizations::list_organizations()) class="btn-outline w-full sm:w-auto" {
                            "Open organizations"
                        }
                    }
                }
            }

            @if user.email_verified_at.is_none() {
                (render_email_verification_card(
                    &user.email,
                    "Verify your email address to invite teammates, add outgoing webhooks, and create organizations.",
                    crate::routes::settings::show_settings(),
                ))
            }

            article id="profile-card" class="card min-w-0" {
                header {
                    h2 class="text-base font-semibold tracking-[-0.015em]" { "Profile" }
                    p { "Update the display name shown to your organization members." }
                }
                section {
                    form
                        method="post"
                        action=(crate::routes::settings::update_profile())
                        class="form grid gap-4 max-w-xl"
                    {
                        div class="grid gap-1.5" {
                            label for="account-name" class="label" { "Name" }
                            input
                                id="account-name"
                                name="name"
                                type="text"
                                autocomplete="name"
                                required
                                minlength="2"
                                maxlength="100"
                                value=(user.name)
                                class="input w-full";
                        }
                        div class="grid gap-1.5" {
                            span class="label" { "Email" }
                            p class="text-sm text-muted-foreground font-mono break-all" { (user.email) }
                        }
                        button type="submit" class="btn w-full sm:w-auto justify-self-start" {
                            "Save name"
                        }
                    }
                }
            }

            article id="password-card" class="card min-w-0" {
                header {
                    h2 class="text-base font-semibold tracking-[-0.015em]" { "Password" }
                    p {
                        "Change the password you use to sign in. Changing it signs you out on your other devices."
                        @if token_count > 0 {
                            " You can delete your personal access tokens at the same time."
                        }
                    }
                }
                section {
                    a
                        id="change-password-trigger"
                        href=(crate::routes::settings::edit_password())
                        data-dialog-open=(CHANGE_PASSWORD_DIALOG_ID)
                        class="btn-outline w-full sm:w-auto"
                    {
                        "Change password"
                    }
                    (render_change_password_dialog(
                        &ChangePasswordForm {
                            email: &user.email,
                            token_count: u64::try_from(tokens.len()).unwrap_or(0),
                            revoke_tokens: false,
                        },
                        &csrf_token,
                    ))
                }
            }

            article id="incident-subscriptions-card" class="card min-w-0" {
                header {
                    h2 class="text-base font-semibold tracking-[-0.015em]" { "Incident notifications" }
                    p {
                        "Organization incident alerts sent to "
                        span class="font-mono text-foreground break-all" { (user.email) }
                        ". Unsubscribing removes organizations you do not belong to and lets you re-subscribe to your own organizations."
                    }
                }
                section {
                    (render_incident_subscriptions_content(&subscriptions))
                }
            }

            @if show_tokens_card {
                article id="tokens-card" class="card min-w-0" {
                    header {
                        div class="flex flex-wrap items-start justify-between gap-3" {
                            div class="space-y-0.5 min-w-0" {
                                h2 class="text-base font-semibold tracking-[-0.015em]" { "Personal access tokens" }
                                p {
                                    "Bearer tokens for CI and automation. Each token can only access the organization it was created in. You can have up to "
                                    (MAX_PERSONAL_ACCESS_TOKENS)
                                    " tokens across all your organizations. Create them here or with "
                                    code class="break-all font-mono" { "POST " (crate::routes::auth::create_api_token()) }
                                    ". "
                                    a href=(format!("{}#api-endpoints", crate::routes::docs::show_docs())) class="underline underline-offset-4 hover:text-foreground" { "Read API docs" }
                                    "."
                                }
                            }
                            span id="token-count-pill" class="status-pill pill-pending" {
                                span id="token-count" class="font-mono" { (token_count) }
                                " of " (MAX_PERSONAL_ACCESS_TOKENS) " tokens"
                            }
                        }
                    }
                    section class="space-y-4" {
                        div id="tokens-table-wrap" class=(if tokens.is_empty() { "overflow-x-auto hidden" } else { "overflow-x-auto" }) {
                            table class="table w-full text-sm" {
                                thead {
                                    tr {
                                        th { "Name" }
                                        th { "Organization" }
                                        th { "Permission" }
                                        th { "Created" }
                                        th class="text-right" { "Action" }
                                    }
                                }
                                tbody id="tokens-tbody" data-edit-href-template=(token_edit_href_template()) {
                                    @for token in &tokens {
                                        (render_token_row(token))
                                    }
                                }
                            }
                        }
                        p id="token-limit-notice" class="text-sm text-muted-foreground" hidden[!at_token_limit] {
                            "You have reached the limit of " (MAX_PERSONAL_ACCESS_TOKENS) " personal access tokens. Delete a token to create a new one."
                        }
                        @if let Some(org) = current_org.as_ref() {
                            form
                                id="token-create-form"
                                method="post"
                                action=(crate::routes::auth::create_api_token())
                                data-json-form="true"
                                data-result-target="token-form-result"
                                data-token-table="tokens-tbody"
                                data-token-limit=(MAX_PERSONAL_ACCESS_TOKENS)
                                hidden[at_token_limit]
                                class="form grid gap-4 max-w-2xl"
                            {
                                p id="token-organization-note" class="text-sm text-muted-foreground" {
                                    "New tokens can only access "
                                    strong class="text-foreground" { (org.name) }
                                    ", the organization you are signed in to."
                                }
                                div class="grid gap-1.5" {
                                    label for="token-description" class="label" { "Name" }
                                    input
                                        id="token-description"
                                        name="description"
                                        type="text"
                                        autocomplete="off"
                                        required
                                        maxlength="120"
                                        placeholder="GitHub Actions deploy check"
                                        class="input w-full";
                                }
                                div class="grid gap-1.5" {
                                    label for="token-permission" class="label" { "Permission" }
                                    select id="token-permission" name="permission" class="select w-full" {
                                        option value="read" { "Read-only" }
                                        option value="write" { "Read and write" }
                                    }
                                }
                                button type="submit" class="btn-outline w-full sm:w-auto justify-self-start" {
                                    "Create API token"
                                }
                            }
                        }
                        div id="token-form-result" role="status" aria-live="polite" class="empty:hidden" {}
                        (render_token_edit_dialog())
                    }
                }
            }

            article id="delete-account-card" class="card bc-danger-card min-w-0" {
                header {
                    h2 class="text-base font-semibold tracking-[-0.015em]" { "Delete account" }
                    p {
                        @match delete_impact.sole_member_orgs.as_slice() {
                            [] => {
                                "Permanently delete your account, active sessions, and personal access tokens. This action cannot be undone."
                            }
                            [sole_org] => {
                                "Permanently delete your account, active sessions, and personal access tokens. You are the only member left in "
                                strong class="text-foreground" { (sole_org.name) }
                                ", so deleting your account also deletes that organization and its monitors. This action cannot be undone."
                            }
                            sole_orgs => {
                                "Permanently delete your account, active sessions, and personal access tokens. You are the only member left in "
                                (sole_orgs.len())
                                " organizations, so deleting your account also deletes them and their monitors. This action cannot be undone."
                            }
                        }
                    }
                }
                section {
                    a
                        id="delete-account-trigger"
                        href=(crate::routes::settings::confirm_delete_account())
                        data-dialog-open="delete-account-dialog"
                        class="btn-destructive w-full sm:w-auto"
                    {
                        "Delete account"
                    }
                    (render_delete_account_dialog(&delete_impact, &delete_token))
                }
            }
        }
    };

    Ok((
        jar,
        crate::discovered_slabs::_layout::shell_themed(
            &ctx,
            &brand,
            &crate::discovered_slabs::_layout::ShellNav::new(
                Some(&session),
                current_org.as_ref(),
                crate::routes::settings::show_settings(),
            ),
            theme,
            "Account",
            flash.as_ref(),
            body,
        ),
    ))
}

#[cfg(test)]
mod tests {
    use slabs::prelude::id;

    #[tokio::test]
    async fn account_page_shows_profile_subscriptions_tokens_and_delete_without_org_cards() {
        let app = crate::test_app().await;

        app.get("/account").await.assert_unauthorized();

        let admin_cookie = app.acting_as("usr_admin", "admin").await;
        let admin_res = app.get_with_cookie("/account", &admin_cookie).await;
        admin_res
            .assert_ok()
            .assert_contains("<title>Account · Beacon Probes</title>")
            .assert_contains(">Account</h1>")
            .assert_contains("id=\"profile-card\"")
            .assert_contains("action=\"/account/profile\"")
            .assert_contains("id=\"account-name\"")
            .assert_contains("id=\"incident-subscriptions-card\"")
            .assert_contains("/api/tokens")
            .assert_contains("id=\"delete-account-card\"")
            .assert_contains("data-bug-widget")
            .assert_contains("data-bug-dialog")
            .assert_contains("data-bug-trigger")
            .assert_contains("data-bug-close")
            .assert_contains("/support/report_bug")
            .assert_contains("slabs/_layout.rs");

        let html = admin_res.text();
        let main_start = html
            .find("<main id=\"main-content\"")
            .expect("main element");
        let main_end = html[main_start..].find("</main>").expect("closing main");
        let main_html = &html[main_start..main_start + main_end];
        assert!(
            !main_html.contains("/support/report_bug"),
            "bug report form must live in the floating widget, not inside account <main>"
        );
        assert!(
            !main_html.contains("Site branding"),
            "site branding must live on /organization"
        );
        assert!(
            !main_html.contains("/settings/logo"),
            "brand logo must live on /organization"
        );
        assert!(
            !main_html.contains("Outgoing webhooks"),
            "outgoing webhooks must live on /organization"
        );
        assert!(
            !main_html.contains("id=\"subscribers-card\""),
            "subscribers card must live on /organization"
        );

        let profile_pos = main_html.find("id=\"profile-card\"").expect("profile card");
        let password_pos = main_html
            .find("id=\"password-card\"")
            .expect("password card");
        let subs_pos = main_html
            .find("id=\"incident-subscriptions-card\"")
            .expect("incident subscriptions card");
        let tokens_pos = main_html.find("id=\"tokens-card\"").expect("tokens card");
        let delete_pos = main_html
            .find("id=\"delete-account-card\"")
            .expect("delete account card");
        assert!(profile_pos < password_pos);
        assert!(password_pos < subs_pos);
        assert!(subs_pos < tokens_pos);
        assert!(main_html.contains("id=\"change-password-trigger\""));
        assert!(main_html.contains("href=\"/account/password\""));
        assert!(main_html.contains("data-dialog-open=\"change-password-dialog\""));
        assert!(main_html.contains("id=\"change-password-dialog\""));
        assert!(tokens_pos < delete_pos);
        assert!(main_html.contains("id=\"delete-account-trigger\""));
        assert!(main_html.contains("data-dialog-open=\"delete-account-dialog\""));
        assert!(main_html.contains("id=\"delete-account-dialog\""));
        assert!(main_html.contains("action=\"/settings/account/delete\""));
        assert!(main_html.contains("This action is permanent and cannot be undone."));
    }

    #[tokio::test]
    async fn lists_member_and_external_organization_subscriptions() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();

        let ext_org = id::new("org");
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at)
             VALUES (?, 'External Cloud', 'external-cloud', ?)",
        )
        .bind(&ext_org)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO subscribers (id, organization_id, email, confirmed, created_at, confirmed_at)
             VALUES (?, ?, 'usr_member@example.test', 1, ?, ?)",
        )
        .bind(id::new("sub"))
        .bind(&ext_org)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let member_cookie = app.acting_as("usr_member", "member").await;
        let res = app.get_with_cookie("/account", &member_cookie).await;
        res.assert_ok()
            .assert_contains("Beacon Probes")
            .assert_contains("/account/subscriptions/org_beacon/subscribe")
            .assert_contains("External Cloud")
            .assert_contains(&format!("/account/subscriptions/{ext_org}/unsubscribe"));
    }

    #[tokio::test]
    async fn lists_tokens_from_every_organization_and_names_the_current_one() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let north = id::new("org");
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at) VALUES (?, 'North Ops', 'north-ops', ?)",
        )
        .bind(&north)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at) \
             VALUES (?, 'usr_member', 'member', ?)",
        )
        .bind(&north)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        crate::org_token(&app, "usr_member", "org_beacon", "Beacon deploys", "write").await;
        crate::org_token(&app, "usr_member", &north, "North scraper", "read").await;

        let cookie = app.acting_as("usr_member", "member").await;
        let north_cookie = crate::with_org_cookie(&app, &cookie, &north);
        for (session_cookie, current_org) in
            [(&cookie, "Beacon Probes"), (&north_cookie, "North Ops")]
        {
            let res = app.get_with_cookie("/account", session_cookie).await;
            res.assert_ok()
                .assert_contains("id=\"token-count\" class=\"font-mono\">2</span> of 5 tokens")
                .assert_contains("Each token can only access the organization it was created in.")
                .assert_contains("up to 5 tokens across all your organizations")
                .assert_contains("Beacon deploys")
                .assert_contains("North scraper")
                .assert_contains("<td class=\"break-words\">Beacon Probes</td>")
                .assert_contains("<td class=\"break-words\">North Ops</td>")
                .assert_contains(&format!(
                    "New tokens can only access <strong class=\"text-foreground\">{current_org}</strong>"
                ))
                .assert_contains("data-dialog-open=\"token-edit-dialog\"")
                .assert_contains("id=\"token-edit-dialog\"")
                .assert_contains("data-action-template=\"/account/tokens/__TOKEN_ID__\"")
                .assert_contains("data-action-template=\"/account/tokens/__TOKEN_ID__/delete\"")
                .assert_contains(">Update</button>")
                .assert_contains(">Delete</button>");
        }
    }

    #[tokio::test]
    async fn hides_token_form_when_user_reaches_five_token_limit() {
        let app = crate::test_app().await;
        let member_cookie = app.acting_as("usr_member", "member").await;

        for idx in 1..=5 {
            crate::org_token(
                &app,
                "usr_member",
                "org_beacon",
                &format!("Token {idx}"),
                "read",
            )
            .await;
        }

        let res = app.get_with_cookie("/account", &member_cookie).await;
        res.assert_ok()
            .assert_contains("id=\"token-count\" class=\"font-mono\">5</span> of 5 tokens")
            .assert_contains(
                "You have reached the limit of 5 personal access tokens. Delete a token to create a new one.",
            )
            .assert_contains("Token 1")
            .assert_contains("Token 5");
        let html = res.text();
        assert!(html.contains("id=\"token-create-form\""));
        assert!(html.contains("data-token-limit=\"5\" hidden"));
    }

    #[tokio::test]
    async fn delete_account_modal_warns_sole_members_about_organization_deletion() {
        let app = crate::test_app().await;

        let member_cookie = app.acting_as("usr_member", "member").await;
        let shared_html = app
            .get_with_cookie("/account", &member_cookie)
            .await
            .assert_ok()
            .text();
        assert!(shared_html.contains("Delete your account?"));
        assert!(shared_html.contains("Delete account permanently"));
        assert!(!shared_html.contains("Your organization will also be deleted."));

        let signup = app
            .post_form(
                "/signup",
                "name=North+Ops&email=north@example.com&password=strong-password-1",
            )
            .await;
        let solo_cookie = signup.session_cookie().expect("solo session");
        let solo_html = app
            .get_with_cookie("/account", &solo_cookie)
            .await
            .assert_ok()
            .text();
        assert!(solo_html.contains("Delete your account and organization?"));
        assert!(solo_html.contains("Your organization will also be deleted."));
        assert!(solo_html.contains("North's Organization"));
        assert!(solo_html.contains("Delete account and organization"));

        let (user_id,): (String,) =
            sqlx::query_as("SELECT id FROM users WHERE email = 'north@example.com'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        let second_org_id = id::new("org");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at) VALUES (?, 'South Ops', 'south-ops', ?)",
        )
        .bind(&second_org_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at) VALUES (?, ?, 'admin', ?)",
        )
        .bind(&second_org_id)
        .bind(&user_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        let multi_solo_html = app
            .get_with_cookie("/account", &solo_cookie)
            .await
            .assert_ok()
            .text();
        assert!(multi_solo_html.contains("Delete your account and organizations?"));
        assert!(multi_solo_html.contains("These organizations will also be deleted."));
        assert!(multi_solo_html.contains("North's Organization"));
        assert!(multi_solo_html.contains("South Ops"));
        assert!(multi_solo_html.contains("Delete account and organizations"));
    }

    #[tokio::test]
    async fn user_with_no_organizations_sees_only_account_controls_and_open_organizations_card() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let user_id = id::new("usr");
        sqlx::query(
            "INSERT INTO users (id, email, name, password_hash, role, created_at) \
             VALUES (?, 'noorg@example.com', 'No Org', 'hash', 'member', ?)",
        )
        .bind(&user_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO subscribers (id, email, confirmed, created_at, confirmed_at) \
             VALUES (?, 'secret-sub@example.com', 1, ?, ?)",
        )
        .bind(id::new("sub"))
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        app.ctx
            .webhooks
            .register(
                "global",
                "Secret Hook",
                "https://hooks.example.com/secret",
                &["incident.created".to_string()],
            )
            .await
            .unwrap();

        let cookie = app.acting_as(&user_id, "member").await;
        let res = app.get_with_cookie("/account", &cookie).await;
        res.assert_ok()
            .assert_contains("id=\"no-organization-card\"")
            .assert_contains("Open organizations")
            .assert_contains("id=\"profile-card\"")
            .assert_contains("id=\"password-card\"")
            .assert_contains("id=\"change-password-dialog\"")
            .assert_contains("id=\"incident-subscriptions-card\"")
            .assert_contains("id=\"delete-account-card\"")
            .assert_contains("id=\"delete-account-dialog\"")
            .assert_contains("href=\"/organizations\"");

        let html = res.text();
        assert!(!html.contains("Site branding"));
        assert!(!html.contains("Outgoing webhooks"));
        assert!(!html.contains("Secret Hook"));
        assert!(!html.contains("Personal access tokens"));
        assert!(!html.contains("id=\"subscribers-card\""));
        assert!(!html.contains("secret-sub@example.com"));
        assert!(!html.contains("href=\"/monitors\""));
        assert!(!html.contains("href=\"/docs\""));
        assert!(html.contains("id=\"verify-email-card\""));
        assert!(html.contains("inputmode=\"numeric\" autocomplete=\"one-time-code\""));
        assert!(html.contains("Send verification code"));
    }
}
