use axum::{
    extract::State,
    http::{HeaderMap, Method},
    response::Response,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/settings/team/join-code", handle)
        .name("team.regenerate_join_code")
        .summary("Rotate the shareable team join link")
}

#[derive(Debug, Deserialize)]
struct RotateInput {
    #[serde(default)]
    csrf_token: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<RotateInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    html::verify_action_token(
        &ctx.auth,
        &session.id,
        &Method::POST,
        crate::routes::team::regenerate_join_code(),
        &input.csrf_token,
    )?;

    let new_code = ctx.auth.generate_short_code(12);
    let now = ctx.clock.now_rfc3339();
    let mut tx = ctx.db.begin().await?;
    sqlx::query("UPDATE settings SET join_code = ?, updated_at = ? WHERE id = 'default'")
        .bind(&new_code)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::settings::show_settings(),
        &Flash::success("Created a new invite link. Previous links no longer work."),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::Method;
    use slabs::prelude::html;

    #[tokio::test]
    async fn rotates_join_code_in_settings() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        let (session_id,): (String,) =
            sqlx::query_as("SELECT id FROM slabs_sessions WHERE user_id = 'usr_1' LIMIT 1")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        let token = html::action_token(
            &app.ctx.auth,
            &session_id,
            &Method::POST,
            "/settings/team/join-code",
        );
        app.post_plain_form_with_cookie(
            "/settings/team/join-code",
            &cookie,
            &format!("csrf_token={token}"),
        )
        .await
        .assert_redirect("/settings");

        let (code,): (Option<String>,) =
            sqlx::query_as("SELECT join_code FROM settings WHERE id = 'default'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert!(code.as_deref().is_some_and(|c| c.len() == 12));
    }
}
