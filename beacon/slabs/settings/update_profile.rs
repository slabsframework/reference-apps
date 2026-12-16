use axum::{extract::State, http::HeaderMap, response::Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/settings/profile", handle)
        .name("settings.update_profile")
        .summary("Update the signed-in teammate's display name")
}

#[derive(Debug, Deserialize)]
struct ProfileInput {
    #[serde(default)]
    name: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<ProfileInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    let name = input.name.trim();
    let mut v = Validate::new();
    v.min_len("name", name, 2).max_len("name", name, 100);
    if let Err(err) = v.finish() {
        if htmx::wants_html(&headers) {
            return Ok(htmx::flash_redirect(
                &ctx.auth,
                &headers,
                jar,
                crate::routes::settings::show_settings(),
                &Flash::error("Enter a name between 2 and 100 characters."),
            ));
        }
        return Err(err);
    }

    let mut tx = ctx.db.begin().await?;
    sqlx::query("UPDATE users SET name = ? WHERE id = ?")
        .bind(name)
        .bind(&session.user_id)
        .execute(&mut *tx)
        .await?;
    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "profile.updated",
            "user",
            &session.user_id,
            &json!({ "name": name }),
        )
        .await?;
    tx.commit().await?;

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::settings::show_settings(),
        &Flash::success("Name updated."),
    ))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn updates_user_display_name() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;

        app.post_plain_form_with_cookie("/settings/profile", &cookie, "name=Alex+Morgan")
            .await
            .assert_redirect("/settings");

        let (name,): (String,) = sqlx::query_as("SELECT name FROM users WHERE id = 'usr_1'")
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(name, "Alex Morgan");
    }
}
