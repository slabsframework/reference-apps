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
    SlabDef::post("/settings/subscribers/{id}/remove", handle)
        .name("subscribers.remove")
        .summary("Remove a subscriber from status emails")
}

#[derive(Debug, Deserialize)]
struct RemoveSubscriberInput {
    #[serde(default)]
    csrf_token: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    Path(subscriber_id): Path<String>,
    headers: HeaderMap,
    jar: CookieJar,
    SlabForm(input): SlabForm<RemoveSubscriberInput>,
) -> SlabResult<Response> {
    let session = ctx.auth.require_session(&jar).await?;
    html::verify_action_token(
        &ctx.auth,
        &session.id,
        &Method::POST,
        &crate::routes::subscribers::remove_subscriber(&subscriber_id),
        &input.csrf_token,
    )?;

    let mut tx = ctx.db.begin().await?;
    // slabs:allow-unscoped: single-tenant flat team where all teammates manage subscribers
    let email: Option<(String,)> = sqlx::query_as("SELECT email FROM subscribers WHERE id = ?")
        .bind(&subscriber_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((email,)) = email else {
        return Err(SlabError::not_found("Subscriber not found."));
    };

    sqlx::query("DELETE FROM subscribers WHERE id = ?")
        .bind(&subscriber_id)
        .execute(&mut *tx)
        .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&session.user_id),
            "subscriber.removed",
            "subscriber",
            &subscriber_id,
            &json!({ "email": email }),
        )
        .await?;
    tx.commit().await?;

    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::settings::show_settings(),
        &Flash::success(format!("Removed {email}.")),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::Method;
    use slabs::prelude::{html, id};

    #[tokio::test]
    async fn removes_subscriber_with_action_token() {
        let app = crate::test_app().await;
        let cookie = app.acting_as("usr_1", "member").await;
        let (session_id,): (String,) =
            sqlx::query_as("SELECT id FROM slabs_sessions WHERE user_id = 'usr_1' LIMIT 1")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();

        let sub_id = id::new("sub");
        let now = app.ctx.clock.now_rfc3339();
        sqlx::query("INSERT INTO subscribers (id, email, confirmed, created_at) VALUES (?, 'sub@example.test', 1, ?)")
            .bind(&sub_id)
            .bind(&now)
            .execute(app.ctx.db.writer())
            .await
            .unwrap();

        let path = format!("/settings/subscribers/{sub_id}/remove");
        let token = html::action_token(&app.ctx.auth, &session_id, &Method::POST, &path);
        app.post_plain_form_with_cookie(&path, &cookie, &format!("csrf_token={token}"))
            .await
            .assert_redirect("/settings");
    }
}
