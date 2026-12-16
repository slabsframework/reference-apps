use axum::{extract::State, http::HeaderMap, response::Response};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/demo-sign-in", handle)
        .name("auth.demo_sign_in")
        .summary("Sign into the locked read-only demo reader account when DEMO_MODE=true")
        .public()
}

async fn handle(
    State(ctx): State<AppCtx>,
    headers: HeaderMap,
    jar: CookieJar,
) -> SlabResult<Response> {
    if !crate::is_demo_mode() {
        return Err(SlabError::not_found("demo mode is not enabled"));
    }

    let user: Option<(String, String)> =
        sqlx::query_as("SELECT id, role FROM users WHERE id = ? AND active = 1")
            .bind(crate::DEMO_USER_ID)
            .fetch_optional(ctx.db.reader())
            .await?;

    let Some((user_id, role)) = user else {
        return Err(SlabError::not_found("demo user not found"));
    };

    let mut tx = ctx.db.begin().await?;
    let (_session, cookie) = ctx
        .auth
        .rotate_session_in_tx(&mut tx, &jar, &user_id, &role, 1)
        .await?;
    tx.commit().await?;

    let jar = jar.add(cookie);
    Ok(htmx::flash_redirect(
        &ctx.auth,
        &headers,
        jar,
        crate::routes::web::show_bookshelf(),
        &Flash::info("Signed in to the read-only demo account."),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::Method;

    #[tokio::test]
    async fn demo_sign_in_is_disabled_when_demo_mode_is_off() {
        let app = crate::test_app().await;
        app.post_plain_form("/web/demo-sign-in", "")
            .await
            .assert_not_found();
    }

    #[tokio::test]
    async fn seed_demo_data_is_idempotent_and_guard_blocks_mutations() {
        let app = crate::test_app().await;
        crate::seed_demo_data(&app.ctx).await.unwrap();
        crate::seed_demo_data(&app.ctx).await.unwrap();

        let (book_count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM books WHERE published = 1")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(book_count, 3);

        let (leaf_count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM leaves WHERE status = 'active'")
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        let (edit_count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM edits")
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        let (fts_count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM leaf_search_index")
            .fetch_one(app.ctx.db.reader())
            .await
            .unwrap();
        assert_eq!(leaf_count, 7);
        assert_eq!(edit_count, 7);
        assert_eq!(fts_count, 7);

        assert!(crate::demo_read_only_allows(&Method::GET, "/"));
        assert!(crate::demo_read_only_allows(
            &Method::POST,
            "/web/demo-sign-in"
        ));
        assert!(crate::demo_read_only_allows(
            &Method::DELETE,
            "/api/session"
        ));
        assert!(!crate::demo_read_only_allows(&Method::POST, "/api/books"));
        assert!(!crate::demo_read_only_allows(
            &Method::POST,
            "/api/first_run"
        ));
    }
}
