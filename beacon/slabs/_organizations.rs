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
/// Three active personal access tokens per user.
pub const MAX_PERSONAL_ACCESS_TOKENS: i64 = 3;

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
}

#[derive(Debug)]
pub struct BoundSession {
    pub organization_id: String,
    pub role: String,
    pub session_cookie: Cookie<'static>,
    pub org_cookie: Cookie<'static>,
}

#[derive(Debug, sqlx::FromRow)]
pub struct Invitation {
    pub id: String,
    pub organization_id: String,
    pub organization_name: String,
    pub email: String,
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
    fallback_role: &str,
) -> SlabResult<CurrentOrganization> {
    let memberships = list_memberships(ctx.db.reader(), user_id).await?;
    if memberships.is_empty() {
        return Err(SlabError::forbidden(
            "You do not belong to an organization.",
        ));
    }
    let cookie_org = ctx.auth.verify_cookie(jar, ORG_COOKIE);
    let (id, role) = resolve_org_role(&memberships, None, cookie_org.as_deref(), fallback_role);
    let name = match membership_name(&memberships, &id) {
        Some(name) => name,
        None => default_org_name(ctx).await?,
    };
    Ok(CurrentOrganization {
        id,
        name,
        role,
        memberships,
    })
}

pub async fn bind_session_in_tx(
    ctx: &AppCtx,
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    jar: &CookieJar,
    user_id: &str,
    fallback_role: &str,
    preferred_org: Option<&str>,
) -> SlabResult<BoundSession> {
    let memberships = list_memberships(&mut **tx, user_id).await?;
    let cookie_org = ctx.auth.verify_cookie(jar, ORG_COOKIE);
    let (organization_id, role) = resolve_org_role(
        &memberships,
        preferred_org,
        cookie_org.as_deref(),
        fallback_role,
    );
    let (_session, session_cookie) = ctx
        .auth
        .rotate_session_in_tx(tx, jar, user_id, &role, SESSION_TTL_DAYS)
        .await?;
    let org_cookie = ctx
        .auth
        .sign_cookie(ORG_COOKIE, &organization_id, COOKIE_TTL)?;
    Ok(BoundSession {
        organization_id,
        role,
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
        "SELECT i.id, i.organization_id, o.name AS organization_name, i.email, i.accepted_at \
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
    }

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
    let base = public_base_url(ctx, headers);
    if base.is_empty() {
        path
    } else {
        format!("{base}{path}")
    }
}

pub fn organization_switcher(org: &CurrentOrganization) -> Markup {
    if org.memberships.len() < 2 {
        return maud! { span {} };
    }
    maud! {
        form method="post" action=(crate::routes::organizations::switch_organization()) class="flex flex-wrap items-center gap-2" {
            label for="organization-switch" class="label" { "Organization" }
            select id="organization-switch" name="organization_id" class="select" {
                @for membership in &org.memberships {
                    option
                        value=(membership.organization_id)
                        selected[membership.organization_id == org.id]
                    {
                        (membership.name)
                    }
                }
            }
            button type="submit" class="btn-outline btn-sm" { "Switch" }
        }
    }
}

pub fn role_label(role: &str) -> &'static str {
    if role == "admin" {
        "Admin"
    } else {
        "Member"
    }
}

fn resolve_org_role(
    memberships: &[Membership],
    preferred_org: Option<&str>,
    cookie_org: Option<&str>,
    fallback_role: &str,
) -> (String, String) {
    if let Some(chosen) = choose_membership(memberships, preferred_org, cookie_org) {
        (chosen.organization_id.clone(), chosen.role.clone())
    } else {
        (
            DEFAULT_ORGANIZATION_ID.to_string(),
            fallback_org_role(fallback_role).to_string(),
        )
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

fn membership_name(memberships: &[Membership], org_id: &str) -> Option<String> {
    memberships
        .iter()
        .find(|membership| membership.organization_id == org_id)
        .map(|membership| membership.name.clone())
}

fn fallback_org_role(fallback_role: &str) -> &'static str {
    if fallback_role == "admin" {
        "admin"
    } else {
        "member"
    }
}

async fn default_org_name(ctx: &AppCtx) -> SlabResult<String> {
    let row: Option<(String,)> = sqlx::query_as("SELECT name FROM organizations WHERE id = ?")
        .bind(DEFAULT_ORGANIZATION_ID)
        .fetch_optional(ctx.db.reader())
        .await?;
    Ok(row
        .map(|(name,)| name)
        .unwrap_or_else(|| "Beacon Probes".to_string()))
}

fn public_base_url(ctx: &AppCtx, headers: &HeaderMap) -> String {
    if let Ok(raw) = std::env::var("BEACON_PUBLIC_URL") {
        let trimmed = raw.trim().trim_end_matches('/');
        if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
            return trimmed.to_string();
        }
    }
    if let Some(host) = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|host| {
            !host.is_empty() && !host.chars().any(|c| c.is_whitespace() || c.is_control())
        })
    {
        let proto = if ctx.config.cookie_secure
            || headers
                .get("x-forwarded-proto")
                .and_then(|value| value.to_str().ok())
                .is_some_and(|proto| proto.trim().eq_ignore_ascii_case("https"))
        {
            "https"
        } else {
            "http"
        };
        return format!("{proto}://{host}");
    }
    String::new()
}

#[cfg(test)]
mod tests {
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
}
