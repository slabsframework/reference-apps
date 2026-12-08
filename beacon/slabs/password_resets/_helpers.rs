//! Forgot-password flow: email address, then an emailed code, then a new password.
//!
//! Each step hands the next one a short-lived signed cookie, so neither the email
//! address nor anything secret appears in a URL. The final step's grant is tied to
//! the stored password hash, so it stops working once the password changes.

use std::collections::BTreeMap;
use std::time::Duration;

use axum::{http::HeaderMap, response::Response};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::{resolve_theme, shell_themed, Brand, ShellNav};
use crate::discovered_slabs::_organizations::load_optional_organization;
use crate::discovered_slabs::_passwords::{
    first_invalid_input, render_password_input, render_revoke_tokens_checkbox, PasswordInput,
    PASSWORD_LENGTH_HINT,
};

/// Magic-link purpose for reset codes. Sign-in codes use `"login"`, so neither works for the other.
pub const RESET_PURPOSE: &str = "password_reset";
pub const RESET_TTL_MINUTES: i64 = 15;
const RESET_TTL: Duration = Duration::from_secs(15 * 60);

const EMAIL_COOKIE: &str = "beacon_password_reset_email";
const GRANT_COOKIE: &str = "beacon_password_reset";
const GRANT_DOMAIN: &str = "password_reset_grant";

/// Issue a reset code for `email`, replacing any earlier one. Slabs puts a digit in
/// every code, so Gmail's copy-code button picks it up.
pub async fn issue_reset_code(ctx: &AppCtx, email: &str) -> SlabResult<String> {
    let issued = ctx
        .auth
        .issue_magic_link(email, RESET_PURPOSE, RESET_TTL_MINUTES)
        .await?;
    Ok(issued.code)
}

/// Remember the email address between the request and code steps.
pub fn remember_email(ctx: &AppCtx, jar: CookieJar, email: &str) -> SlabResult<CookieJar> {
    Ok(jar.add(ctx.auth.sign_cookie(EMAIL_COOKIE, email, RESET_TTL)?))
}

pub fn remembered_email(ctx: &AppCtx, jar: &CookieJar) -> Option<String> {
    ctx.auth.verify_cookie(jar, EMAIL_COOKIE)
}

/// The account a verified reset code unlocked, re-read on every use.
pub struct ResetGrant {
    pub user_id: String,
    pub email: String,
    pub password_hash: String,
    /// Whether someone proved control of the address before this reset.
    pub email_verified: bool,
}

fn grant_fingerprint(ctx: &AppCtx, user_id: &str, password_hash: &str) -> String {
    ctx.auth
        .sign_with_domain(GRANT_DOMAIN, &format!("{user_id}\0{password_hash}"))
}

/// Swap the email cookie for a grant that lets this browser set a new password.
pub fn grant_reset(
    ctx: &AppCtx,
    jar: CookieJar,
    user_id: &str,
    password_hash: &str,
) -> SlabResult<CookieJar> {
    let value = format!(
        "{user_id}:{}",
        grant_fingerprint(ctx, user_id, password_hash)
    );
    Ok(jar
        .add(ctx.auth.sign_cookie(GRANT_COOKIE, &value, RESET_TTL)?)
        .add(ctx.auth.clear_cookie(EMAIL_COOKIE)))
}

/// Load the grant, or `None` when it is missing, expired, or already used.
pub async fn load_grant(ctx: &AppCtx, jar: &CookieJar) -> SlabResult<Option<ResetGrant>> {
    let Some(value) = ctx.auth.verify_cookie(jar, GRANT_COOKIE) else {
        return Ok(None);
    };
    let Some((user_id, fingerprint)) = value.split_once(':') else {
        return Ok(None);
    };
    let account: Option<(String, String, Option<String>)> =
        sqlx::query_as("SELECT email, password_hash, email_verified_at FROM users WHERE id = ?")
            .bind(user_id)
            .fetch_optional(ctx.db.reader())
            .await?;
    let Some((email, password_hash, email_verified_at)) = account else {
        return Ok(None);
    };
    // The fingerprint covers the stored hash, so a reset, a change, or a newer
    // grant's reset makes this grant stop working.
    if !ctx.auth.verify_with_domain(
        GRANT_DOMAIN,
        &format!("{user_id}\0{password_hash}"),
        fingerprint,
    ) {
        return Ok(None);
    }
    Ok(Some(ResetGrant {
        user_id: user_id.to_string(),
        email,
        password_hash,
        email_verified: email_verified_at.is_some(),
    }))
}

pub fn clear_grant(ctx: &AppCtx, jar: CookieJar) -> CookieJar {
    jar.add(ctx.auth.clear_cookie(GRANT_COOKIE))
}

/// Send the browser back to the first step after its cookie expired.
pub fn start_over(ctx: &AppCtx, headers: &HeaderMap, jar: CookieJar) -> Response {
    htmx::flash_redirect(
        &ctx.auth,
        headers,
        jar,
        crate::routes::password_resets::show_forgot(),
        &Flash::error("Your reset code expired. Enter your email address to get a new one."),
    )
}

async fn reset_shell(
    ctx: &AppCtx,
    jar: &CookieJar,
    current_path: &str,
    title: &str,
    flash: Option<&Flash>,
    intro: Markup,
    content: Markup,
) -> SlabResult<Markup> {
    let session = ctx.auth.optional_session(jar).await?;
    let current_org = load_optional_organization(ctx, jar, session.as_ref()).await;
    let theme = resolve_theme(ctx, jar);
    let brand = Brand::app_default();

    Ok(shell_themed(
        ctx,
        &brand,
        &ShellNav::new(session.as_ref(), current_org.as_ref(), current_path),
        theme,
        title,
        flash,
        maud! {
            div class="mx-auto w-full max-w-md py-4 sm:py-8 space-y-5" {
                section class="card" {
                    header class="space-y-1" {
                        h1 class="text-xl font-semibold tracking-[-0.025em]" { (title) }
                        p { (intro) }
                    }
                    section class="space-y-4" { (content) }
                }
            }
        },
    ))
}

const LINK_CLASS: &str =
    "font-medium text-muted-foreground hover:text-foreground underline underline-offset-4";

pub async fn render_forgot_page(
    ctx: &AppCtx,
    jar: &CookieJar,
    flash: Option<&Flash>,
    email: &str,
    errors: &BTreeMap<String, Vec<String>>,
) -> SlabResult<Markup> {
    let invalid = errors.get("email").is_some_and(|m| !m.is_empty());
    let content = maud! {
        form
            id="forgot-password-form"
            method="post"
            action=(crate::routes::password_resets::request_code())
            class="space-y-4"
        {
            div class="space-y-1.5" {
                label for="forgot-password-email" class="label" { "Email" }
                input
                    id="forgot-password-email"
                    type="email"
                    name="email"
                    value=(email)
                    autocomplete="email"
                    spellcheck="false"
                    required
                    autofocus
                    aria-invalid=[invalid.then_some("true")]
                    placeholder="ops@example.com"
                    class="input w-full";
                (field_error(errors, "email"))
            }
            button type="submit" class="btn-primary w-full" { "Email me a code" }
        }
        p class="text-sm text-center" {
            a href=(crate::routes::auth::show_login()) class=(LINK_CLASS) { "Back to sign in" }
        }
    };
    reset_shell(
        ctx,
        jar,
        crate::routes::password_resets::show_forgot(),
        "Reset your password",
        flash,
        maud! { "Enter the email address you sign in with. We will email you a 6-character code." },
        content,
    )
    .await
}

pub async fn render_code_page(
    ctx: &AppCtx,
    jar: &CookieJar,
    flash: Option<&Flash>,
    email: &str,
    errors: &BTreeMap<String, Vec<String>>,
) -> SlabResult<Markup> {
    let invalid = errors.get("code").is_some_and(|m| !m.is_empty());
    let content = maud! {
        form
            id="reset-code-form"
            method="post"
            action=(crate::routes::password_resets::verify_code())
            class="space-y-4"
        {
            div class="space-y-1.5" {
                label for="reset-code" class="label" { "Reset code" }
                input
                    id="reset-code"
                    type="text"
                    name="code"
                    autocomplete="one-time-code"
                    autocapitalize="characters"
                    spellcheck="false"
                    required
                    autofocus
                    maxlength="12"
                    aria-invalid=[invalid.then_some("true")]
                    placeholder="ABC234"
                    class="input w-full uppercase tracking-widest font-mono";
                (field_error(errors, "code"))
            }
            button type="submit" class="btn-primary w-full" { "Continue" }
        }
        div class="flex flex-wrap items-center justify-between gap-x-4 gap-y-2 text-sm" {
            form
                method="post"
                action=(crate::routes::password_resets::request_code())
                class="m-0"
            {
                input type="hidden" name="email" value=(email);
                input type="hidden" name="resend" value="1";
                button type="submit" class=(format!("{LINK_CLASS} cursor-pointer")) {
                    "Send a new code"
                }
            }
            a href=(crate::routes::password_resets::show_forgot()) class=(LINK_CLASS) {
                "Use a different email address"
            }
        }
    };
    reset_shell(
        ctx,
        jar,
        crate::routes::password_resets::show_code(),
        "Enter your reset code",
        flash,
        maud! {
            "If "
            strong class="font-medium text-foreground break-all" { (email) }
            " belongs to a Beacon Probes account, we sent it a 6-character code. The code expires in 15 minutes."
        },
        content,
    )
    .await
}

const NEW_PASSWORD_INPUTS: [PasswordInput; 2] = [
    PasswordInput {
        name: "new_password",
        id: "reset-password-new",
        label: "New password",
        autocomplete: "new-password",
        hint: Some(PASSWORD_LENGTH_HINT),
        enforce_length: true,
        confirms: None,
    },
    PasswordInput {
        name: "confirm_password",
        id: "reset-password-confirm",
        label: "Confirm new password",
        autocomplete: "new-password",
        hint: None,
        enforce_length: false,
        confirms: Some("reset-password-new"),
    },
];

/// What the new-password form shows besides the password fields.
pub struct NewPasswordForm<'a> {
    pub email: &'a str,
    /// Unexpired personal access tokens. The delete-tokens checkbox appears only when this is above 0.
    pub token_count: u64,
    /// Whether the delete-tokens checkbox is ticked, kept across a 422 response.
    pub revoke_tokens: bool,
    /// An unverified account loses its tokens and webhooks on reset, so it gets a note
    /// instead of the checkbox.
    pub email_verified: bool,
}

/// Passwords are never echoed back; on errors the first invalid field gets focus.
pub async fn render_new_password_page(
    ctx: &AppCtx,
    jar: &CookieJar,
    flash: Option<&Flash>,
    form: &NewPasswordForm<'_>,
    errors: &BTreeMap<String, Vec<String>>,
) -> SlabResult<Markup> {
    let focus_field = first_invalid_input(&NEW_PASSWORD_INPUTS, errors);
    let content = maud! {
        form
            id="reset-password-form"
            method="post"
            action=(crate::routes::password_resets::reset_password())
            class="space-y-4"
        {
            // Unnamed, so it is never submitted. Password managers use it to file
            // the new password under this account.
            input type="text" autocomplete="username" value=(form.email) readonly hidden;
            @for input in &NEW_PASSWORD_INPUTS {
                (render_password_input(input, errors, input.name == focus_field))
            }
            @if !form.email_verified {
                p id="reset-password-reclaim-note" class="text-sm text-muted-foreground" {
                    "Nobody has confirmed this email address before. Anyone can sign up with an address they do not own, so resetting also deletes this account's personal access tokens and the webhooks in organizations it created."
                }
            } @else if form.token_count > 0 {
                (render_revoke_tokens_checkbox(
                    "reset-password-revoke-tokens",
                    form.token_count,
                    form.revoke_tokens,
                ))
            }
            button type="submit" class="btn-primary w-full" { "Reset password" }
        }
    };
    reset_shell(
        ctx,
        jar,
        crate::routes::password_resets::show_new_password(),
        "Choose a new password",
        flash,
        maud! {
            "Choose a new password for "
            strong class="font-medium text-foreground break-all" { (form.email) }
            ". Resetting it signs you out on every device."
        },
        content,
    )
    .await
}
