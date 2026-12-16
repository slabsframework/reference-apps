use axum::{
    extract::State,
    http::{header, HeaderMap},
    response::Response,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use crate::discovered_slabs::_layout::set_theme_cookie;

pub fn slab() -> SlabDef {
    SlabDef::post("/prefs", handle)
        .name("status.set_prefs")
        .summary("Store signed theme preference cookie")
        .public()
}

#[derive(Debug, Deserialize)]
struct PrefsForm {
    #[serde(default)]
    theme: Option<String>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    mut jar: CookieJar,
    SlabForm(form): SlabForm<PrefsForm>,
) -> SlabResult<Response> {
    let theme = form
        .theme
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut v = Validate::new();
    match theme {
        Some(t) => {
            v.one_of("theme", t, &["system", "light", "dark"]);
        }
        None => {
            v.push("theme", "provide a theme preference");
        }
    }
    v.finish()?;

    if let Some(t) = theme {
        jar = set_theme_cookie(&ctx, jar, Theme::parse_theme(t))?;
    }

    let message = match theme {
        Some("light") => "Theme set to light.",
        Some("dark") => "Theme set to dark.",
        Some("system") => "Theme set to system.",
        _ => "Preference updated.",
    };
    let redirect_to = safe_return_path(
        headers
            .get(header::REFERER)
            .and_then(|v| v.to_str().ok())
            .unwrap_or(""),
        crate::routes::status::show_status(),
    );

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        redirect_to,
        &Flash::success(message),
    ))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn sets_signed_theme_cookie_for_light_dark_and_system() {
        let app = crate::test_app().await;
        let mut client = app.client();

        let dark_res = client.post_form("/prefs", "theme=dark").await;
        dark_res.assert_redirect("/");
        assert!(dark_res.cookie("slabs_theme").is_some());

        let dark_html = client.get("/").await;
        dark_html.assert_ok().assert_contains("class=\"dark\"");

        let light_res = client.post_form("/prefs", "theme=light").await;
        light_res.assert_redirect("/");
        assert!(light_res.cookie("slabs_theme").is_some());

        let light_html = client.get("/").await;
        light_html.assert_ok();
        assert!(!light_html.text().contains("class=\"dark\""));
        assert!(!light_html.text().contains("data-theme=\"system\""));

        app.get_with_cookie("/", "slabs_theme=dark.tampered")
            .await
            .assert_ok()
            .assert_contains("data-theme=\"system\"");

        app.post_form("/prefs", "theme=neon")
            .await
            .assert_unprocessable();
    }
}
