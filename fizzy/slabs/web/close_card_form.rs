use axum::extract::{Path, State};
use axum_extra::extract::CookieJar;
use chrono::Utc;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/web/cards/{card_id}/closure", handle)
        .name("web.close_card_form")
        .summary("HTMX Transaction Script: close card and broadcast hx-swap-oob delete over SSE")
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(card_id): Path<String>,
) -> SlabResult<Markup> {
    let session = ctx.auth.require_session(&jar).await?;
    let mut tx = ctx.db.begin().await?;

    let card: Option<(String, String)> = sqlx::query_as(
        "SELECT c.account_id, c.board_id FROM cards c
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE c.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&session.user_id)
    .bind(&card_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((account_id, board_id)) = card else {
        return Err(SlabError::not_found("card not found"));
    };

    let now_str = Utc::now().to_rfc3339();
    sqlx::query("DELETE FROM card_not_nows WHERE card_id = ?")
        .bind(&card_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT OR IGNORE INTO closures (id, account_id, card_id, user_id, created_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(id::new("cls"))
    .bind(&account_id)
    .bind(&card_id)
    .bind(&session.user_id)
    .bind(&now_str)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let oob = htmx::oob_delete(&format!("card-{card_id}"));
    ctx.realtime.publish_html(
        &format!("board:{board_id}"),
        "board-oob",
        oob.clone().into_string(),
    );
    Ok(oob)
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn closes_card_via_htmx_form_and_broadcasts_oob_delete() {
        let app = crate::test_app().await;

        assert_eq!(
            app.post_form_with_cookie("/web/cards/crd_x/closure", "", "")
                .await
                .status,
            StatusCode::UNAUTHORIZED
        );

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "wclose@example.com" }),
        )
        .await;
        let code = app.sent_emails().await[0]
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let auth_res = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({ "email": "wclose@example.com", "code": code, "name": "Close" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let board_id = auth_res.json::<Value>()["default_board_id"]
            .as_str()
            .unwrap()
            .to_string();

        assert_eq!(
            app.post_form_with_cookie("/web/cards/crd_missing/closure", &cookie, "")
                .await
                .status,
            StatusCode::NOT_FOUND
        );

        let card: Value = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/cards"),
                &cookie,
                &json!({ "title": "Close via form" }),
            )
            .await
            .json();
        let card_id = card["id"].as_str().unwrap();

        let mut rx = app.ctx.realtime.subscribe(&format!("board:{board_id}"));
        let res = app
            .post_form_with_cookie(&format!("/web/cards/{card_id}/closure"), &cookie, "")
            .await;
        assert_eq!(res.status, StatusCode::OK);
        let html = res.text();
        assert!(html.contains(&format!("id=\"card-{card_id}\"")));
        assert!(html.contains("hx-swap-oob=\"delete\""));
        assert_eq!(rx.try_recv().unwrap().event, "board-oob");

        let (closed_count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM closures WHERE card_id = ?")
                .bind(card_id)
                .fetch_one(app.ctx.db.reader())
                .await
                .unwrap();
        assert_eq!(closed_count, 1);
    }
}
