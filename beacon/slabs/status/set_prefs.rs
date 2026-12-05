use axum::{
    extract::State,
    http::{header, HeaderMap},
    response::Response,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;
use std::time::Duration;

const PREFS_COOKIE_NAME: &str = "beacon_prefs";
const THEME_COOKIE_NAME: &str = "beacon_theme";
const PREFS_TTL_SECS: u64 = 30 * 86_400;

pub fn slab() -> SlabDef {
    SlabDef::post("/prefs", handle)
        .name("status.set_prefs")
        .summary("Store signed display density and theme preference cookies")
        .public()
}

#[derive(Debug, Deserialize)]
struct PrefsForm {
    #[serde(default)]
    density: Option<String>,
    #[serde(default)]
    theme: Option<String>,
}

fn safe_return_path(headers: &HeaderMap) -> String {
    let Some(raw) = headers.get(header::REFERER).and_then(|v| v.to_str().ok()) else {
        return crate::routes::status::show_status().to_string();
    };
    let path_only = if let Some(rest) = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))
    {
        rest.find('/')
            .and_then(|idx| rest.get(idx..))
            .unwrap_or("/")
    } else {
        raw
    };
    if path_only.starts_with('/')
        && !path_only.starts_with("//")
        && !path_only.chars().any(char::is_control)
    {
        path_only.to_string()
    } else {
        crate::routes::status::show_status().to_string()
    }
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    mut jar: CookieJar,
    SlabForm(form): SlabForm<PrefsForm>,
) -> SlabResult<Response> {
    let density = form
        .density
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let theme = form
        .theme
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut v = Validate::new();
    if density.is_none() && theme.is_none() {
        v.push("prefs", "provide either a density or theme preference");
    }
    if let Some(d) = density {
        v.one_of("density", d, &["compact", "detailed"]);
    }
    if let Some(t) = theme {
        v.one_of("theme", t, &["system", "light", "dark"]);
    }
    v.finish()?;

    if let Some(d) = density {
        let cookie =
            ctx.auth
                .sign_cookie(PREFS_COOKIE_NAME, d, Duration::from_secs(PREFS_TTL_SECS))?;
        jar = jar.add(cookie);
    }
    if let Some(t) = theme {
        let cookie =
            ctx.auth
                .sign_cookie(THEME_COOKIE_NAME, t, Duration::from_secs(PREFS_TTL_SECS))?;
        jar = jar.add(cookie);
    }

    let message = match (density, theme) {
        (None, Some("light")) => "Theme set to Light.",
        (None, Some("dark")) => "Theme set to Dark.",
        (None, Some("system")) => "Theme set to follow system.",
        _ => "Display preference updated.",
    };
    let redirect_to = safe_return_path(&headers);

    Ok(htmx::flash_redirect(
        &ctx.auth,
        jar,
        &redirect_to,
        &Flash::success(message),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::header;

    #[tokio::test]
    async fn sets_signed_cookie_and_ignores_tampered_value() {
        let app = crate::test_app().await;

        let res = app.post_form("/prefs", "density=detailed").await;
        res.assert_redirect("/");

        let pref_cookie = res
            .headers
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .filter_map(|raw| raw.split(';').next())
            .find(|pair| pair.starts_with("beacon_prefs="))
            .expect("missing beacon_prefs Set-Cookie")
            .to_string();

        app.get_with_cookie("/", &pref_cookie)
            .await
            .assert_ok()
            .assert_contains("data-density=\"detailed\"");

        app.get_with_cookie("/", "beacon_prefs=detailed.forged")
            .await
            .assert_ok()
            .assert_contains("data-density=\"compact\"");

        app.post_form("/prefs", "density=invalid")
            .await
            .assert_unprocessable();
    }

    #[tokio::test]
    async fn sets_signed_theme_cookie_for_light_dark_and_system() {
        let app = crate::test_app().await;

        let dark_res = app.post_form("/prefs", "theme=dark").await;
        dark_res.assert_redirect("/");
        let dark_cookie = dark_res
            .headers
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .filter_map(|raw| raw.split(';').next())
            .find(|pair| pair.starts_with("beacon_theme="))
            .expect("missing beacon_theme Set-Cookie")
            .to_string();

        let dark_html = app.get_with_cookie("/", &dark_cookie).await;
        dark_html.assert_ok().assert_contains("class=\"dark\"");

        let light_res = app.post_form("/prefs", "theme=light").await;
        light_res.assert_redirect("/");
        let light_cookie = light_res
            .headers
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .filter_map(|raw| raw.split(';').next())
            .find(|pair| pair.starts_with("beacon_theme="))
            .expect("missing beacon_theme Set-Cookie")
            .to_string();

        let light_html = app.get_with_cookie("/", &light_cookie).await;
        light_html.assert_ok();
        assert!(!light_html.text().contains("class=\"dark\""));
        assert!(!light_html.text().contains("data-theme=\"system\""));

        app.get_with_cookie("/", "beacon_theme=dark.tampered")
            .await
            .assert_ok()
            .assert_contains("data-theme=\"system\"");

        app.post_form("/prefs", "theme=neon")
            .await
            .assert_unprocessable();
    }
}
