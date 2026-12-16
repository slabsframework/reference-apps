use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/boards", handle)
        .name("boards.create_board")
        .summary("Create a new Kanban board and grant creator watching access in one transaction")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub name: String,
    #[serde(default = "default_all_access")]
    pub all_access: bool,
    pub auto_postpone_days: Option<i64>,
}

fn default_all_access() -> bool {
    true
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Output {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub all_access: bool,
    pub auto_postpone_days: Option<i64>,
    pub created_at: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;
    let name = input.name.trim();
    let mut v = Validate::new();
    v.required("name", name).max_len("name", name, 100);
    if let Some(days) = input.auto_postpone_days {
        v.check(
            "auto_postpone_days",
            (1..=3650).contains(&days),
            "must be between 1 and 3650 days",
        );
    }
    v.finish()?;

    let mut tx = ctx.db.begin().await?;
    let (account_id,): (String,) = sqlx::query_as("SELECT account_id FROM users WHERE id = ?")
        .bind(&principal.user_id)
        .fetch_one(&mut *tx)
        .await?;

    let board_id = id::new("brd");
    sqlx::query(
        "INSERT INTO boards (id, account_id, creator_id, name, all_access, auto_postpone_days)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&board_id)
    .bind(&account_id)
    .bind(&principal.user_id)
    .bind(name)
    .bind(input.all_access)
    .bind(input.auto_postpone_days)
    .execute(&mut *tx)
    .await?;

    let access_id = id::new("acs");
    sqlx::query(
        "INSERT INTO accesses (id, account_id, board_id, user_id, involvement)
         VALUES (?, ?, ?, ?, 'watching')",
    )
    .bind(&access_id)
    .bind(&account_id)
    .bind(&board_id)
    .bind(&principal.user_id)
    .execute(&mut *tx)
    .await?;

    ctx.audit
        .record_in_tx(
            &mut tx,
            Some(&principal.user_id),
            "board.created",
            "board",
            &board_id,
            &json!({
                "name": name,
                "all_access": input.all_access,
                "auto_postpone_days": input.auto_postpone_days,
            }),
        )
        .await?;

    let board: Output = sqlx::query_as(
        "SELECT id, account_id, name, all_access, auto_postpone_days, created_at
         FROM boards WHERE id = ?",
    )
    .bind(&board_id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok((StatusCode::CREATED, Json(board)))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn creates_board_with_creator_access_and_validates_input() {
        let app = crate::test_app().await;

        let unauth = app
            .post_json("/api/boards", &json!({ "name": "Ops" }))
            .await;
        assert_eq!(unauth.status, StatusCode::UNAUTHORIZED);

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "board@example.com" }),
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
                &json!({ "email": "board@example.com", "code": code, "name": "Creator" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let user: Value = auth_res.json();
        let user_id = user["user_id"].as_str().unwrap();

        let blank = app
            .post_json_with_cookie("/api/boards", &cookie, &json!({ "name": "   " }))
            .await;
        assert_eq!(blank.status, StatusCode::UNPROCESSABLE_ENTITY);

        for invalid_days in [0, -7, 4000] {
            let bad_days = app
                .post_json_with_cookie(
                    "/api/boards",
                    &cookie,
                    &json!({ "name": "Bad Window", "auto_postpone_days": invalid_days }),
                )
                .await;
            assert_eq!(bad_days.status, StatusCode::UNPROCESSABLE_ENTITY);
        }

        let created = app
            .post_json_with_cookie(
                "/api/boards",
                &cookie,
                &json!({ "name": "Security", "all_access": false, "auto_postpone_days": 14 }),
            )
            .await;
        assert_eq!(created.status, StatusCode::CREATED);
        let body: Value = created.json();
        let board_id = body["id"].as_str().unwrap();
        assert_eq!(body["name"], "Security");
        assert_eq!(body["all_access"], false);
        assert_eq!(body["auto_postpone_days"], 14);

        let (access_count,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM accesses WHERE board_id = ? AND user_id = ? AND involvement = 'watching'",
        )
        .bind(board_id)
        .bind(user_id)
        .fetch_one(app.ctx.db.reader())
        .await
        .unwrap();
        assert_eq!(access_count, 1);

        let audits = app.audit_entries(10).await;
        assert!(audits
            .iter()
            .any(|a| a.action == "board.created" && a.target_id == board_id));
    }
}
