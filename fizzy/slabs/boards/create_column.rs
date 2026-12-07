use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::post("/api/boards/{board_id}/columns", handle)
        .name("boards.create_column")
        .summary("Add a workflow column to a Kanban board")
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub name: String,
    #[serde(default = "default_color")]
    pub color: String,
}

fn default_color() -> String {
    "#3b82f6".to_string()
}

fn is_valid_hex_color(value: &str) -> bool {
    value
        .strip_prefix('#')
        .is_some_and(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Output {
    pub id: String,
    pub board_id: String,
    pub name: String,
    pub color: String,
    pub position: i64,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(board_id): Path<String>,
    SlabJson(input): SlabJson<Input>,
) -> SlabResult<(StatusCode, Json<Output>)> {
    let principal = ctx.auth.require_write_auth(&jar, &headers).await?;
    let name = input.name.trim();
    let color = input.color.trim().to_ascii_lowercase();

    let mut v = Validate::new();
    v.required("name", name).max_len("name", name, 100).check(
        "color",
        is_valid_hex_color(&color),
        "must be a 6-digit hex color like #3b82f6",
    );
    v.finish()?;

    let mut tx = ctx.db.begin().await?;
    let board: Option<(String,)> = sqlx::query_as(
        "SELECT b.account_id
         FROM boards b
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE b.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&principal.user_id)
    .bind(&board_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((account_id,)) = board else {
        return Err(SlabError::forbidden("board not found or no access"));
    };

    let (next_pos,): (i64,) = sqlx::query_as(
        "SELECT COALESCE(MAX(position) + 1, 0) FROM columns WHERE board_id = ? AND account_id = ?",
    )
    .bind(&board_id)
    .bind(&account_id)
    .fetch_one(&mut *tx)
    .await?;

    let col_id = id::new("col");
    sqlx::query(
        "INSERT INTO columns (id, account_id, board_id, name, color, position)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&col_id)
    .bind(&account_id)
    .bind(&board_id)
    .bind(name)
    .bind(&color)
    .bind(next_pos)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok((
        StatusCode::CREATED,
        Json(Output {
            id: col_id,
            board_id,
            name: name.to_string(),
            color,
            position: next_pos,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn validates_column_hex_color_and_blocks_css_injection() {
        let app = crate::test_app().await;

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "col@example.com" }),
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
                &json!({ "email": "col@example.com", "code": code, "name": "Col" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let user: Value = auth_res.json();
        let board_id = user["default_board_id"].as_str().unwrap();

        // Malicious CSS injection payload must be rejected with 422
        let injected = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/columns"),
                &cookie,
                &json!({
                    "name": "Evil",
                    "color": "#fff; background-image: url(https://evil.example/leak)"
                }),
            )
            .await;
        assert_eq!(injected.status, StatusCode::UNPROCESSABLE_ENTITY);

        // Non-hex named color must also be rejected
        let named = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/columns"),
                &cookie,
                &json!({ "name": "Named", "color": "red" }),
            )
            .await;
        assert_eq!(named.status, StatusCode::UNPROCESSABLE_ENTITY);

        // Valid 6-digit hex color succeeds and normalizes to lowercase
        let valid = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/columns"),
                &cookie,
                &json!({ "name": "QA", "color": "#10B981" }),
            )
            .await;
        assert_eq!(valid.status, StatusCode::CREATED);
        let body: Value = valid.json();
        assert_eq!(body["color"], "#10b981");
    }
}
