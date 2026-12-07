//! Password rules, form fields, and the credential revocation that follows a
//! new password. Every flow that sets a password uses this module, so they all
//! apply the same length rule and revoke the same credentials.

use std::collections::BTreeMap;

use serde_json::json;
use slabs::prelude::*;

/// Signup accepts passwords of 8 to 128 characters; new passwords follow the same rule.
pub const MIN_PASSWORD_CHARS: usize = 8;
pub const MAX_PASSWORD_CHARS: usize = 128;
pub const PASSWORD_LENGTH_HINT: &str = "Use 8 to 128 characters.";

/// One password field. Each form declares its own list so field IDs stay unique per page.
pub struct PasswordInput {
    pub name: &'static str,
    pub id: &'static str,
    pub label: &'static str,
    pub autocomplete: &'static str,
    pub hint: Option<&'static str>,
    pub enforce_length: bool,
    /// ID of the input this one must match, checked in `assets/behaviors/password-confirm.js`.
    pub confirms: Option<&'static str>,
}

pub fn render_password_input(
    input: &PasswordInput,
    errors: &BTreeMap<String, Vec<String>>,
    autofocus: bool,
) -> Markup {
    let invalid = errors.get(input.name).is_some_and(|m| !m.is_empty());
    let hint_id = format!("{}-hint", input.id);
    let error_id = format!("{}-error", input.id);
    let described_by = [
        input.hint.map(|_| hint_id.as_str()),
        invalid.then_some(error_id.as_str()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ");

    maud! {
        div class="grid gap-1.5" {
            label for=(input.id) class="label" { (input.label) }
            input
                id=(input.id)
                name=(input.name)
                type="password"
                autocomplete=(input.autocomplete)
                required
                minlength=[input.enforce_length.then_some(MIN_PASSWORD_CHARS)]
                maxlength=[input.enforce_length.then_some(MAX_PASSWORD_CHARS)]
                data-password-confirm=[input.confirms]
                autofocus[autofocus]
                aria-invalid=[invalid.then_some("true")]
                aria-describedby=[(!described_by.is_empty()).then_some(described_by.as_str())]
                class="input w-full";
            @if let Some(hint) = input.hint {
                p id=(hint_id) class="text-xs text-muted-foreground" { (hint) }
            }
            @if invalid {
                div id=(error_id) data-password-error="" {
                    (field_error(errors, input.name))
                }
            }
        }
    }
}

/// The name of the first input in `inputs` that has an error, or the first input.
pub fn first_invalid_input(
    inputs: &[PasswordInput],
    errors: &BTreeMap<String, Vec<String>>,
) -> &'static str {
    inputs
        .iter()
        .find(|input| errors.get(input.name).is_some_and(|m| !m.is_empty()))
        .or_else(|| inputs.first())
        .map_or("", |input| input.name)
}

/// Unticked by default, so a routine password change leaves integrations running.
pub fn render_revoke_tokens_checkbox(id: &str, token_count: i64, checked: bool) -> Markup {
    let hint_id = format!("{id}-hint");
    let (label, hint) = if token_count == 1 {
        (
            "Also delete my personal access token".to_string(),
            "Integrations that use it stop working until you create a new token.",
        )
    } else {
        (
            format!("Also delete my {token_count} personal access tokens"),
            "Integrations that use them stop working until you create new tokens.",
        )
    };
    maud! {
        div class="grid gap-1.5" {
            label for=(id) class="label gap-3 font-normal" {
                input
                    id=(id)
                    type="checkbox"
                    name="revoke_tokens"
                    value="1"
                    checked[checked]
                    aria-describedby=(hint_id)
                    class="input";
                (label)
            }
            p id=(hint_id) class="text-xs text-muted-foreground" { (hint) }
        }
    }
}

/// Count the user's unexpired personal access tokens, using the same rule as the Account page list.
pub async fn count_active_tokens<'e, E>(executor: E, user_id: &str, now: &str) -> SlabResult<i64>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    let (count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM slabs_access_tokens \
         WHERE user_id = ? AND (expires_at IS NULL OR expires_at > ?)",
    )
    .bind(user_id)
    .bind(now)
    .fetch_one(executor)
    .await?;
    Ok(count)
}

/// Add errors for a new password that breaks the length rule or does not match its confirmation.
pub fn validate_new_password(v: &mut Validate, new_password: &str, confirm_password: &str) {
    let length = new_password.chars().count();
    if !(MIN_PASSWORD_CHARS..=MAX_PASSWORD_CHARS).contains(&length) {
        v.push("new_password", PASSWORD_LENGTH_HINT);
    }
    if confirm_password != new_password {
        v.push("confirm_password", "The new passwords do not match.");
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordEvent {
    /// A signed-in user changed their password after entering the current one.
    Changed,
    /// A user set a new password after confirming a code sent to their email address.
    Reset,
}

impl PasswordEvent {
    fn audit_action(self) -> &'static str {
        match self {
            Self::Changed => "account.password_changed",
            Self::Reset => "account.password_reset",
        }
    }

    fn verb(self) -> &'static str {
        match self {
            Self::Changed => "changed",
            Self::Reset => "reset",
        }
    }

    fn unrecognized_advice(self) -> &'static str {
        match self {
            Self::Changed => {
                "If you did not make this change, reset your password and delete any personal access tokens you do not recognize."
            }
            // A reset needs a code from this inbox, so whoever made it could read this email account.
            Self::Reset => {
                "If you did not make this change, someone else can read your email. Secure your email account, then reset your password again."
            }
        }
    }
}

/// The account whose password is being replaced, as read before the write transaction.
pub struct PasswordAccount<'a> {
    pub user_id: &'a str,
    pub email: &'a str,
    /// The stored hash the caller verified against. The update only applies while it is unchanged.
    pub current_hash: &'a str,
}

#[derive(Debug, Clone, Copy)]
pub struct PasswordReplaced {
    /// Browser sessions deleted, including the one that made the request.
    pub sessions_revoked: u64,
    pub tokens_deleted: u64,
}

fn notice_body(event: PasswordEvent, email: &str, at: &str, tokens_deleted: bool) -> String {
    let mut lines = vec![
        format!(
            "The password for {email} on Beacon Probes was {} on {at}.",
            event.verb()
        ),
        "Beacon Probes signed you out on your other devices.".to_string(),
    ];
    if tokens_deleted {
        lines.push("Beacon Probes also deleted your personal access tokens.".to_string());
    }
    lines.push("If you made this change, you do not need to do anything.".to_string());
    lines.push(event.unrecognized_advice().to_string());
    lines.join("\n")
}

/// Store `new_hash` and revoke the credentials an old password could have produced:
/// every browser session, every unused sign-in or reset code for the email
/// address, and, when `revoke_tokens` is set, every personal access token. Also
/// records an audit entry and queues a notice email, both in `tx`, so they happen
/// only if the caller commits.
///
/// Returns 409 Conflict when the stored hash no longer equals
/// `account.current_hash`, so two concurrent changes cannot both succeed.
/// Callers that keep the user signed in issue a fresh session afterwards.
pub async fn replace_password_in_tx(
    ctx: &AppCtx,
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    account: &PasswordAccount<'_>,
    new_hash: &str,
    revoke_tokens: bool,
    event: PasswordEvent,
) -> SlabResult<PasswordReplaced> {
    let updated =
        sqlx::query("UPDATE users SET password_hash = ? WHERE id = ? AND password_hash = ?")
            .bind(new_hash)
            .bind(account.user_id)
            .bind(account.current_hash)
            .execute(&mut **tx)
            .await?;
    if updated.rows_affected() == 0 {
        return Err(SlabError::conflict(
            "Your password changed while this form was open. Start again.",
        ));
    }

    let sessions_revoked = sqlx::query("DELETE FROM slabs_sessions WHERE user_id = ?")
        .bind(account.user_id)
        .execute(&mut **tx)
        .await?
        .rows_affected();

    let tokens_deleted = if revoke_tokens {
        sqlx::query("DELETE FROM slabs_access_tokens WHERE user_id = ?")
            .bind(account.user_id)
            .execute(&mut **tx)
            .await?
            .rows_affected()
    } else {
        0
    };

    ctx.auth.revoke_magic_links_in_tx(tx, account.email).await?;

    ctx.audit
        .record_in_tx(
            tx,
            Some(account.user_id),
            event.audit_action(),
            "user",
            account.user_id,
            &json!({
                "sessions_revoked": sessions_revoked,
                "tokens_deleted": tokens_deleted,
            }),
        )
        .await?;

    let at = ctx
        .clock
        .now()
        .format("%b %-d, %Y at %H:%M UTC")
        .to_string();
    ctx.jobs
        .enqueue_in_tx(
            tx,
            "send_alert_email",
            json!({
                "is_auth_email": true,
                "to": account.email,
                "subject": format!("Your Beacon Probes password was {}", event.verb()),
                "headline": format!("Your password was {}", event.verb()),
                "body": notice_body(event, account.email, &at, tokens_deleted > 0),
                "cta_label": "Reset your password",
                "cta_url": crate::routes::password_resets::show_forgot(),
            }),
        )
        .await?;

    Ok(PasswordReplaced {
        sessions_revoked,
        tokens_deleted,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_length_and_confirmation() {
        let mut v = Validate::new();
        validate_new_password(&mut v, "short", "short");
        assert_eq!(
            v.errors().get("new_password").map(Vec::as_slice),
            Some(&[PASSWORD_LENGTH_HINT.to_string()][..])
        );

        let mut v = Validate::new();
        validate_new_password(&mut v, "long-enough-1", "long-enough-2");
        assert!(v.errors().contains_key("confirm_password"));
        assert!(!v.errors().contains_key("new_password"));

        let mut v = Validate::new();
        validate_new_password(&mut v, &"x".repeat(MAX_PASSWORD_CHARS + 1), "");
        assert!(v.errors().contains_key("new_password"));

        let mut v = Validate::new();
        validate_new_password(&mut v, "long-enough-1", "long-enough-1");
        assert!(v.is_empty());
    }

    #[test]
    fn notice_tells_the_reader_what_to_do_if_they_did_not_make_the_change() {
        let changed = notice_body(PasswordEvent::Changed, "a@example.test", "now", false);
        assert!(changed.contains("was changed on now."));
        assert!(changed.contains("reset your password"));
        assert!(!changed.contains("deleted your personal access tokens"));

        let reset = notice_body(PasswordEvent::Reset, "a@example.test", "now", true);
        assert!(reset.contains("was reset on now."));
        assert!(reset.contains("Secure your email account"));
        assert!(reset.contains("deleted your personal access tokens"));
    }
}
