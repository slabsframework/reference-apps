use axum::http::{header, HeaderMap};
use axum_extra::extract::cookie::Cookie;
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;
use std::time::Duration;

pub const DEFAULT_ORGANIZATION_ID: &str = "org_beacon";
pub const ORG_COOKIE: &str = "beacon_org";
pub const MAX_MONITORS: i64 = 10;
/// Five people total, including the creator and invitations that are still open.
pub const MAX_PEOPLE: i64 = 5;
/// Five active personal access tokens per user, counted across every organization.
pub const MAX_PERSONAL_ACCESS_TOKENS: i64 = 5;

const SESSION_TTL_DAYS: i64 = 30;
const COOKIE_TTL: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const INVITE_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const INVITE_PURPOSE: &str = "org_invite";

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Membership {
    pub organization_id: String,
    pub name: String,
    pub role: String,
}

#[derive(Debug, Clone)]
pub struct CurrentOrganization {
    pub id: String,
    pub name: String,
    pub role: String,
    pub memberships: Vec<Membership>,
}

impl CurrentOrganization {
    /// Real admin membership. A session with no membership row is not an admin
    /// of a live organization, even when its fallback role is admin.
    pub fn can_administer(&self) -> bool {
        self.memberships
            .iter()
            .any(|membership| membership.organization_id == self.id && membership.role == "admin")
    }

    pub fn is_default(&self) -> bool {
        is_default_organization(&self.id)
    }
}

pub fn is_default_organization(org_id: &str) -> bool {
    org_id == DEFAULT_ORGANIZATION_ID
}

#[derive(Debug)]
pub struct BoundSession {
    pub organization_id: Option<String>,
    pub role: String,
    pub organization_count: usize,
    pub session_cookie: Cookie<'static>,
    pub org_cookie: Option<Cookie<'static>>,
}

pub fn default_organization_name(full_name: &str) -> String {
    let first_name = full_name.split_whitespace().next().unwrap_or("").trim();
    if first_name.is_empty() {
        "My Organization".to_string()
    } else {
        format!("{first_name}'s Organization")
    }
}

pub fn settings_id_for_org(org_id: &str) -> &str {
    if org_id == DEFAULT_ORGANIZATION_ID {
        "default"
    } else {
        org_id
    }
}

pub const EMAIL_VERIFICATION_PURPOSE: &str = "verify_email";

/// The 403 returned when an unverified account tries `action`, which finishes the sentence
/// "Verify your email address before ...".
#[must_use]
pub fn unverified_email_error(action: &str) -> SlabError {
    SlabError::forbidden(format!(
        "Verify your email address before {action}. Send a verification code on Organization or \
         Account and enter it there."
    ))
}

/// Load a user's email address and whether their address has been verified.
pub async fn load_user_email_verification(
    ctx: &AppCtx,
    user_id: &str,
) -> SlabResult<(String, bool)> {
    let row: Option<(String, Option<String>)> =
        sqlx::query_as("SELECT email, email_verified_at FROM users WHERE id = ?")
            .bind(user_id)
            .fetch_optional(ctx.db.reader())
            .await?;
    Ok(match row {
        Some((email, verified_at)) => (email, verified_at.is_some()),
        None => (String::new(), false),
    })
}

fn parse_accept_q(params: &str) -> f32 {
    for param in params.split(';') {
        let trimmed = param.trim();
        if let Some(value) = trimmed
            .strip_prefix("q=")
            .or_else(|| trimmed.strip_prefix("Q="))
        {
            return value
                .trim()
                .parse::<f32>()
                .ok()
                .filter(|parsed| parsed.is_finite())
                .map_or(0.0, |parsed| parsed.clamp(0.0, 1.0));
        }
    }
    1.0
}

/// Return `true` when the request is a browser HTML navigation whose `SlabError` JSON body would
/// otherwise be replaced with a generic static error page by `error_page_middleware`.
#[must_use]
pub fn prefers_html_page(headers: &HeaderMap) -> bool {
    let is_htmx = htmx::is_htmx(headers);
    let is_boosted = headers
        .get("hx-boosted")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("true"));
    if is_htmx && !is_boosted {
        return false;
    }
    let Some(accept) = headers
        .get(header::ACCEPT)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };

    let mut best_html: Option<(f32, usize)> = None;
    let mut best_json: Option<(f32, usize)> = None;

    for (idx, raw_range) in accept.split(',').enumerate() {
        let trimmed = raw_range.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (media, params) = trimmed.split_once(';').unwrap_or((trimmed, ""));
        let media = media.trim().to_ascii_lowercase();
        let quality = parse_accept_q(params);
        if (media == "text/html" || media == "application/xhtml+xml")
            && best_html.is_none_or(|(prev, _)| quality > prev)
        {
            best_html = Some((quality, idx));
        } else if (media == "application/json"
            || (media.starts_with("application/") && media.ends_with("+json")))
            && best_json.is_none_or(|(prev, _)| quality > prev)
        {
            best_json = Some((quality, idx));
        }
    }

    let Some((html_q, html_idx)) = best_html else {
        return false;
    };
    if html_q <= 0.0 {
        return false;
    }
    match best_json {
        None => true,
        Some((json_q, json_idx)) => {
            if json_q <= 0.0 {
                return true;
            }
            if (html_q - json_q).abs() < f32::EPSILON {
                html_idx < json_idx
            } else {
                html_q > json_q
            }
        }
    }
}

/// Extract a user-facing flash message from a client-level [`SlabError`].
#[must_use]
pub fn error_flash_message(err: &SlabError) -> String {
    match err {
        SlabError::Validation { message, .. }
        | SlabError::BadRequest(message)
        | SlabError::Unauthorized(message)
        | SlabError::Forbidden(message)
        | SlabError::NotFound(message)
        | SlabError::Conflict(message)
        | SlabError::PayloadTooLarge(message)
        | SlabError::UnsupportedMediaType(message)
        | SlabError::TooManyRequests { message, .. } => message.clone(),
        SlabError::ValidationErrors(fields) => fields
            .values()
            .flat_map(|messages| messages.iter())
            .next()
            .cloned()
            .unwrap_or_else(|| "Review the form and try again.".to_string()),
        _ => "That request could not be completed. Try again.".to_string(),
    }
}

/// Return 403 unless `user_id` has verified its email address.
pub async fn require_verified_email(ctx: &AppCtx, user_id: &str, action: &str) -> SlabResult<()> {
    let verified: Option<(Option<String>,)> =
        sqlx::query_as("SELECT email_verified_at FROM users WHERE id = ?")
            .bind(user_id)
            .fetch_optional(ctx.db.reader())
            .await?;
    if verified.and_then(|(at,)| at).is_none() {
        return Err(unverified_email_error(action));
    }
    Ok(())
}

/// Record that someone proved control of `user_id`'s email address with an emailed code.
/// Returns `true` when this is the account's first verification.
pub async fn mark_email_verified_in_tx(
    ctx: &AppCtx,
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    user_id: &str,
) -> SlabResult<bool> {
    let verified = sqlx::query(
        "UPDATE users SET email_verified_at = ? WHERE id = ? AND email_verified_at IS NULL",
    )
    .bind(ctx.clock.now_rfc3339())
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(verified.rows_affected() > 0)
}

/// Undo what someone else could have set up on an unverified account. Anyone can sign up with
/// an address they do not own, so when the owner first proves control of the inbox, this ends
/// every session and personal access token and deletes webhooks in organizations the account
/// created, which may send incident events to someone else. Callers also replace the password.
/// Returns the number of webhooks deleted.
pub async fn reclaim_account_in_tx(
    ctx: &AppCtx,
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    user_id: &str,
) -> SlabResult<u64> {
    ctx.auth.revoke_all_for_user_in_tx(tx, user_id).await?;
    let created_orgs: Vec<(String,)> =
        sqlx::query_as("SELECT id FROM organizations WHERE created_by = ? AND id != ?")
            .bind(user_id)
            .bind(DEFAULT_ORGANIZATION_ID)
            .fetch_all(&mut **tx)
            .await?;
    let mut removed_webhooks = 0;
    for (org_id,) in &created_orgs {
        removed_webhooks += ctx
            .webhooks
            .delete_for_scope_in_tx(tx, webhook_scope_for_org(org_id))
            .await?;
    }
    Ok(removed_webhooks)
}

pub fn webhook_scope_for_org(org_id: &str) -> &str {
    if org_id == DEFAULT_ORGANIZATION_ID {
        "global"
    } else {
        org_id
    }
}

pub const STATUS_SUMMARY_CACHE_KEY: &str = "status_summary";
pub const STATUS_REALTIME_TOPIC: &str = "status";

#[derive(Debug)]
pub enum ViewerScope {
    /// Unauthenticated visitor viewing the public default Probes organization.
    PublicDefault,
    /// Authenticated user (session cookie or Bearer token) with an active organization.
    Organization {
        session: Option<Session>,
        org: CurrentOrganization,
    },
    /// Authenticated user who does not belong to any organization.
    NoOrganization { session: Option<Session> },
}

impl ViewerScope {
    #[must_use]
    pub fn organization_id(&self) -> Option<&str> {
        match self {
            Self::PublicDefault => Some(DEFAULT_ORGANIZATION_ID),
            Self::Organization { org, .. } => Some(&org.id),
            Self::NoOrganization { .. } => None,
        }
    }

    #[must_use]
    pub fn session(&self) -> Option<&Session> {
        match self {
            Self::Organization { session, .. } | Self::NoOrganization { session } => {
                session.as_ref()
            }
            Self::PublicDefault => None,
        }
    }

    #[must_use]
    pub fn org(&self) -> Option<&CurrentOrganization> {
        match self {
            Self::Organization { org, .. } => Some(org),
            Self::PublicDefault | Self::NoOrganization { .. } => None,
        }
    }

    #[must_use]
    pub fn is_authenticated(&self) -> bool {
        !matches!(self, Self::PublicDefault)
    }
}

/// Resolve organization scope for routes accessible to both public visitors and
/// authenticated operators (session cookie or Bearer token).
///
/// Authenticated callers never fall back to the default Probes organization.
pub async fn resolve_viewer_scope(
    ctx: &AppCtx,
    jar: &CookieJar,
    headers: &HeaderMap,
) -> SlabResult<ViewerScope> {
    if headers.contains_key(header::AUTHORIZATION) {
        let principal = ctx.auth.require_auth(jar, headers).await?;
        if principal.auth_kind == "bearer" {
            // A Bearer token always acts in the organization it was created in.
            let org = load_principal_organization(ctx, jar, headers, &principal).await?;
            return Ok(ViewerScope::Organization { session: None, org });
        }
        let session = ctx.auth.optional_session(jar).await?;
        return match load_current_organization(ctx, jar, &principal.user_id, &principal.role).await
        {
            Ok(org) => Ok(ViewerScope::Organization { session, org }),
            Err(SlabError::Forbidden(_)) => Ok(ViewerScope::NoOrganization { session }),
            Err(err) => Err(err),
        };
    }

    let Some(session) = ctx.auth.optional_session(jar).await? else {
        return Ok(ViewerScope::PublicDefault);
    };

    match load_current_organization(ctx, jar, &session.user_id, &session.role).await {
        Ok(org) => Ok(ViewerScope::Organization {
            session: Some(session),
            org,
        }),
        Err(SlabError::Forbidden(_)) => Ok(ViewerScope::NoOrganization {
            session: Some(session),
        }),
        Err(err) => Err(err),
    }
}

pub struct DeletedOrganizationCleanup {
    pub organization_id: String,
    pub logo_blob_id: Option<String>,
}

/// Delete an organization's brand logo blob safely within its storage scope,
/// falling back only to legacy unscoped (`scope IS NULL`) blobs created before `v0.15.5`.
pub async fn delete_org_logo_blob(
    ctx: &AppCtx,
    organization_id: &str,
    blob_id: &str,
) -> SlabResult<bool> {
    if ctx.scoped(organization_id).storage.delete(blob_id).await? {
        return Ok(true);
    }
    ctx.storage.delete_scoped(blob_id, None).await
}

/// Delete an organization and every domain and framework record scoped to it
/// inside an active transaction, while preserving member user accounts.
pub async fn delete_organization_in_tx(
    ctx: &AppCtx,
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    organization_id: &str,
) -> SlabResult<DeletedOrganizationCleanup> {
    if is_default_organization(organization_id) {
        return Err(SlabError::forbidden(
            "You cannot delete the default Beacon Probes organization.",
        ));
    }

    // Capture monitor IDs first so inbound heartbeat idempotency keys are cleaned up too.
    let monitor_ids: Vec<(String,)> =
        sqlx::query_as("SELECT id FROM monitors WHERE organization_id = ?")
            .bind(organization_id)
            .fetch_all(&mut **tx)
            .await?;
    for (monitor_id,) in &monitor_ids {
        let scope = format!("heartbeat:{monitor_id}");
        sqlx::query("DELETE FROM slabs_idempotency_keys WHERE scope = ?")
            .bind(&scope)
            .execute(&mut **tx)
            .await?;
    }

    // Deleting monitors cascades check_results via foreign key.
    sqlx::query("DELETE FROM monitors WHERE organization_id = ?")
        .bind(organization_id)
        .execute(&mut **tx)
        .await?;

    // Deleting status_incidents cascades status_incidents_fts via trigger.
    sqlx::query("DELETE FROM status_incidents WHERE organization_id = ?")
        .bind(organization_id)
        .execute(&mut **tx)
        .await?;

    sqlx::query("DELETE FROM subscribers WHERE organization_id = ?")
        .bind(organization_id)
        .execute(&mut **tx)
        .await?;

    let settings_id = settings_id_for_org(organization_id);
    let logo_blob_id: Option<String> =
        sqlx::query_scalar("SELECT logo_blob_id FROM settings WHERE id = ?")
            .bind(settings_id)
            .fetch_optional(&mut **tx)
            .await?
            .flatten();
    sqlx::query("DELETE FROM settings WHERE id = ?")
        .bind(settings_id)
        .execute(&mut **tx)
        .await?;

    // Revoke every personal access token bound to this organization.
    ctx.auth
        .scoped(organization_id)
        .revoke_access_tokens_in_tx(tx)
        .await?;

    // Deleting webhooks cascades slabs_webhook_deliveries via foreign key.
    ctx.webhooks
        .delete_for_scope_in_tx(tx, webhook_scope_for_org(organization_id))
        .await?;

    // Deleting the organization cascades organization_members and organization_invitations,
    // while leaving all member user accounts intact.
    sqlx::query("DELETE FROM organizations WHERE id = ?")
        .bind(organization_id)
        .execute(&mut **tx)
        .await?;

    Ok(DeletedOrganizationCleanup {
        organization_id: organization_id.to_string(),
        logo_blob_id,
    })
}

/// Remove post-commit external assets (such as uploaded brand logo blobs) after
/// `delete_organization_in_tx` has committed.
pub async fn cleanup_deleted_organization_assets(
    ctx: &AppCtx,
    cleanup: &DeletedOrganizationCleanup,
) {
    if let Some(ref blob_id) = cleanup.logo_blob_id {
        if let Err(err) = delete_org_logo_blob(ctx, &cleanup.organization_id, blob_id).await {
            tracing::warn!(
                error = %err,
                organization_id = %cleanup.organization_id,
                blob_id = %blob_id,
                "failed to delete brand logo blob after organization deletion"
            );
        }
    }
    if let Err(err) = ctx
        .scoped(&cleanup.organization_id)
        .cache
        .clear_scope()
        .await
    {
        tracing::warn!(
            error = %err,
            organization_id = %cleanup.organization_id,
            "failed to clear scoped cache after organization deletion"
        );
    }
}

pub fn apply_bound_session(ctx: &AppCtx, jar: CookieJar, bound: BoundSession) -> CookieJar {
    let jar = jar.add(bound.session_cookie);
    match bound.org_cookie {
        Some(org_cookie) => jar.add(org_cookie),
        None => jar.add(clear_org_cookie(ctx)),
    }
}

#[derive(Debug, sqlx::FromRow)]
pub struct Invitation {
    pub id: String,
    pub organization_id: String,
    pub organization_name: String,
    pub organization_slug: String,
    pub email: String,
    pub role: String,
    pub invited_by: String,
    pub created_at: String,
    pub accepted_at: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct InvitationToken {
    invitation_id: String,
}

pub async fn list_memberships<'e, E>(executor: E, user_id: &str) -> SlabResult<Vec<Membership>>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    let rows = sqlx::query_as(
        "SELECT m.organization_id, o.name, m.role \
         FROM organization_members m \
         JOIN organizations o ON o.id = m.organization_id \
         WHERE m.user_id = ? \
         ORDER BY m.created_at ASC, m.organization_id ASC",
    )
    .bind(user_id)
    .fetch_all(executor)
    .await?;
    Ok(rows)
}

pub async fn load_current_organization(
    ctx: &AppCtx,
    jar: &CookieJar,
    user_id: &str,
    _fallback_role: &str,
) -> SlabResult<CurrentOrganization> {
    let memberships = list_memberships(ctx.db.reader(), user_id).await?;
    let cookie_org = ctx.auth.verify_cookie(jar, ORG_COOKIE);
    let Some(chosen) = choose_membership(&memberships, None, cookie_org.as_deref()) else {
        return Err(SlabError::forbidden(
            "You do not belong to an organization.",
        ));
    };
    let id = chosen.organization_id.clone();
    let name = chosen.name.clone();
    let role = chosen.role.clone();
    Ok(CurrentOrganization {
        id,
        name,
        role,
        memberships,
    })
}

/// Resolve the organization an authenticated request acts in.
///
/// Session requests use the organization cookie, like `load_current_organization`.
/// Bearer requests use the organization the token was created in and never fall
/// back to another membership. They fail once the owner leaves that organization.
pub async fn load_principal_organization(
    ctx: &AppCtx,
    jar: &CookieJar,
    _headers: &HeaderMap,
    principal: &Principal,
) -> SlabResult<CurrentOrganization> {
    if principal.auth_kind != "bearer" {
        return load_current_organization(ctx, jar, &principal.user_id, &principal.role).await;
    }

    let Some(organization_id) = principal.scope.as_deref() else {
        return Err(SlabError::forbidden(
            "This token is not linked to an organization. Create a new token in Account.",
        ));
    };
    let memberships = list_memberships(ctx.db.reader(), &principal.user_id).await?;
    let Some(chosen) = memberships
        .iter()
        .find(|membership| membership.organization_id == organization_id)
    else {
        return Err(SlabError::forbidden(
            "This token's organization is no longer available to you.",
        ));
    };
    let id = chosen.organization_id.clone();
    let name = chosen.name.clone();
    let role = chosen.role.clone();
    Ok(CurrentOrganization {
        id,
        name,
        role,
        memberships,
    })
}

pub async fn load_optional_organization(
    ctx: &AppCtx,
    jar: &CookieJar,
    session: Option<&Session>,
) -> Option<CurrentOrganization> {
    let ses = session?;
    load_current_organization(ctx, jar, &ses.user_id, &ses.role)
        .await
        .ok()
}

pub async fn has_created_organization<'e, E>(executor: E, user_id: &str) -> SlabResult<bool>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT o.id \
         FROM organizations o \
         JOIN organization_members m \
           ON m.organization_id = o.id AND m.user_id = o.created_by \
         WHERE o.created_by = ? AND o.created_by IS NOT NULL \
         LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(executor)
    .await?;
    Ok(row.is_some())
}

pub fn sign_org_cookie(ctx: &AppCtx, organization_id: &str) -> SlabResult<Cookie<'static>> {
    ctx.auth
        .sign_cookie(ORG_COOKIE, organization_id, COOKIE_TTL)
}

pub fn clear_org_cookie(ctx: &AppCtx) -> Cookie<'static> {
    ctx.auth.clear_cookie(ORG_COOKIE)
}

pub fn sanitize_switch_next(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if !trimmed.starts_with('/')
        || trimmed.starts_with("//")
        || trimmed
            .chars()
            .any(|c| c == '\\' || c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let path_only = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    if matches!(
        path_only,
        "/organizations" | "/organizations/switch" | "/login" | "/logout" | "/signup"
    ) || path_only.starts_with("/invitations/")
        || path_only.starts_with("/auth/")
    {
        return None;
    }
    // Monitor and incident detail pages are scoped to a single organization; fall back
    // to their list pages so switching organizations never lands on a 404.
    if path_only.starts_with("/monitors/") {
        return Some(crate::routes::monitors::list_monitors().to_string());
    }
    if path_only.starts_with("/incidents/") {
        return Some(crate::routes::incidents::list_incidents().to_string());
    }
    Some(trimmed.to_string())
}

pub async fn bind_session_in_tx(
    ctx: &AppCtx,
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    jar: &CookieJar,
    user_id: &str,
    _fallback_role: &str,
    preferred_org: Option<&str>,
) -> SlabResult<BoundSession> {
    let memberships = list_memberships(&mut **tx, user_id).await?;
    let cookie_org = ctx.auth.verify_cookie(jar, ORG_COOKIE);
    let (organization_id, role) =
        match choose_membership(&memberships, preferred_org, cookie_org.as_deref()) {
            Some(chosen) => (Some(chosen.organization_id.clone()), chosen.role.clone()),
            None => (None, "member".to_string()),
        };
    let (_session, session_cookie) = ctx
        .auth
        .rotate_session_in_tx(tx, jar, user_id, &role, SESSION_TTL_DAYS)
        .await?;
    let organization_count = memberships.len();
    let org_cookie = match organization_id.as_deref() {
        Some(org_id) => Some(sign_org_cookie(ctx, org_id)?),
        None => None,
    };
    Ok(BoundSession {
        organization_id,
        role,
        organization_count,
        session_cookie,
        org_cookie,
    })
}

pub fn sign_invitation(ctx: &AppCtx, invitation_id: &str) -> SlabResult<String> {
    ctx.auth.sign_token(
        INVITE_PURPOSE,
        &InvitationToken {
            invitation_id: invitation_id.to_string(),
        },
        INVITE_TTL,
    )
}

pub fn invitation_id_from_token(ctx: &AppCtx, token: &str) -> SlabResult<String> {
    let claims: InvitationToken = ctx.auth.verify_token(INVITE_PURPOSE, token)?;
    Ok(claims.invitation_id)
}

pub async fn load_invitation<'e, E>(
    executor: E,
    invitation_id: &str,
) -> SlabResult<Option<Invitation>>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    let row = sqlx::query_as(
        "SELECT i.id, i.organization_id, o.name AS organization_name, o.slug AS organization_slug, \
                i.email, i.role, i.invited_by, i.created_at, i.accepted_at \
         FROM organization_invitations i \
         JOIN organizations o ON o.id = i.organization_id \
         WHERE i.id = ?",
    )
    .bind(invitation_id)
    .fetch_optional(executor)
    .await?;
    Ok(row)
}

pub async fn accept_invitation_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    invitation_id: &str,
    user_id: &str,
    now: &str,
) -> SlabResult<String> {
    let invitation: Option<(String, String)> =
        sqlx::query_as("SELECT organization_id, role FROM organization_invitations WHERE id = ?")
            .bind(invitation_id)
            .fetch_optional(&mut **tx)
            .await?;
    let Some((org_id, role)) = invitation else {
        return Err(SlabError::bad_request(
            "This invitation is invalid or expired.",
        ));
    };

    let existing_member: Option<(i64,)> = sqlx::query_as(
        "SELECT 1 FROM organization_members WHERE organization_id = ? AND user_id = ?",
    )
    .bind(&org_id)
    .bind(user_id)
    .fetch_optional(&mut **tx)
    .await?;
    if existing_member.is_none() {
        let (people,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM organization_members WHERE organization_id = ?")
                .bind(&org_id)
                .fetch_one(&mut **tx)
                .await?;
        if people >= MAX_PEOPLE {
            return Err(SlabError::conflict(
                "This organization has reached its limit of 5 people, including its creator.",
            ));
        }
    }

    let updated = sqlx::query(
        "UPDATE organization_invitations \
         SET accepted_at = ? \
         WHERE id = ? AND accepted_at IS NULL",
    )
    .bind(now)
    .bind(invitation_id)
    .execute(&mut **tx)
    .await?;
    if updated.rows_affected() == 0 {
        let still_there: Option<(String,)> =
            sqlx::query_as("SELECT id FROM organization_invitations WHERE id = ?")
                .bind(invitation_id)
                .fetch_optional(&mut **tx)
                .await?;
        if still_there.is_none() {
            return Err(SlabError::bad_request(
                "This invitation is invalid or expired.",
            ));
        }
        if existing_member.is_none() {
            return Err(SlabError::conflict(
                "This invitation has already been used.",
            ));
        }
    }

    if existing_member.is_none() {
        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at) \
             VALUES (?, ?, ?, ?) \
             ON CONFLICT(organization_id, user_id) DO NOTHING",
        )
        .bind(&org_id)
        .bind(user_id)
        .bind(&role)
        .bind(now)
        .execute(&mut **tx)
        .await?;
    }

    Ok(org_id)
}

pub async fn unique_org_slug<'e, E>(executor: E, name: &str, org_id: &str) -> SlabResult<String>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    let base = slug::slugify(name);
    let taken: Option<(i64,)> = sqlx::query_as("SELECT 1 FROM organizations WHERE slug = ?")
        .bind(&base)
        .fetch_optional(executor)
        .await?;
    if taken.is_some() || base == "-" {
        let suffix: String = org_id.chars().rev().take(6).collect();
        Ok(format!("{base}-{suffix}"))
    } else {
        Ok(base)
    }
}

pub fn invitation_link(ctx: &AppCtx, headers: &HeaderMap, token: &str) -> String {
    let path = format!("/invitations/{token}");
    ctx.public_url(Some(headers), &path)
}

pub fn role_label(role: &str) -> &'static str {
    if role == "admin" {
        "Admin"
    } else {
        "Member"
    }
}

fn choose_membership<'a>(
    memberships: &'a [Membership],
    preferred_org: Option<&str>,
    cookie_org: Option<&str>,
) -> Option<&'a Membership> {
    if let Some(org_id) = preferred_org {
        if let Some(found) = memberships
            .iter()
            .find(|membership| membership.organization_id == org_id)
        {
            return Some(found);
        }
    }
    if let Some(org_id) = cookie_org {
        if let Some(found) = memberships
            .iter()
            .find(|membership| membership.organization_id == org_id)
        {
            return Some(found);
        }
    }
    memberships.first()
}

#[cfg(test)]
mod tests {
    #[test]
    fn default_organization_name_uses_first_name_pattern() {
        assert_eq!(
            super::default_organization_name("Jane Doe"),
            "Jane's Organization"
        );
        assert_eq!(
            super::default_organization_name("Alice"),
            "Alice's Organization"
        );
        assert_eq!(
            super::default_organization_name("  Carlos   Gomez  "),
            "Carlos's Organization"
        );
        assert_eq!(super::default_organization_name("   "), "My Organization");
    }

    #[tokio::test]
    async fn accepting_invitations_cannot_exceed_five_members() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query("INSERT INTO organizations (id, name, slug, created_at) VALUES ('org_limit', 'Limit', 'limit', ?)")
            .bind(&now).execute(app.ctx.db.writer()).await.unwrap();
        for n in 0..4 {
            let user_id = format!("limit_user_{n}");
            sqlx::query("INSERT INTO users (id, email, name, password_hash, role, created_at) VALUES (?, ?, 'Person', 'hash', 'member', ?)")
                .bind(&user_id).bind(format!("person{n}@example.com")).bind(&now)
                .execute(app.ctx.db.writer()).await.unwrap();
            sqlx::query("INSERT INTO organization_members (organization_id, user_id, role, created_at) VALUES ('org_limit', ?, 'admin', ?)")
                .bind(&user_id).bind(&now).execute(app.ctx.db.writer()).await.unwrap();
        }
        for (invitation_id, email) in [
            ("limit_fifth", "usr_member@example.test"),
            ("limit_sixth", "usr_1@example.test"),
        ] {
            sqlx::query("INSERT INTO organization_invitations (id, organization_id, email, invited_by, created_at) VALUES (?, 'org_limit', ?, 'limit_user_0', ?)")
                .bind(invitation_id).bind(email).bind(&now).execute(app.ctx.db.writer()).await.unwrap();
        }
        let mut tx = app.ctx.db.begin().await.unwrap();
        super::accept_invitation_in_tx(&mut tx, "limit_fifth", "usr_member", &now)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let mut tx = app.ctx.db.begin().await.unwrap();
        assert!(matches!(
            super::accept_invitation_in_tx(&mut tx, "limit_sixth", "usr_1", &now).await,
            Err(slabs::prelude::SlabError::Conflict(_))
        ));
        tx.rollback().await.unwrap();
        let (count,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM organization_members WHERE organization_id = 'org_limit'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(count, 5);
        let (accepted,): (Option<String>,) = sqlx::query_as(
            "SELECT accepted_at FROM organization_invitations WHERE id = 'limit_sixth'",
        )
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert!(accepted.is_none());
        let mut tx = app.ctx.db.begin().await.unwrap();
        super::accept_invitation_in_tx(&mut tx, "limit_fifth", "usr_member", &now)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    #[tokio::test]
    async fn removed_user_cannot_reuse_a_session_for_organization_access() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_admin", "admin").await;
        app.get_with_cookie("/organization", &cookie)
            .await
            .assert_ok();
        sqlx::query("DELETE FROM organization_members WHERE user_id = 'usr_admin'")
            .execute(app.ctx.db.writer())
            .await
            .unwrap();

        app.get_with_cookie("/organization", &cookie)
            .await
            .assert_forbidden();
        app.get_with_cookie("/monitors", &cookie)
            .await
            .assert_forbidden();
        app.post_form_with_cookie(
            "/monitors",
            &cookie,
            "name=API&url=https%3A%2F%2Fexample.com%2Fhealth",
        )
        .await
        .assert_forbidden();
        app.get_with_cookie("/dashboard", &cookie).await.assert_ok();
        app.get("/login").await.assert_ok();
    }

    #[tokio::test]
    async fn deleting_organization_row_triggers_domain_cascade_without_deleting_users() {
        let app = crate::test_app().await;
        let now = app.ctx.clock.now_rfc3339();
        let org_id = slabs::prelude::id::new("org");
        let mon_id = slabs::prelude::id::new("mon");
        let inc_id = slabs::prelude::id::new("inc");

        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at) VALUES (?, 'Trigger Org', 'trigger-org', ?)",
        )
        .bind(&org_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO organization_members (organization_id, user_id, role, created_at) VALUES (?, 'usr_member', 'admin', ?)",
        )
        .bind(&org_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO settings (id, site_name, tagline, updated_at) VALUES (?, 'Trigger Brand', 'Trigger tagline', ?)",
        )
        .bind(&org_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO monitors (id, organization_id, name, slug, url, position, status, enabled, created_by, created_at, updated_at) \
             VALUES (?, ?, 'Trigger API', 'trigger-api', 'https://example.com', 1.0, 'up', 1, 'usr_member', ?, ?)",
        )
        .bind(&mon_id)
        .bind(&org_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO check_results (id, monitor_id, status, status_code, latency_ms, checked_at) \
             VALUES ('chk_trig', ?, 'up', 200, 10, ?)",
        )
        .bind(&mon_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO status_incidents (id, organization_id, monitor_id, title, slug, severity, status, body_md, fingerprint, version, created_by, created_at, updated_at) \
             VALUES (?, ?, ?, 'Trigger Outage', 'trigger-outage', 'major', 'investigating', 'Details.', 'fp_trig', 1, 'usr_member', ?, ?)",
        )
        .bind(&inc_id)
        .bind(&org_id)
        .bind(&mon_id)
        .bind(&now)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO subscribers (id, organization_id, email, confirmed, created_at) \
             VALUES ('sub_trig', ?, 'trig@example.com', 1, ?)",
        )
        .bind(&org_id)
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();

        sqlx::query("DELETE FROM organizations WHERE id = ?")
            .bind(&org_id)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();

        let remaining_monitors: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM monitors WHERE organization_id = ?")
                .bind(&org_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        let remaining_checks: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM check_results WHERE monitor_id = ?")
                .bind(&mon_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        let remaining_incidents: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM status_incidents WHERE organization_id = ?")
                .bind(&org_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        let remaining_fts: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM status_incidents_fts WHERE incident_id = ?")
                .bind(&inc_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        let remaining_subscribers: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM subscribers WHERE organization_id = ?")
                .bind(&org_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        let remaining_settings: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM settings WHERE id = ?")
                .bind(&org_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        let remaining_users: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE id = 'usr_member'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();

        assert_eq!(remaining_monitors, 0);
        assert_eq!(remaining_checks, 0);
        assert_eq!(remaining_incidents, 0);
        assert_eq!(remaining_fts, 0);
        assert_eq!(remaining_subscribers, 0);
        assert_eq!(remaining_settings, 0);
        assert_eq!(remaining_users, 1);
    }

    #[tokio::test]
    async fn delete_organization_in_tx_refuses_default_organization() {
        let app = crate::test_app().await;
        let mut tx = app.ctx.db.begin().await.unwrap();
        assert!(matches!(
            super::delete_organization_in_tx(&app.ctx, &mut tx, super::DEFAULT_ORGANIZATION_ID)
                .await,
            Err(slabs::prelude::SlabError::Forbidden(_))
        ));
        tx.rollback().await.unwrap();

        let (exists,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM organizations WHERE id = 'org_beacon'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(exists, 1);
    }

    #[tokio::test]
    async fn default_organization_cannot_be_deleted_or_rekeyed_in_sqlite() {
        let app = crate::test_app().await;

        let delete_err = sqlx::query("DELETE FROM organizations WHERE id = 'org_beacon'")
            .execute(app.ctx.db.writer())
            .await
            .expect_err("SQLite trigger must block deleting org_beacon");
        assert!(delete_err
            .to_string()
            .contains("The default Beacon Probes organization cannot be deleted."));

        let update_id_err =
            sqlx::query("UPDATE organizations SET id = 'org_renamed' WHERE id = 'org_beacon'")
                .execute(app.ctx.db.writer())
                .await
                .expect_err("SQLite trigger must block changing org_beacon ID");
        assert!(update_id_err
            .to_string()
            .contains("The default Beacon Probes organization ID cannot be changed."));

        // Updating non-ID columns on org_beacon still works.
        sqlx::query("UPDATE organizations SET name = 'Beacon Probes Live' WHERE id = 'org_beacon'")
            .execute(app.ctx.db.writer())
            .await
            .unwrap();

        let (exists,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM organizations WHERE id = 'org_beacon'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(exists, 1);

        // Non-default organizations can still be deleted.
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query(
            "INSERT INTO organizations (id, name, slug, created_at) VALUES ('org_temp', 'Temp', 'temp', ?)",
        )
        .bind(&now)
        .execute(app.ctx.db.writer())
        .await
        .unwrap();
        sqlx::query("DELETE FROM organizations WHERE id = 'org_temp'")
            .execute(app.ctx.db.writer())
            .await
            .unwrap();
    }
}
