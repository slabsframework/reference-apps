use axum_extra::extract::CookieJar;
use slabs::prelude::*;
use time::{
    format_description::{well_known::Rfc3339, FormatItem},
    macros::format_description,
    Duration as TimeDuration, OffsetDateTime, UtcOffset,
};

const DISPLAY_TIMESTAMP_FORMAT: &[FormatItem<'static>] =
    format_description!("[month repr:short] [day padding:none], [year] · [hour]:[minute] UTC");

use crate::discovered_slabs::_organizations::CurrentOrganization;
use crate::discovered_slabs::_seo::{
    homepage_faq_items, homepage_spec_items, seo_head_tags, PageSeo, BEACON_REPO_URL,
};

const HEARTBEAT_SECRET_COOKIE_NAME: &str = "beacon_hb_secret";
pub const THEME_COOKIE_NAME: &str = "slabs_theme";
const THEME_COOKIE_TTL: std::time::Duration = std::time::Duration::from_secs(60 * 60 * 24 * 365);

pub fn resolve_theme(ctx: &AppCtx, jar: &CookieJar) -> Theme {
    ctx.auth
        .verify_cookie(jar, THEME_COOKIE_NAME)
        .map(|value| Theme::parse_theme(&value))
        .unwrap_or(ctx.config.default_theme)
}

pub fn set_theme_cookie(ctx: &AppCtx, jar: CookieJar, theme: Theme) -> SlabResult<CookieJar> {
    let cookie = ctx
        .auth
        .sign_cookie(THEME_COOKIE_NAME, theme.as_str(), THEME_COOKIE_TTL)?;
    Ok(jar.add(cookie))
}

/// Store a one-time encrypted heartbeat secret in a signed HttpOnly cookie scoped to `monitor_id`
/// so the detail page can show a persistent copyable callout instead of a 4.5s toast.
pub fn set_one_time_heartbeat_secret(
    ctx: &AppCtx,
    jar: CookieJar,
    monitor_id: &str,
    secret: &str,
) -> CookieJar {
    let payload = format!("{monitor_id}|{secret}");
    let Ok(encrypted) = ctx.auth.encrypt_str("hb_flash_v1", &payload) else {
        return jar;
    };
    let Ok(cookie) = ctx.auth.sign_cookie(
        HEARTBEAT_SECRET_COOKIE_NAME,
        &encrypted,
        std::time::Duration::from_secs(180),
    ) else {
        return jar;
    };
    jar.add(cookie)
}

/// Read and clear the one-time encrypted heartbeat secret cookie if it matches `monitor_id`.
pub fn take_one_time_heartbeat_secret(
    ctx: &AppCtx,
    jar: CookieJar,
    monitor_id: &str,
) -> (CookieJar, Option<String>) {
    let Some(raw) = ctx.auth.verify_cookie(&jar, HEARTBEAT_SECRET_COOKIE_NAME) else {
        return (jar, None);
    };

    let Ok(decrypted) = ctx.auth.decrypt_str("hb_flash_v1", &raw) else {
        return (
            jar.add(ctx.auth.clear_cookie(HEARTBEAT_SECRET_COOKIE_NAME)),
            None,
        );
    };

    let Some((stored_monitor_id, secret)) = decrypted.split_once('|') else {
        return (jar, None);
    };

    if stored_monitor_id != monitor_id {
        return (jar, None);
    }

    (
        jar.add(ctx.auth.clear_cookie(HEARTBEAT_SECRET_COOKIE_NAME)),
        Some(secret.to_string()),
    )
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Brand {
    pub site_name: String,
    pub tagline: String,
    pub logo_blob_id: Option<String>,
}

impl Brand {
    /// Hardcoded brand used on the homepage and app-level pages without an organization.
    #[must_use]
    pub fn app_default() -> Self {
        Self {
            site_name: "Beacon Probes".to_string(),
            tagline: "Live endpoint checks and incident updates.".to_string(),
            logo_blob_id: None,
        }
    }
}

impl Default for Brand {
    fn default() -> Self {
        Self::app_default()
    }
}

pub async fn load_brand(ctx: &AppCtx) -> Brand {
    match sqlx::query_as::<_, Brand>(
        "SELECT site_name, tagline, logo_blob_id FROM settings WHERE id = 'default'",
    )
    .fetch_optional(ctx.db.reader())
    .await
    {
        Ok(Some(brand)) => brand,
        _ => Brand::app_default(),
    }
}

pub async fn load_brand_for_org(
    ctx: &AppCtx,
    org: &crate::discovered_slabs::_organizations::CurrentOrganization,
) -> Brand {
    let settings_id = crate::discovered_slabs::_organizations::settings_id_for_org(&org.id);
    match sqlx::query_as::<_, Brand>(
        "SELECT site_name, tagline, logo_blob_id FROM settings WHERE id = ?",
    )
    .bind(settings_id)
    .fetch_optional(ctx.db.reader())
    .await
    {
        Ok(Some(brand)) => brand,
        _ => Brand {
            site_name: org.name.clone(),
            ..Brand::app_default()
        },
    }
}

pub async fn load_brand_for_viewer(
    ctx: &AppCtx,
    org: Option<&crate::discovered_slabs::_organizations::CurrentOrganization>,
) -> Brand {
    match org {
        Some(current_org) => load_brand_for_org(ctx, current_org).await,
        None => Brand::app_default(),
    }
}

pub fn status_badge(status: &str) -> Markup {
    let (label, pill_cls, dot_cls) = match status {
        "up" => (
            "Operational",
            "status-pill pill-up",
            "beacon-dot beacon-dot-up",
        ),
        "resolved" => (
            "Resolved",
            "status-pill pill-resolved",
            "beacon-dot beacon-dot-resolved",
        ),
        "degraded" => (
            "Degraded",
            "status-pill pill-degraded",
            "beacon-dot beacon-dot-degraded",
        ),
        "monitoring" => (
            "Monitoring",
            "status-pill pill-monitoring",
            "beacon-dot beacon-dot-monitoring",
        ),
        "identified" => (
            "Identified",
            "status-pill pill-identified",
            "beacon-dot beacon-dot-identified",
        ),
        "down" => (
            "Outage",
            "status-pill pill-down",
            "beacon-dot beacon-dot-down",
        ),
        "investigating" => (
            "Investigating",
            "status-pill pill-down",
            "beacon-dot beacon-dot-down",
        ),
        "critical" | "major" => (
            "Outage",
            "status-pill pill-down",
            "beacon-dot beacon-dot-down",
        ),
        _ => (
            "Pending",
            "status-pill pill-pending",
            "beacon-dot beacon-dot-pending",
        ),
    };
    maud! {
        span class=(pill_cls) {
            span class=(dot_cls) aria-hidden="true" {}
            span { (label) }
        }
    }
}

pub fn severity_badge(severity: &str) -> Markup {
    let (label, badge_cls) = match severity {
        "critical" => ("Critical", "severity-badge severity-critical"),
        "major" => ("Major", "severity-badge severity-major"),
        "minor" => ("Minor", "severity-badge severity-minor"),
        _ => (severity, "severity-badge severity-default"),
    };
    maud! {
        span class=(badge_cls) { (label) }
    }
}

/// Unified 24x24 Lucide-style stroke icons (`stroke-width="1.9"`).
#[must_use]
pub fn icon_check_circle(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            circle cx="12" cy="12" r="9.5" {}
            path d="m8.5 12.2 2.4 2.4 4.8-5" {}
        }
    }
}

#[must_use]
pub fn icon_info_circle(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            circle cx="12" cy="12" r="9.5" {}
            path d="M12 16v-4" {}
            path d="M12 8h.01" {}
        }
    }
}

#[must_use]
pub fn icon_alert_triangle(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3Z" {}
            path d="M12 9v4" {}
            path d="M12 17h.01" {}
        }
    }
}

#[must_use]
pub fn icon_x_circle(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            circle cx="12" cy="12" r="9.5" {}
            path d="m15 9-6 6" {}
            path d="m9 9 6 6" {}
        }
    }
}

#[must_use]
pub fn icon_close(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            path d="M18 6 6 18" {}
            path d="m6 6 12 12" {}
        }
    }
}

#[must_use]
pub fn icon_check(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            path d="M20 6 9 17l-5-5" {}
        }
    }
}

#[must_use]
pub fn icon_arrow_right(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            path d="M5 12h14" {}
            path d="m13 6 6 6-6 6" {}
        }
    }
}

#[must_use]
pub fn icon_grip_vertical(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            circle cx="9" cy="5" r="1" fill="currentColor" {}
            circle cx="9" cy="12" r="1" fill="currentColor" {}
            circle cx="9" cy="19" r="1" fill="currentColor" {}
            circle cx="15" cy="5" r="1" fill="currentColor" {}
            circle cx="15" cy="12" r="1" fill="currentColor" {}
            circle cx="15" cy="19" r="1" fill="currentColor" {}
        }
    }
}

#[must_use]
pub fn icon_chevron_down(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            path d="m6 9 6 6 6-6" {}
        }
    }
}

#[must_use]
pub fn icon_chevron_left(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            path d="m15 18-6-6 6-6" {}
        }
    }
}

#[must_use]
pub fn icon_chevron_right(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            path d="m9 18 6-6-6-6" {}
        }
    }
}

#[must_use]
pub fn icon_plus(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            path d="M5 12h14" {}
            path d="M12 5v14" {}
        }
    }
}

#[must_use]
pub fn icon_minus(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            path d="M5 12h14" {}
        }
    }
}

#[must_use]
pub fn icon_bug(class: &str) -> Markup {
    maud! {
        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class=(class) aria-hidden="true" {
            path d="m8 2 1.88 1.88" {}
            path d="M14.12 3.88 16 2" {}
            path d="M9 7.13v-1a3.003 3.003 0 1 1 6 0v1" {}
            path d="M12 20c-3.3 0-6-2.7-6-6v-3a4 4 0 0 1 4-4h4a4 4 0 0 1 4 4v3c0 3.3-2.7 6-6 6" {}
            path d="M12 20v-9" {}
            path d="M6.53 9C4.6 8.8 3 7.1 3 5" {}
            path d="M6 13H2" {}
            path d="M3 21c0-2.1 1.7-3.9 3.8-4" {}
            path d="M20.97 5c0 2.1-1.6 3.8-3.5 4" {}
            path d="M22 13h-4" {}
            path d="M17.2 17c2.1.1 3.8 1.9 3.8 4" {}
        }
    }
}

pub fn format_timestamp(raw: &str) -> Markup {
    let display = OffsetDateTime::parse(raw, &Rfc3339)
        .ok()
        .and_then(|dt| {
            dt.to_offset(UtcOffset::UTC)
                .format(DISPLAY_TIMESTAMP_FORMAT)
                .ok()
        })
        .unwrap_or_else(|| raw.to_string());
    maud! {
        time datetime=(raw) title=(raw) class="font-mono" { (display) }
    }
}

#[derive(Clone, Copy)]
pub struct ShellNav<'a> {
    pub session: Option<&'a Session>,
    pub org: Option<&'a CurrentOrganization>,
    pub current_path: &'a str,
    /// Header nav section to highlight (`"Dashboard"`, `"Incidents"`, ...); empty for none.
    pub active_section: &'a str,
}

impl<'a> ShellNav<'a> {
    #[must_use]
    pub fn new(
        session: Option<&'a Session>,
        org: Option<&'a CurrentOrganization>,
        current_path: &'a str,
    ) -> Self {
        Self {
            session,
            org,
            current_path,
            active_section: "",
        }
    }

    /// Highlight `section` in the header navigation.
    #[must_use]
    pub const fn section(mut self, section: &'a str) -> Self {
        self.active_section = section;
        self
    }
}

pub fn org_initial(name: &str) -> String {
    name.trim()
        .chars()
        .next()
        .map(|ch| ch.to_uppercase().to_string())
        .unwrap_or_else(|| "B".to_string())
}

pub fn shell_themed(
    ctx: &AppCtx,
    brand: &Brand,
    nav: &ShellNav<'_>,
    theme: Theme,
    title: &str,
    flash: Option<&Flash>,
    body: Markup,
) -> Markup {
    let page_title = if title.is_empty() {
        brand.site_name.clone()
    } else {
        format!("{title} · {}", brand.site_name)
    };
    let seo = PageSeo::private_default(page_title, brand.tagline.clone(), brand.site_name.clone());
    shell_themed_with_seo(ctx, brand, &nav.section(title), theme, &seo, flash, body)
}

pub fn shell_themed_with_seo(
    ctx: &AppCtx,
    brand: &Brand,
    nav: &ShellNav<'_>,
    theme: Theme,
    seo: &PageSeo,
    flash: Option<&Flash>,
    body: Markup,
) -> Markup {
    let session = nav.session;
    let org = nav.org;
    let current_path = nav.current_path;
    let title = nav.active_section;
    let page_title = seo.full_title.clone();

    let nav_pill = |active: bool| -> &'static str {
        if active {
            "bc-nav-link bc-nav-link-active"
        } else {
            "bc-nav-link"
        }
    };

    let (theme_pref, next_theme, theme_label) = match theme {
        Theme::Light => ("light", "dark", "Switch theme to dark"),
        Theme::Dark => ("dark", "system", "Switch theme to system"),
        Theme::System => ("system", "light", "Switch theme to light"),
    };

    let brand_href = if session.is_some() && org.is_some() {
        crate::routes::status::show_status()
    } else {
        crate::routes::status::show_home()
    };

    let page = html::Page::new(
        page_title,
        maud! {
            a href="#main-content" class="skip-link" { "Skip to content" }
            div class="min-h-screen flex flex-col beacon-canvas" {
                header class="bc-header" {
                    div class="mx-auto w-full max-w-4xl px-4 sm:px-6 min-h-14 py-2 flex flex-wrap items-center justify-between gap-x-3 gap-y-2" {
                        a href=(brand_href) class="flex items-center gap-2.5 font-semibold tracking-tight text-foreground shrink-0" {
                            @if let Some(ref blob_id) = brand.logo_blob_id {
                                img src=(crate::routes::status::serve_logo(blob_id)) alt=(brand.site_name) width="32" height="32" class="h-8 w-8 rounded-lg object-cover border border-border";
                            } @else {
                                span class="bc-brand-mark" aria-hidden="true" {
                                    svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" {
                                        circle cx="12" cy="12" r="2.5" fill="currentColor" stroke="none" {}
                                        path d="M16.24 7.76a6 6 0 0 1 0 8.49" {}
                                        path d="M7.76 16.24a6 6 0 0 1 0-8.49" {}
                                        path d="M19.07 4.93a10 10 0 0 1 0 14.14" opacity="0.55" {}
                                        path d="M4.93 19.07a10 10 0 0 1 0-14.14" opacity="0.55" {}
                                    }
                                }
                            }
                            span class="text-[0.95rem] font-semibold tracking-[-0.02em]" translate="no" { (brand.site_name) }
                        }

                        nav aria-label="Primary" class="flex flex-wrap items-center gap-1 text-sm" {
                            a
                                href=(crate::routes::status::show_status())
                                class=(nav_pill(title == "Dashboard"))
                                aria-current=[if title == "Dashboard" { Some("page") } else { None }]
                            { "Dashboard" }
                            a
                                href=(crate::routes::incidents::list_incidents())
                                class=(nav_pill(title == "Incidents"))
                                aria-current=[if title == "Incidents" { Some("page") } else { None }]
                            { "Incidents" }
                            @if session.is_some() {
                                @if org.is_some() {
                                    a
                                        href=(crate::routes::monitors::list_monitors())
                                        class=(nav_pill(title == "Monitors"))
                                        aria-current=[if title == "Monitors" { Some("page") } else { None }]
                                    { "Monitors" }
                                    a
                                        href=(crate::routes::organizations::show_organization())
                                        class=(nav_pill(title == "Organization" || title == "Organization members" || title == "Delete organization"))
                                        aria-current=[if title == "Organization" || title == "Organization members" || title == "Delete organization" { Some("page") } else { None }]
                                    { "Organization" }
                                    a
                                        href=(crate::routes::docs::show_docs())
                                        class=(nav_pill(title == "Docs"))
                                        aria-current=[if title == "Docs" { Some("page") } else { None }]
                                    { "Docs" }
                                } @else {
                                    a
                                        href=(crate::routes::organizations::list_organizations())
                                        class=(nav_pill(title == "Organizations"))
                                        aria-current=[if title == "Organizations" { Some("page") } else { None }]
                                    { "Organizations" }
                                }
                            }

                            span class="bc-nav-sep hidden sm:inline-block" aria-hidden="true" {}

                            form method="post" action=(crate::routes::status::set_prefs()) class="inline-flex" aria-label="Theme preference" {
                                button
                                    id="theme-toggle"
                                    type="submit"
                                    name="theme"
                                    value=(next_theme)
                                    class="theme-toggle"
                                    data-theme-pref=(theme_pref)
                                    aria-label=(theme_label)
                                    title=(theme_label)
                                {
                                    svg class="icon-system" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" {
                                        rect x="2" y="3" width="20" height="14" rx="2.5" {}
                                        line x1="2.5" y1="13.5" x2="21.5" y2="13.5" {}
                                        path d="M9.5 17L8 21h8l-1.5-4" {}
                                    }
                                    svg class="icon-sun" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" {
                                        circle cx="12" cy="12" r="4" {}
                                        path d="M12 2v2" {}
                                        path d="M12 20v2" {}
                                        path d="m4.93 4.93 1.41 1.41" {}
                                        path d="m17.66 17.66 1.41 1.41" {}
                                        path d="M2 12h2" {}
                                        path d="M20 12h2" {}
                                        path d="m6.34 17.66-1.41 1.41" {}
                                        path d="m19.07 4.93-1.41 1.41" {}
                                    }
                                    svg class="icon-moon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" {
                                        path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z" {}
                                    }
                                }
                            }

                            @if let Some(ses) = session {
                                details class="bc-account-menu ml-1" data-account-menu="" {
                                    summary
                                        class="btn-outline btn-sm bc-account-trigger"
                                        aria-label="Account and organization menu"
                                        data-account-menu-trigger=""
                                    {
                                        span class="bc-account-trigger-label" { "Account" }
                                        (icon_chevron_down("h-3.5 w-3.5 bc-account-chevron"))
                                    }
                                    div class="bc-account-popover" data-account-menu-panel="" {
                                        @if let Some(current_org) = org {
                                            @if current_org.memberships.len() > 1 {
                                                div class="bc-account-section" {
                                                    a
                                                        href=(crate::routes::organizations::list_organizations())
                                                        class="bc-account-menu-heading-link"
                                                    {
                                                        span { "Switch organization" }
                                                        (icon_chevron_right("h-3.5 w-3.5 shrink-0"))
                                                    }
                                                    div class="bc-account-org-list" {
                                                        @for membership in &current_org.memberships {
                                                            @let is_current = membership.organization_id == current_org.id;
                                                            form
                                                                method="post"
                                                                action=(crate::routes::organizations::switch_organization())
                                                                class="bc-account-form"
                                                            {
                                                                input type="hidden" name="organization_id" value=(membership.organization_id);
                                                                input type="hidden" name="next" value=(current_path);
                                                                button
                                                                    type="submit"
                                                                    class=(if is_current { "bc-account-menu-item bc-account-menu-item-active" } else { "bc-account-menu-item" })
                                                                    aria-current=[is_current.then_some("true")]
                                                                {
                                                                    span class="bc-account-org-badge" aria-hidden="true" {
                                                                        (org_initial(&membership.name))
                                                                    }
                                                                    span class="bc-account-org-name" { (membership.name) }
                                                                    @if is_current {
                                                                        (icon_check("h-3.5 w-3.5 shrink-0 text-emerald-600 dark:text-emerald-400"))
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                                div class="bc-account-menu-sep" role="separator" {}
                                            }
                                        } @else {
                                            div class="bc-account-section" {
                                                a
                                                    href=(crate::routes::organizations::list_organizations())
                                                    class="bc-account-menu-item"
                                                {
                                                    span class="bc-account-org-name" { "Organizations" }
                                                    (icon_chevron_right("h-3.5 w-3.5 shrink-0 text-muted-foreground"))
                                                }
                                            }
                                            div class="bc-account-menu-sep" role="separator" {}
                                        }
                                        @let on_account_page = matches!(title, "Account" | "Settings" | "Change password" | "Delete account");
                                        a
                                            href=(crate::routes::settings::show_settings())
                                            class=(if on_account_page { "bc-account-menu-item bc-account-menu-item-active" } else { "bc-account-menu-item" })
                                            aria-current=[on_account_page.then_some("page")]
                                        { "Account" }
                                        form method="post" action=(crate::routes::auth::logout()) class="bc-account-form" {
                                            input type="hidden" name="csrf_token" value=(html::action_token(&ctx.auth, &ses.id, &axum::http::Method::POST, crate::routes::auth::logout()));
                                            button type="submit" class="bc-account-menu-item bc-account-menu-logout" {
                                                "Log out"
                                            }
                                        }
                                    }
                                }
                            } @else {
                                a href=(crate::routes::auth::show_login()) class="btn-outline btn-sm ml-1" { "Sign in" }
                            }
                        }
                    }
                }

                main id="main-content" tabindex="-1" class="flex-1 mx-auto w-full max-w-4xl px-4 sm:px-6 py-8 sm:py-10 space-y-7" {
                    (body)
                }

                (flash_toast(flash))

                @if session.is_some() {
                    (bug_report_widget("slabs/_layout.rs"))
                }

                footer class="bc-footer" {
                    div class="mx-auto w-full max-w-4xl px-4 sm:px-6 py-5 flex flex-wrap items-center justify-between gap-x-4 gap-y-2 text-xs text-muted-foreground" {
                        div class="flex items-center gap-2" {
                            span class="beacon-dot beacon-dot-up" aria-hidden="true" {}
                            span { (brand.site_name) " · " (brand.tagline) }
                        }
                        nav aria-label="Footer" class="bc-footer-nav" {
                            @if session.is_none() {
                                a href=(crate::routes::status::show_home()) class="hover:text-foreground transition-colors" { "Home" }
                            }
                            a href=(crate::routes::status::show_status()) class="hover:text-foreground transition-colors" { "Dashboard" }
                            a href=(crate::routes::incidents::list_incidents()) class="hover:text-foreground transition-colors" { "Incidents" }
                            a
                                href=(BEACON_REPO_URL)
                                target="_blank"
                                rel="noopener noreferrer"
                                class="hover:text-foreground transition-colors"
                            { "GitHub" }
                        }
                    }
                }
            }
        },
    )
    .theme(theme)
    .description(seo.description.clone())
    // Beacon Probes does not use `morph` swaps; idiomorph-ext's `isInlineSwap` treats
    // non-morph OOB swap styles (`beforeend`, `afterbegin`) as inline swaps,
    // which causes HTMX to insert wrapper `<tbody>` elements instead of their
    // `<tr>` children.
    .with_idiomorph(false)
    .stylesheets(ctx.assets.stylesheet_urls_slice())
    .scripts(ctx.assets.behavior_urls_slice())
    .robots(seo.robots)
    .icon(crate::routes::pwa::favicon())
    .icon(ctx.assets.url("icon.svg"))
    .apple_touch_icon(ctx.assets.url("apple-touch-icon.png"))
    .head(seo_head_tags(seo));
    // Only indexable pages carry a canonical link; see `PageSeo::canonical_url`.
    let page = match &seo.canonical_url {
        Some(canonical) => page.canonical(canonical.clone()),
        None => page,
    };
    page.render()
}

/// Render a floating, dismissible, auto-hiding toast for one-shot [`Flash`] messages.
pub fn flash_toast(flash: Option<&Flash>) -> Markup {
    let Some(flash) = flash else {
        return maud! {};
    };

    let (kind_str, role, live, dismiss_ms, accent_cls) = match flash.kind {
        FlashKind::Success => (
            "success",
            "status",
            "polite",
            "4500",
            "flash-toast flash-toast-success",
        ),
        FlashKind::Info => (
            "info",
            "status",
            "polite",
            "4500",
            "flash-toast flash-toast-info",
        ),
        FlashKind::Warning => (
            "warning",
            "status",
            "polite",
            "6000",
            "flash-toast flash-toast-warning",
        ),
        FlashKind::Error => (
            "error",
            "alert",
            "assertive",
            "6500",
            "flash-toast flash-toast-error",
        ),
    };

    maud! {
        div class="flash-toaster" data-flash-toaster="" {
            div
                class=(accent_cls)
                role=(role)
                aria-live=(live)
                aria-atomic="true"
                data-flash-toast=""
                data-flash-kind=(kind_str)
                data-dismiss-ms=(dismiss_ms)
            {
                span class="flash-toast-icon" aria-hidden="true" {
                    @match flash.kind {
                        FlashKind::Success => { (icon_check_circle("h-4 w-4")) }
                        FlashKind::Info => { (icon_info_circle("h-4 w-4")) }
                        FlashKind::Warning => { (icon_alert_triangle("h-4 w-4")) }
                        FlashKind::Error => { (icon_x_circle("h-4 w-4")) }
                    }
                }
                p class="flash-toast-message" { (flash.message) }
                button
                    type="button"
                    class="flash-toast-close"
                    aria-label="Dismiss notification"
                    data-toast-close=""
                {
                    (icon_close("h-3.5 w-3.5"))
                }
                span class="flash-toast-progress" aria-hidden="true" {}
            }
        }
    }
}

/// Minimal probe seed row rendered in the Live Probe Stream terminal on first paint.
pub struct SeedProbe<'a> {
    pub name: &'a str,
    pub status: &'a str,
    pub status_code: Option<i64>,
    pub latency_ms: Option<i64>,
    pub checked_at: &'a str,
}

fn format_clock_time(iso: &str) -> String {
    if let Some((_date, rest)) = iso.split_once('T') {
        let hhmmss: String = rest.chars().take(8).collect();
        if hhmmss.len() == 8 {
            return hhmmss;
        }
    }
    "--:--:--".to_string()
}

/// Render the Live Probe Stream terminal shown to logged-out visitors, seeded with the latest checks and an animated waiting row.
#[must_use]
pub fn render_probe_terminal(seeded: &[SeedProbe<'_>]) -> Markup {
    maud! {
        section
            id="probe-terminal"
            class="probe-terminal"
            data-probe-terminal=""
            data-sse-url=(crate::routes::realtime::status_sse())
            aria-label="Live probe stream"
        {
            div class="probe-terminal-header" {
                div class="probe-terminal-title" {
                    span class="probe-window-dots" aria-hidden="true" {
                        span class="probe-window-dot probe-window-dot-red" {}
                        span class="probe-window-dot probe-window-dot-amber" {}
                        span class="probe-window-dot probe-window-dot-green" {}
                    }
                    span class="probe-terminal-cmd" {
                        strong { "Live probe stream" }
                        span class="probe-terminal-subcmd" {
                            "  ·  tail -f "
                            (crate::routes::realtime::status_sse())
                        }
                    }
                }
                div class="probe-terminal-controls" {
                    span class="probe-conn" data-terminal-conn="" data-state="connected" {
                        span class="probe-conn-dot" aria-hidden="true" {}
                        span data-terminal-conn-label="" { "Connected" }
                    }
                    button
                        type="button"
                        class="probe-ctrl-btn"
                        data-terminal-pause=""
                        aria-pressed="false"
                    {
                        "Pause"
                    }
                    button
                        type="button"
                        class="probe-ctrl-btn"
                        data-terminal-clear=""
                    {
                        "Clear"
                    }
                }
            }

            div
                class="probe-terminal-body"
                data-terminal-body=""
                role="log"
                aria-live="polite"
                aria-relevant="additions"
                aria-label="Live probe results"
            {
                @for probe in seeded {
                    @let tone = match probe.status {
                        "up" => "up",
                        "degraded" => "degraded",
                        "down" => "down",
                        _ => "pending",
                    };
                    @let label = match probe.status {
                        "up" => "UP",
                        "degraded" => "DEGRADED",
                        "down" => "DOWN",
                        _ => "PENDING",
                    };
                    @let code_cls = match probe.status_code {
                        Some(200..=299) => "probe-code probe-code-ok",
                        Some(300..=499) => "probe-code probe-code-warn",
                        Some(_) => "probe-code probe-code-err",
                        None => "probe-code probe-code-muted",
                    };
                    @let lat_cls = match probe.latency_ms {
                        Some(ms) if ms >= 800 => "probe-latency probe-latency-slow",
                        Some(ms) if ms >= 300 => "probe-latency probe-latency-warn",
                        _ => "probe-latency probe-latency-fast",
                    };
                    div class=(format!("probe-line probe-line-{tone}")) {
                        time class="probe-ts" datetime=(probe.checked_at) title=(probe.checked_at) {
                            (format_clock_time(probe.checked_at))
                        }
                        span class="probe-tag probe-tag-probe" { "PROBE" }
                        span class="probe-name" { (probe.name) }
                        span class=(code_cls) {
                            @if let Some(code) = probe.status_code {
                                "HTTP " (code)
                            } @else {
                                "PENDING"
                            }
                        }
                        span class=(lat_cls) {
                            @if let Some(ms) = probe.latency_ms {
                                (ms) " ms"
                            } @else {
                                "N/A"
                            }
                        }
                        span class=(format!("probe-status probe-status-{tone}")) { (label) }
                    }
                }
            }

            div class="probe-waiting" data-terminal-waiting="" {
                div class="probe-waiting-left" {
                    span class="probe-radar" aria-hidden="true" {
                        span class="probe-radar-ring" {}
                        span class="probe-radar-pulse" {}
                    }
                    span {
                        span data-waiting-text="" { "Listening for next probe" }
                        span class="probe-cursor" aria-hidden="true" {}
                    }
                }
                span class="probe-waiting-meta" data-waiting-elapsed="" { "0s" }
            }
        }
    }
}

/// Render the landing-page hero anchored with real live telemetry.
#[must_use]
pub fn render_marketing_hero(
    overall_status: &str,
    overall_label: &str,
    up_count: usize,
    total_count: usize,
    avg_latency: Option<i64>,
    is_authenticated: bool,
) -> Markup {
    let pill_cls = match overall_status {
        "major_outage" => "status-pill pill-down",
        "degraded" => "status-pill pill-degraded",
        _ => "status-pill pill-up",
    };
    let dot_cls = match overall_status {
        "major_outage" => "beacon-dot beacon-dot-down",
        "degraded" => "beacon-dot beacon-dot-degraded",
        _ => "beacon-dot beacon-dot-up",
    };

    maud! {
        section class="bc-mkt-hero" data-overall-status=(overall_status) {
            div class="bc-mkt-hero-inner" {
                a href=(crate::routes::status::show_status()) class=(pill_cls) {
                    span class=(dot_cls) aria-hidden="true" {}
                    span { (overall_label) }
                    @if total_count > 0 {
                        span class="opacity-60" aria-hidden="true" { "·" }
                        span class="font-mono" { (up_count) "/" (total_count) " healthy" }
                    }
                    @if let Some(ms) = avg_latency {
                        span class="opacity-60" aria-hidden="true" { "·" }
                        span class="font-mono" { (ms) " ms" }
                    }
                }

                h1 class="bc-mkt-headline" {
                    "Uptime monitoring"
                    br;
                    span class="bc-mkt-headline-muted" { "on a live status page" }
                }

                p class="bc-mkt-subhead" {
                    "Beacon Probes is an open-source uptime monitor and public status page. It checks your HTTP endpoints every 60 seconds, opens incidents after two consecutive failures, and sends email or signed webhook alerts. Use this hosted instance now, or "
                    a
                        href=(BEACON_REPO_URL)
                        target="_blank"
                        rel="noopener noreferrer"
                        class="font-medium text-foreground underline underline-offset-4 hover:opacity-80 transition-opacity"
                    {
                        "self-host your own copy"
                    }
                    "."
                }

                div class="bc-mkt-actions" {
                    @if !is_authenticated {
                        a href=(format!("{}#create-account", crate::routes::auth::show_login())) class="btn btn-lg" {
                            "Create an account"
                            (icon_arrow_right("h-4 w-4"))
                        }
                        a href=(crate::routes::status::show_status()) class="btn-outline btn-lg" {
                            "View the dashboard"
                        }
                    } @else {
                        a href=(crate::routes::status::show_status()) class="btn btn-lg" {
                            "Open dashboard"
                            (icon_arrow_right("h-4 w-4"))
                        }
                    }
                }
            }
        }
    }
}

/// Render the product feature, specification, and FAQ sections shown on the landing page.
#[must_use]
pub fn render_marketing_bento() -> Markup {
    maud! {
        section id="monitoring" class="space-y-3" aria-labelledby="heading-monitoring" {
            div class="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1" {
                h2 id="heading-monitoring" class="text-base font-semibold tracking-[-0.015em]" { "How Beacon Probes monitors endpoints" }
                span class="text-xs text-muted-foreground" {
                    "Hosted here, or "
                    a
                        href=(BEACON_REPO_URL)
                        target="_blank"
                        rel="noopener noreferrer"
                        class="underline underline-offset-4 hover:text-foreground transition-colors"
                    {
                        "self-hosted"
                    }
                }
            }
            div class="bc-bento-grid" {
                article class="bc-bento-card" {
                    span class="bc-bento-icon" aria-hidden="true" {
                        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" {
                            path d="M22 12h-4l-3 9L9 3l-3 9H2" {}
                        }
                    }
                    h3 class="text-sm font-semibold text-foreground" { "Scheduled HTTP checks" }
                    p class="text-xs leading-relaxed text-muted-foreground" {
                        "Beacon Probes checks each URL every 60 seconds over GET or HEAD and blocks private network addresses. It encrypts saved access headers with AES-256-GCM and accepts check-ins from background jobs."
                    }
                }
                article class="bc-bento-card" {
                    span class="bc-bento-icon" aria-hidden="true" {
                        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" {
                            path d="M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9" {}
                            path d="M10.3 21a1.94 1.94 0 0 0 3.4 0" {}
                        }
                    }
                    h3 class="text-sm font-semibold text-foreground" { "Email and webhook alerts" }
                    p class="text-xs leading-relaxed text-muted-foreground" {
                        "Two consecutive failed checks open an incident automatically and dispatch signed HMAC-SHA256 webhooks. Email subscribers confirm before receiving alerts. Responders see who is viewing the same incident live."
                    }
                }
                article class="bc-bento-card" {
                    span class="bc-bento-icon" aria-hidden="true" {
                        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" {
                            rect width="18" height="18" x="3" y="3" rx="2" {}
                            path d="m10 9-3 3 3 3" {}
                            path d="m14 15 3-3-3-3" {}
                        }
                    }
                    h3 class="text-sm font-semibold text-foreground" { "Hosted or self-hosted" }
                    p class="text-xs leading-relaxed text-muted-foreground" {
                        "Run your monitors on this hosted instance, or "
                        a
                            href=(BEACON_REPO_URL)
                            target="_blank"
                            rel="noopener noreferrer"
                            class="font-medium text-foreground underline underline-offset-4 hover:opacity-80 transition-opacity"
                        {
                            "self-host your own copy"
                        }
                        " under the MIT license. Beacon Probes runs as a single server with automatic backups and no separate database or queue to manage."
                    }
                }
            }
        }

        section id="status-pages" class="space-y-3" aria-labelledby="heading-status-pages" {
            div class="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1" {
                h2 id="heading-status-pages" class="text-base font-semibold tracking-[-0.015em]" { "Public status pages and incident response" }
                span class="text-xs text-muted-foreground" { "Live uptime history and team coordination" }
            }
            div class="bc-bento-grid" {
                article class="bc-bento-card" {
                    span class="bc-bento-icon" aria-hidden="true" {
                        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" {
                            circle cx="12" cy="12" r="9" {}
                            path d="M12 7v5l3 2" {}
                        }
                    }
                    h3 class="text-sm font-semibold text-foreground" { "Live status page and history" }
                    p class="text-xs leading-relaxed text-muted-foreground" {
                        "Publish a "
                        a href=(crate::routes::status::show_status()) class="font-medium text-foreground underline underline-offset-4 hover:opacity-80 transition-opacity" {
                            "public status page"
                        }
                        " with the last 60 checks, millisecond response times, and a live Server-Sent Events stream. New results appear as each check finishes."
                    }
                }
                article class="bc-bento-card" {
                    span class="bc-bento-icon" aria-hidden="true" {
                        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" {
                            path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10" {}
                            path d="m9 12 2 2 4-4" {}
                        }
                    }
                    h3 class="text-sm font-semibold text-foreground" { "Coordinated incident workflow" }
                    p class="text-xs leading-relaxed text-muted-foreground" {
                        "Publish "
                        a href=(crate::routes::incidents::list_incidents()) class="font-medium text-foreground underline underline-offset-4 hover:opacity-80 transition-opacity" {
                            "incident reports"
                        }
                        " and acknowledge alerts in one click. Beacon Probes blocks conflicting edits from teammates and escalates unacknowledged outages after 15 minutes."
                    }
                }
                article class="bc-bento-card" {
                    span class="bc-bento-icon" aria-hidden="true" {
                        svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" {
                            path d="M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7" {}
                            path d="M18.375 2.625a2.121 2.121 0 1 1 3 3L12 15l-4 1 1-4Z" {}
                        }
                    }
                    h3 class="text-sm font-semibold text-foreground" { "Branded and scriptable" }
                    p class="text-xs leading-relaxed text-muted-foreground" {
                        "Upload your logo and tagline, with light and dark themes built in. Manage monitors and incidents through the JSON API with scoped tokens, or connect signed webhooks. Every change goes into an audit log."
                    }
                }
            }
        }

        section id="specifications" class="space-y-3" aria-labelledby="heading-specifications" {
            div class="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1" {
                h2 id="heading-specifications" class="text-base font-semibold tracking-[-0.015em]" { "Technical specifications" }
                span class="text-xs text-muted-foreground" { "Defaults and operational limits" }
            }
            div class="bc-panel overflow-hidden" {
                table class="bc-spec-table" {
                    caption class="sr-only" { "Beacon Probes technical specifications" }
                    thead {
                        tr {
                            th scope="col" { "Capability" }
                            th scope="col" { "Details" }
                        }
                    }
                    tbody {
                        @for spec in homepage_spec_items() {
                            tr {
                                th scope="row" { (spec.capability) }
                                td { (spec.detail) }
                            }
                        }
                    }
                }
            }
        }

        section id="faq" class="space-y-3" aria-labelledby="heading-faq" {
            div class="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1" {
                h2 id="heading-faq" class="text-base font-semibold tracking-[-0.015em]" { "Frequently asked questions" }
                span class="text-xs text-muted-foreground" { "Monitoring, alerts, and self-hosting" }
            }
            div class="bc-faq-grid" {
                @for item in homepage_faq_items() {
                    article class="bc-faq-item" {
                        h3 class="text-sm font-semibold text-foreground" { (item.question) }
                        p class="text-xs leading-relaxed text-muted-foreground" { (item.answer) }
                    }
                }
            }
        }
    }
}

/// Render the closing subscribe and sign-up band shown only to logged-out visitors.
#[must_use]
pub fn render_subscribe_cta() -> Markup {
    maud! {
        section id="subscribe" class="bc-cta-band" {
            div class="space-y-1.5 max-w-md" {
                h2 class="text-base font-semibold tracking-[-0.015em] text-foreground" {
                    "Subscribe to incident emails"
                }
                p class="text-xs leading-relaxed text-muted-foreground" {
                    "Enter your email to get notified when an incident opens or resolves, or "
                    a href=(format!("{}#create-account", crate::routes::auth::show_login())) class="font-medium text-foreground underline underline-offset-4 hover:opacity-80" {
                        "create an account"
                    }
                    " to manage monitors."
                }
            }
            div id="subscribe-slot" class="w-full sm:w-auto sm:min-w-[340px]" {
                form
                    method="post"
                    action=(crate::routes::subscribers::subscribe())
                    hx-post=(crate::routes::subscribers::subscribe())
                    hx-target="#subscribe-slot"
                    hx-swap="innerHTML"
                    class="flex flex-col sm:flex-row items-stretch sm:items-center gap-2 w-full"
                {
                    label for="subscriber-email" class="sr-only" { "Email address" }
                    input
                        id="subscriber-email"
                        type="email"
                        name="email"
                        autocomplete="email"
                        spellcheck="false"
                        required
                        placeholder="you@company.com"
                        class="input flex-1 min-w-0";
                    button type="submit" class="btn" { "Subscribe" }
                }
            }
        }
    }
}

/// Render the bottom-right floating bug-report widget and anchored dialog for signed-in users.
#[must_use]
pub fn bug_report_widget(source_file: &str) -> Markup {
    maud! {
        div class="bc-bug-widget" data-bug-widget="" {
            div
                id="bug-report-dialog"
                class="bc-bug-dialog"
                role="dialog"
                aria-modal="false"
                aria-labelledby="bug-report-dialog-title"
                aria-describedby="bug-report-dialog-desc"
                data-bug-dialog=""
                hidden
            {
                header class="bc-bug-dialog-header" {
                    div class="space-y-1 min-w-0" {
                        h2 id="bug-report-dialog-title" class="text-base font-semibold tracking-[-0.015em]" {
                            "Report a bug"
                        }
                        p id="bug-report-dialog-desc" class="text-xs leading-relaxed text-muted-foreground" {
                            "Submit diagnostics and optional screenshots directly to the runtime incident inbox."
                        }
                    }
                    button
                        type="button"
                        class="bc-bug-dialog-close"
                        aria-label="Close bug report form"
                        data-bug-close=""
                    {
                        (icon_close("h-4 w-4"))
                    }
                }
                div class="bc-bug-dialog-body" {
                    (bug_report_form(source_file))
                }
            }

            button
                type="button"
                class="bc-bug-trigger"
                aria-haspopup="dialog"
                aria-expanded="false"
                aria-controls="bug-report-dialog"
                data-bug-trigger=""
            {
                (icon_bug("h-4 w-4"))
                span { "Report a bug" }
            }
        }
    }
}

/// Render a responsive Basecoat bug-report form posting multipart data to `/support/report_bug`.
pub fn bug_report_form(source_file: &str) -> Markup {
    maud! {
        form
            method="post"
            action=(crate::routes::support::report_bug())
            enctype="multipart/form-data"
            data-bug-report-form=""
            class="form grid gap-4 w-full"
        {
            input type="hidden" name="source_file" value=(source_file);
            div class="grid gap-1.5" {
                label for="bug-report-title" class="label" { "Summary, optional" }
                input
                    id="bug-report-title"
                    name="title"
                    type="text"
                    maxlength="200"
                    placeholder="Short summary of what went wrong"
                    class="input w-full";
            }
            div class="grid gap-1.5" {
                label for="bug-report-description" class="label" { "What happened?" }
                textarea
                    id="bug-report-description"
                    name="description"
                    required
                    minlength="3"
                    maxlength="4000"
                    rows="4"
                    placeholder="Describe what you expected and what happened instead."
                    class="textarea w-full" {}
            }
            div class="grid gap-1.5" {
                label for="bug-report-attachments" class="label" {
                    "Attachments, up to 3 files"
                }
                input
                    id="bug-report-attachments"
                    name="attachments"
                    type="file"
                    multiple
                    accept="image/png,image/jpeg,image/webp,image/gif,text/plain,.txt,.log"
                    aria-describedby="bug-report-attachments-hint"
                    class="input w-full";
                p id="bug-report-attachments-hint" class="text-xs text-muted-foreground" {
                    "PNG, JPEG, WebP, GIF, TXT, and LOG. Up to 5 MiB per file, 10 MiB total."
                }
            }
            div id="bug-report-form-error" role="alert" aria-live="assertive" class="empty:hidden" data-bug-error="" {}
            button type="submit" class="btn w-full sm:w-auto justify-self-start" { "Submit bug report" }
        }
    }
}

pub const SUBSCRIBER_CONFIRMATION_TTL_HOURS: i64 = 48;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SubscriberRow {
    pub id: String,
    pub email: String,
    pub confirmed: i64,
    pub created_at: String,
    pub confirmed_at: Option<String>,
    pub invitation_sent_at: Option<String>,
    /// The email belongs to a member of the subscriber's organization. Members
    /// manage their own alerts from Account settings, so admins cannot remove them.
    pub is_member: bool,
    /// Action token for the admin unsubscribe form, set after the query only for
    /// rows the viewer may remove.
    #[sqlx(skip)]
    pub remove_token: Option<String>,
}

/// Mints the unsubscribe action token for every row an admin may remove. Call it
/// only after confirming the viewer administers the organization.
pub fn attach_subscriber_remove_tokens(
    ctx: &AppCtx,
    session_id: &str,
    subscribers: &mut [SubscriberRow],
) {
    for sub in subscribers.iter_mut().filter(|sub| !sub.is_member) {
        sub.remove_token = Some(html::action_token(
            &ctx.auth,
            session_id,
            &axum::http::Method::POST,
            &crate::routes::subscribers::remove_subscriber(&sub.id),
        ));
    }
}

#[derive(Debug, Clone)]
pub struct SubscriberInvitationState {
    pub sent_at: String,
    pub expires_at: String,
    pub expired: bool,
}

pub fn subscriber_invitation_state(
    sub: &SubscriberRow,
    now: OffsetDateTime,
) -> SubscriberInvitationState {
    let sent_at = sub
        .invitation_sent_at
        .as_deref()
        .unwrap_or(&sub.created_at)
        .to_string();
    let sent_dt = OffsetDateTime::parse(&sent_at, &Rfc3339)
        .map(|dt| dt.to_offset(UtcOffset::UTC))
        .unwrap_or(now);
    let expires_dt = sent_dt + TimeDuration::hours(SUBSCRIBER_CONFIRMATION_TTL_HOURS);
    let expires_at = format_rfc3339(expires_dt);
    let expired = now >= expires_dt;
    SubscriberInvitationState {
        sent_at,
        expires_at,
        expired,
    }
}

pub fn render_subscriber_row(
    sub: &SubscriberRow,
    now: OffsetDateTime,
    can_administer: bool,
) -> Markup {
    let row_id = format!("subscriber-row-{}", sub.id);
    let confirmed = sub.confirmed != 0;
    let invite = if confirmed {
        None
    } else {
        Some(subscriber_invitation_state(sub, now))
    };

    maud! {
        tr id=(row_id) data-subscriber-id=(sub.id) {
            td class="font-medium break-all" { (sub.email) }
            td {
                @if confirmed {
                    span class="status-pill pill-up" { "Confirmed" }
                } @else if invite.as_ref().is_some_and(|i| i.expired) {
                    div class="flex flex-wrap items-center gap-1.5" {
                        span class="status-pill pill-pending" { "Pending" }
                        span class="status-pill pill-down" { "Invitation expired" }
                    }
                } @else {
                    span class="status-pill pill-pending" { "Pending" }
                }
            }
            td class="text-xs text-muted-foreground" {
                @if confirmed {
                    @let confirmed_at = sub.confirmed_at.as_deref().unwrap_or(&sub.created_at);
                    span { "Confirmed " (format_timestamp(confirmed_at)) }
                } @else if let Some(ref inv) = invite {
                    @if inv.expired {
                        span { "Expired " (format_timestamp(&inv.expires_at)) }
                    } @else {
                        span { "Expires " (format_timestamp(&inv.expires_at)) }
                    }
                }
            }
            @if can_administer {
                td class="text-right" {
                    div class="inline-flex flex-wrap items-center justify-end gap-2" {
                        @if !confirmed {
                            form
                                method="post"
                                action=(crate::routes::subscribers::resend_invitation(&sub.id))
                                hx-post=(crate::routes::subscribers::resend_invitation(&sub.id))
                                hx-target=(format!("#subscriber-row-{}", sub.id))
                                hx-swap="outerHTML"
                                hx-disabled-elt="find button"
                                class="inline-flex"
                            {
                                button type="submit" class="btn-outline btn-sm" {
                                    "Resend invitation"
                                }
                            }
                        }
                        @if let Some(token) = sub.remove_token.as_deref() {
                            form
                                method="post"
                                action=(crate::routes::subscribers::remove_subscriber(&sub.id))
                                class="inline-flex"
                            {
                                input type="hidden" name="csrf_token" value=(token);
                                button
                                    type="submit"
                                    class="btn-outline btn-sm"
                                    aria-label=(format!("Unsubscribe {}", sub.email))
                                {
                                    "Unsubscribe"
                                }
                            }
                        } @else if sub.is_member {
                            span class="text-xs text-muted-foreground" { "Member" }
                        }
                    }
                }
            }
        }
    }
}

/// Render an inline card that lets a signed-in user verify their email address with a 6-digit code.
pub fn render_email_verification_card(email: &str, reason: &str, return_to: &str) -> Markup {
    maud! {
        article id="verify-email-card" class="card min-w-0" {
            header {
                div class="flex flex-wrap items-start justify-between gap-3" {
                    div class="space-y-0.5 min-w-0" {
                        h2 class="text-base font-semibold tracking-[-0.015em]" { "Verify your email address" }
                        p { (reason) }
                    }
                    span class="status-pill pill-pending" { "Unverified" }
                }
            }
            section class="space-y-4" {
                p class="text-sm text-muted-foreground" {
                    "Send a 6-digit code to "
                    strong class="font-mono text-foreground break-all" { (email) }
                    ", then enter it below. Codes expire in 15 minutes."
                }
                div class="flex flex-wrap items-end gap-3" {
                    form
                        method="post"
                        action=(crate::routes::settings::send_email_verification())
                        class="m-0"
                    {
                        input type="hidden" name="next" value=(return_to);
                        button type="submit" class="btn-outline w-full sm:w-auto" {
                            "Send verification code"
                        }
                    }
                    form
                        method="post"
                        action=(crate::routes::settings::verify_email())
                        class="flex flex-wrap items-end gap-2.5 flex-1 min-w-[14rem]"
                    {
                        input type="hidden" name="next" value=(return_to);
                        div class="grid gap-1.5 flex-1 min-w-[10rem] max-w-xs" {
                            label for="email-verification-code" class="label" { "Verification code" }
                            input
                                id="email-verification-code"
                                name="code"
                                type="text"
                                inputmode="numeric"
                                autocomplete="one-time-code"
                                required
                                maxlength="12"
                                placeholder="123456"
                                class="input w-full uppercase tracking-widest font-mono";
                        }
                        button type="submit" class="btn w-full sm:w-auto" {
                            "Verify email"
                        }
                    }
                }
            }
        }
    }
}
