use axum::{extract::State, response::Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;
use std::time::Duration;

const PREFS_COOKIE_NAME: &str = "beacon_prefs";
const PREFS_TTL_SECS: u64 = 30 * 86_400;

pub fn slab() -> SlabDef {
    SlabDef::post("/prefs", handle)
        .name("status.set_prefs")
        .summary("Store signed display density preference cookie")
        .public()
}

#[derive(Debug, Deserialize)]
struct PrefsForm {
    #[serde(default)]
    density: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    SlabForm(form): SlabForm<PrefsForm>,
) -> SlabResult<Response> {
    let mut v = Validate::new();
    v.one_of("density", &form.density, &["compact", "detailed"]);
    v.finish()?;

    let cookie = ctx.auth.sign_cookie(
        PREFS_COOKIE_NAME,
        &form.density,
        Duration::from_secs(PREFS_TTL_SECS),
    )?;
    let jar = jar.add(cookie);

    Ok(htmx::flash_redirect(
        &ctx.auth,
        jar,
        crate::routes::status::show_status(),
        &Flash::success("Display preference updated."),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::header;

    #[tokio::test]
    async fn sets_signed_cookie_and_ignores_tampered_value() {
        let app = crate::test_app().await;

        let res = app.post_form("/prefs", "density=compact").await;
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
            .assert_contains("data-density=\"compact\"");

        app.get_with_cookie("/", "beacon_prefs=compact.forged")
            .await
            .assert_ok()
            .assert_contains("data-density=\"detailed\"");

        app.post_form("/prefs", "density=invalid")
            .await
            .assert_unprocessable();
    }
}
