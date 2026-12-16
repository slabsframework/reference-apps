use axum::{
    extract::{Path, State},
    http::{HeaderMap, Method},
    response::Response,
};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/settings/team/{id}/remove", handle)
        .name("team.remove_member")
        .summary("Remove a teammate and revoke their sessions")
}

#[derive(Debug, Deserialize)]
struct RemoveInput {
    #[serde(default)]
    csrf_token: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    Path(target_id): Path<String>,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<RemoveInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    html::verify_action_token(
        &ctx.auth,
        &session.id,
        &Method::POST,
        &crate::routes::team::remove_member(&target_id),
        &input.csrf_token,
    )?;

    if target_id == session.user_id {
        return Ok(htmx::flash_redirect(
            &ctx.auth,
            &headers,
            jar,
            crate::routes::settings::show_settings(),
            &Flash::error("You cannot remove yourself while signed in."),
        ));
    }

    let mut tx = ctx.db.begin().await?;
    let (total_users,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
        .fetch_one(&mut *tx)
        .await?;
    if total_users <= 1 {
        return Ok(htmx::flash_redirect(
            &ctx.auth,
            &headers,
            jar,
            crate::routes::settings::show_settings(),
            &Flash::error("Keep at least one person on the team."),
        ));
    }

    let deleted = sqlx::query("DELETE FROM users WHERE id = ?")
        .bind(&target_id)
        .execute(&mut *tx)
        .await?;
    if deleted.rows_affected() == 0 {
        return Err(SlabError::not_found("Team member not found."));
    }

    ctx.auth
        .revoke_all_for_user_in_tx(&mut tx, &target_id)
        .await?;
    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "team.removed",
            "user",
            &target_id,
            &json!({ "removed_user_id": target_id }),
        )
        .await?;
    tx.commit().await?;

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::settings::show_settings(),
        &Flash::success("Teammate removed."),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::Method;
    use slabs::prelude::html;

    #[tokio::test]
    async fn removes_other_teammate_and_blocks_self_removal() {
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
            "/settings/team/usr_2/remove",
        );
        app.post_plain_form_with_cookie(
            "/settings/team/usr_2/remove",
            &cookie,
            &format!("csrf_token={token}"),
        )
        .await
        .assert_redirect("/settings");

        let (remaining,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(remaining, 1);
    }
}
