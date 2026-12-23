use axum::{extract::State, http::HeaderMap, response::Response};
use axum_extra::extract::CookieJar;
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/account/avatar/remove", handle)
        .name("account.remove_avatar")
        .summary("Remove the signed-in teammate's photo so their initials show again")
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;

    let mut tx = ctx.db.begin().await?;
    let previous: Option<(Option<String>,)> =
        sqlx::query_as("SELECT avatar_blob_id FROM users WHERE id = ?")
            .bind(&session.user_id)
            .fetch_optional(&mut *tx)
            .await?;
    let previous = previous.and_then(|(id,)| id);
    if previous.is_some() {
        sqlx::query("UPDATE users SET avatar_blob_id = NULL WHERE id = ?")
            .bind(&session.user_id)
            .execute(&mut *tx)
            .await?;
        ctx.audit
            .record_in_tx(
                &mut tx,
                Some(&session.user_id),
                "profile.avatar_removed",
                "user",
                &session.user_id,
                &json!({}),
            )
            .await?;
    }
    tx.commit().await?;

    if let Some(old_id) = previous {
        if let Err(err) = ctx.storage.delete(&old_id).await {
            tracing::warn!(error = %err, blob_id = %old_id, "failed to delete removed avatar blob");
        }
    }

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::account::show_account(),
        &Flash::success("Photo removed."),
    ))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn clears_the_photo() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        sqlx::query("UPDATE users SET avatar_blob_id = 'blob_missing' WHERE id = 'usr_1'")
            .execute(app.ctx.db.writer())
            .await
            .unwrap();

        app.post_plain_form_with_cookie("/account/avatar/remove", &cookie, "")
            .await
            .assert_redirect("/account");
        let (photo,): (Option<String>,) =
            sqlx::query_as("SELECT avatar_blob_id FROM users WHERE id = 'usr_1'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert!(photo.is_none());
    }
}
