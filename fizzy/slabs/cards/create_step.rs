use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/cards/{card_id}/steps", handle)
        .name("cards.create_step")
        .summary("Add a checklist step to a card, replacing Fizzy Card::Multistep")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub content: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub id: String,
    pub card_id: String,
    pub content: String,
    pub completed: bool,
    pub position: i64,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(card_id): Path<String>,
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;
    let content = input.content.trim();
    let mut v = Validate::new();
    v.required("content", content)
        .max_len("content", content, 500);
    v.finish()?;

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

    let (position,): (i64,) = sqlx::query_as(
        "SELECT COALESCE(MAX(position) + 1, 0) FROM steps WHERE card_id = ? AND account_id = ?",
    )
    .bind(&card_id)
    .bind(&account_id)
    .fetch_one(&mut *tx)
    .await?;

    let now_str = ctx.clock.now_rfc3339();
    let step_id = id::new("stp");
    sqlx::query(
        "INSERT INTO steps (id, account_id, card_id, content, completed, position, created_at)
         VALUES (?, ?, ?, ?, 0, ?, ?)",
    )
    .bind(&step_id)
    .bind(&account_id)
    .bind(&card_id)
    .bind(content)
    .bind(position)
    .bind(&now_str)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE cards SET last_active_at = ?, updated_at = ? WHERE id = ? AND account_id = ?",
    )
    .bind(&now_str)
    .bind(&now_str)
    .bind(&card_id)
    .bind(&account_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok((
        StatusCode::CREATED,
        Json(Output {
            id: step_id,
            card_id,
            content: content.to_string(),
            completed: false,
            position,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn creates_ordered_steps_and_rejects_invalid_requests() {
        let app = crate::test_app().await;

        assert_eq!(
            app.post_json("/api/cards/crd_x/steps", &json!({ "content": "One" }))
                .await
                .status,
            StatusCode::UNAUTHORIZED
        );

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "steps@example.com" }),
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
                &json!({ "email": "steps@example.com", "code": code, "name": "Stepper" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let board_id = auth_res.json::<Value>()["default_board_id"]
            .as_str()
            .unwrap()
            .to_string();

        let card: Value = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/cards"),
                &cookie,
                &json!({ "title": "Checklist card" }),
            )
            .await
            .json();
        let card_id = card["id"].as_str().unwrap();

        let blank = app
            .post_json_with_cookie(
                &format!("/api/cards/{card_id}/steps"),
                &cookie,
                &json!({ "content": "   " }),
            )
            .await;
        assert_eq!(blank.status, StatusCode::UNPROCESSABLE_ENTITY);

        let missing = app
            .post_json_with_cookie(
                "/api/cards/crd_missing/steps",
                &cookie,
                &json!({ "content": "Ghost" }),
            )
            .await;
        assert_eq!(missing.status, StatusCode::NOT_FOUND);

        let s0_res = app
            .post_json_with_cookie(
                &format!("/api/cards/{card_id}/steps"),
                &cookie,
                &json!({ "content": "Write tests" }),
            )
            .await;
        assert_eq!(s0_res.status, StatusCode::CREATED);
        let s0: Value = s0_res.json();
        assert_eq!(s0["position"], 0);
        assert_eq!(s0["completed"], false);

        let s1: Value = app
            .post_json_with_cookie(
                &format!("/api/cards/{card_id}/steps"),
                &cookie,
                &json!({ "content": "Ship it" }),
            )
            .await
            .json();
        assert_eq!(s1["position"], 1);
    }
}
