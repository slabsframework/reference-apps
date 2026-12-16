use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::patch("/api/cards/{card_id}/steps/{step_id}", handle)
        .name("cards.toggle_step")
        .summary("Update a checklist step's completion state or text")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub completed: Option<bool>,
    pub content: Option<String>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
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
    Path((card_id, step_id)): Path<(String, String)>,
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;
    let mut tx = ctx.db.begin().await?;

    #[derive(sqlx::FromRow)]
    struct StepRow {
        id: String,
        account_id: String,
        card_id: String,
        content: String,
        completed: bool,
        position: i64,
    }

    let existing: Option<StepRow> = sqlx::query_as(
        "SELECT s.id, s.account_id, s.card_id, s.content, s.completed, s.position
         FROM steps s
         JOIN cards c ON c.id = s.card_id
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE s.id = ? AND s.card_id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&principal.user_id)
    .bind(&step_id)
    .bind(&card_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(mut step) = existing else {
        return Err(SlabError::not_found("step not found or no access"));
    };

    if let Some(done) = input.completed {
        step.completed = done;
    }
    if let Some(text) = input.content {
        let trimmed = text.trim();
        let mut v = Validate::new();
        v.required("content", trimmed)
            .max_len("content", trimmed, 500);
        v.finish()?;
        step.content = trimmed.to_string();
    }

    let now_str = ctx.clock.now_rfc3339();
    sqlx::query("UPDATE steps SET content = ?, completed = ? WHERE id = ? AND account_id = ?")
        .bind(&step.content)
        .bind(step.completed)
        .bind(&step.id)
        .bind(&step.account_id)
        .execute(&mut *tx)
        .await?;

    sqlx::query(
        "UPDATE cards SET last_active_at = ?, updated_at = ? WHERE id = ? AND account_id = ?",
    )
    .bind(&now_str)
    .bind(&now_str)
    .bind(&step.card_id)
    .bind(&step.account_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok((
        StatusCode::OK,
        Json(Output {
            id: step.id,
            card_id: step.card_id,
            content: step.content,
            completed: step.completed,
            position: step.position,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn patches_step_completion_and_content_with_guards() {
        let app = crate::test_app().await;

        let unauth = app
            .request(
                axum::http::Request::builder()
                    .method(axum::http::Method::PATCH)
                    .uri("/api/cards/crd_x/steps/stp_x")
                    .header(axum::http::header::CONTENT_TYPE, "application/json")
                    .body(axum::body::Body::from(r#"{"completed":true}"#))
                    .unwrap(),
            )
            .await;
        assert_eq!(unauth.status, StatusCode::UNAUTHORIZED);

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "tstep@example.com" }),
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
                &json!({ "email": "tstep@example.com", "code": code, "name": "Step" }),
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
                &json!({ "title": "Steps card" }),
            )
            .await
            .json();
        let card_id = card["id"].as_str().unwrap();

        let step: Value = app
            .post_json_with_cookie(
                &format!("/api/cards/{card_id}/steps"),
                &cookie,
                &json!({ "content": "Initial step" }),
            )
            .await
            .json();
        let step_id = step["id"].as_str().unwrap();

        assert_eq!(
            app.patch_json_with_cookie(
                &format!("/api/cards/{card_id}/steps/stp_missing"),
                &cookie,
                &json!({ "completed": true }),
            )
            .await
            .status,
            StatusCode::NOT_FOUND
        );

        assert_eq!(
            app.patch_json_with_cookie(
                &format!("/api/cards/{card_id}/steps/{step_id}"),
                &cookie,
                &json!({ "content": "   " }),
            )
            .await
            .status,
            StatusCode::UNPROCESSABLE_ENTITY
        );

        let patched = app
            .patch_json_with_cookie(
                &format!("/api/cards/{card_id}/steps/{step_id}"),
                &cookie,
                &json!({ "completed": true, "content": "Updated step" }),
            )
            .await;
        assert_eq!(patched.status, StatusCode::OK);
        let body: Value = patched.json();
        assert_eq!(body["completed"], true);
        assert_eq!(body["content"], "Updated step");
    }
}
