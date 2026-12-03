use axum::{extract::State, http::HeaderMap, Json};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/boards", handle)
        .name("boards.list_boards")
        .summary("List boards accessible to the signed-in user along with their columns")
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ColumnItem {
    pub id: String,
    pub board_id: String,
    pub name: String,
    pub color: String,
    pub position: i64,
}

#[derive(Debug, Serialize)]
pub struct BoardItem {
    pub id: String,
    pub name: String,
    pub all_access: bool,
    pub columns: Vec<ColumnItem>,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub boards: Vec<BoardItem>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
) -> SlabResult<Json<Output>> {
    let principal = ctx.auth.require_auth(&jar, &headers).await?;

    let rows: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT b.id, b.name, b.all_access
         FROM boards b
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)
         ORDER BY b.created_at ASC",
    )
    .bind(&principal.user_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let all_cols: Vec<ColumnItem> = sqlx::query_as(
        "SELECT c.id, c.board_id, c.name, c.color, c.position
         FROM columns c
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)
         ORDER BY c.position ASC, c.created_at ASC",
    )
    .bind(&principal.user_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let boards = rows
        .into_iter()
        .map(|(id, name, all_access)| {
            let columns = all_cols
                .iter()
                .filter(|c| c.board_id == id)
                .map(|c| ColumnItem {
                    id: c.id.clone(),
                    board_id: c.board_id.clone(),
                    name: c.name.clone(),
                    color: c.color.clone(),
                    position: c.position,
                })
                .collect();
            BoardItem {
                id,
                name,
                all_access,
                columns,
            }
        })
        .collect();

    Ok(Json(Output { boards }))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn lists_accessible_boards_with_columns_and_hides_private_boards() {
        let app = crate::test_app().await;

        assert_eq!(
            app.get("/api/boards").await.status,
            StatusCode::UNAUTHORIZED
        );

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "owner@example.com" }),
        )
        .await;
        let owner_code = app.sent_emails().await[0]
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let owner_res = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({ "email": "owner@example.com", "code": owner_code, "name": "Owner" }),
            )
            .await;
        let owner_cookie = owner_res.session_cookie().unwrap();
        let join_code = owner_res.json::<Value>()["join_code"]
            .as_str()
            .unwrap()
            .to_string();

        let priv_res = app
            .post_json_with_cookie(
                "/api/boards",
                &owner_cookie,
                &json!({ "name": "Exec Only", "all_access": false }),
            )
            .await;
        assert_eq!(priv_res.status, StatusCode::CREATED);

        let owner_boards: Value = app
            .get_with_cookie("/api/boards", &owner_cookie)
            .await
            .json();
        let owner_list = owner_boards["boards"].as_array().unwrap();
        assert_eq!(owner_list.len(), 2);
        let product = owner_list
            .iter()
            .find(|b| b["name"] == "Product")
            .expect("Product board");
        assert_eq!(product["columns"].as_array().unwrap().len(), 3);
        assert!(owner_list.iter().any(|b| b["name"] == "Exec Only"));

        // Teammate joins workspace and should only see all_access boards
        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "member@example.com" }),
        )
        .await;
        let member_code = app
            .sent_emails()
            .await
            .into_iter()
            .find(|e| e.to_addr == "member@example.com")
            .unwrap()
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let member_cookie = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({
                    "email": "member@example.com",
                    "code": member_code,
                    "name": "Member",
                    "join_code": join_code
                }),
            )
            .await
            .session_cookie()
            .unwrap();

        let member_boards: Value = app
            .get_with_cookie("/api/boards", &member_cookie)
            .await
            .json();
        let member_list = member_boards["boards"].as_array().unwrap();
        assert_eq!(member_list.len(), 1);
        assert_eq!(member_list[0]["name"], "Product");
    }
}
