use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/cards/{card_id}/pin", handle)
        .name("cards.toggle_pin")
        .summary("Pin or unpin a card for the current user, replacing Fizzy Card::Pinnable")
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub card_id: String,
    pub pinned: bool,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(card_id): Path<String>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;
    let mut tx = ctx.db.begin().await?;

    let card: Option<(String,)> = sqlx::query_as(
        "SELECT c.account_id
         FROM cards c
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE c.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&principal.user_id)
    .bind(&card_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((account_id,)) = card else {
        return Err(SlabError::not_found("card not found or no access"));
    };

    let existing: Option<(String,)> =
        sqlx::query_as("SELECT id FROM pins WHERE card_id = ? AND user_id = ? AND account_id = ?")
            .bind(&card_id)
            .bind(&principal.user_id)
            .bind(&account_id)
            .fetch_optional(&mut *tx)
            .await?;

    let pinned = if let Some((pin_id,)) = existing {
        sqlx::query("DELETE FROM pins WHERE id = ? AND account_id = ?")
            .bind(&pin_id)
            .bind(&account_id)
            .execute(&mut *tx)
            .await?;
        false
    } else {
        sqlx::query("INSERT INTO pins (id, account_id, card_id, user_id) VALUES (?, ?, ?, ?)")
            .bind(id::new("pin"))
            .bind(&account_id)
            .bind(&card_id)
            .bind(&principal.user_id)
            .execute(&mut *tx)
            .await?;
        true
    };

    tx.commit().await?;
    Ok((StatusCode::OK, Json(Output { card_id, pinned })))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn toggles_pin_on_and_off_and_rejects_unauth_or_missing() {
        let app = crate::test_app().await;

        assert_eq!(
            app.post_json("/api/cards/crd_x/pin", &json!({}))
                .await
                .status,
            StatusCode::UNAUTHORIZED
        );

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "pin@example.com" }),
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
                &json!({ "email": "pin@example.com", "code": code, "name": "Pin" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let board_id = auth_res.json::<Value>()["default_board_id"]
            .as_str()
            .unwrap()
            .to_string();

        assert_eq!(
            app.post_empty_with_cookie("/api/cards/crd_missing/pin", &cookie)
                .await
                .status,
            StatusCode::NOT_FOUND
        );

        let card: Value = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/cards"),
                &cookie,
                &json!({ "title": "Pin me" }),
            )
            .await
            .json();
        let card_id = card["id"].as_str().unwrap();

        let on = app
            .post_empty_with_cookie(&format!("/api/cards/{card_id}/pin"), &cookie)
            .await;
        assert_eq!(on.status, StatusCode::OK);
        assert_eq!(on.json::<Value>()["pinned"], true);

        let off = app
            .post_empty_with_cookie(&format!("/api/cards/{card_id}/pin"), &cookie)
            .await;
        assert_eq!(off.status, StatusCode::OK);
        assert_eq!(off.json::<Value>()["pinned"], false);
    }
}
