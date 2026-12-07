use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use axum_extra::extract::CookieJar;
use serde::Serialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/cards/{card_id}", handle)
        .name("cards.show_card")
        .summary("Fetch a full card with steps, tags, assignees, comments, and activity events")
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct StepItem {
    pub id: String,
    pub content: String,
    pub completed: bool,
    pub position: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct CommentItem {
    pub id: String,
    pub author_name: Option<String>,
    pub body: String,
    pub is_system: bool,
    pub created_at: String,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct AssigneeItem {
    pub id: String,
    pub handle: String,
    pub name: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub id: String,
    pub board_id: String,
    pub column_id: Option<String>,
    pub number: i64,
    pub title: String,
    pub description: String,
    pub is_closed: bool,
    pub is_not_now: bool,
    pub is_golden: bool,
    pub tags: Vec<String>,
    pub assignees: Vec<AssigneeItem>,
    pub steps: Vec<StepItem>,
    pub comments: Vec<CommentItem>,
}

#[derive(sqlx::FromRow)]
struct CardRow {
    id: String,
    account_id: String,
    board_id: String,
    column_id: Option<String>,
    number: i64,
    title: String,
    description: String,
    is_closed: bool,
    is_not_now: bool,
    is_golden: bool,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Path(card_id): Path<String>,
) -> SlabResult<Json<Output>> {
    let principal = ctx.auth.require_auth(&jar, &headers).await?;

    let card: Option<CardRow> = sqlx::query_as(
        "SELECT c.id, c.account_id, c.board_id, c.column_id, c.number, c.title, c.description,
                (cl.id IS NOT NULL) AS is_closed,
                (nn.id IS NOT NULL) AS is_not_now,
                (g.id IS NOT NULL) AS is_golden
         FROM cards c
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         LEFT JOIN closures cl ON cl.card_id = c.id
         LEFT JOIN card_not_nows nn ON nn.card_id = c.id
         LEFT JOIN card_goldnesses g ON g.card_id = c.id
         WHERE c.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&principal.user_id)
    .bind(&card_id)
    .fetch_optional(ctx.db.reader())
    .await?;

    let Some(card) = card else {
        return Err(SlabError::not_found("card not found or no access"));
    };

    let tags: Vec<(String,)> = sqlx::query_as(
        "SELECT t.title FROM taggings tg JOIN tags t ON t.id = tg.tag_id WHERE tg.card_id = ? AND tg.account_id = ? ORDER BY t.title ASC",
    )
    .bind(&card_id)
    .bind(&card.account_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let assignees: Vec<AssigneeItem> = sqlx::query_as(
        "SELECT u.id, u.handle, u.name FROM assignments asg JOIN users u ON u.id = asg.assignee_id WHERE asg.card_id = ? AND asg.account_id = ? ORDER BY u.name ASC",
    )
    .bind(&card_id)
    .bind(&card.account_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let steps: Vec<StepItem> = sqlx::query_as(
        "SELECT id, content, completed, position FROM steps WHERE card_id = ? AND account_id = ? ORDER BY position ASC, created_at ASC",
    )
    .bind(&card_id)
    .bind(&card.account_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let comments: Vec<CommentItem> = sqlx::query_as(
        "SELECT cm.id, u.name AS author_name, cm.body, cm.is_system, cm.created_at
         FROM comments cm
         LEFT JOIN users u ON u.id = cm.creator_id
         WHERE cm.card_id = ? AND cm.account_id = ?
         ORDER BY cm.created_at ASC",
    )
    .bind(&card_id)
    .bind(&card.account_id)
    .fetch_all(ctx.db.reader())
    .await?;

    Ok(Json(Output {
        id: card.id,
        board_id: card.board_id,
        column_id: card.column_id,
        number: card.number,
        title: card.title,
        description: card.description,
        is_closed: card.is_closed,
        is_not_now: card.is_not_now,
        is_golden: card.is_golden,
        tags: tags.into_iter().map(|(t,)| t).collect(),
        assignees,
        steps,
        comments,
    }))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn shows_card_with_relations_and_enforces_board_access() {
        let app = crate::test_app().await;

        assert_eq!(
            app.get("/api/cards/crd_x").await.status,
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
        let owner: Value = owner_res.json();
        let user_id = owner["user_id"].as_str().unwrap();
        let join_code = owner["join_code"].as_str().unwrap().to_string();

        let priv_board: Value = app
            .post_json_with_cookie(
                "/api/boards",
                &owner_cookie,
                &json!({ "name": "Private", "all_access": false }),
            )
            .await
            .json();
        let priv_board_id = priv_board["id"].as_str().unwrap();

        let card: Value = app
            .post_json_with_cookie(
                &format!("/api/boards/{priv_board_id}/cards"),
                &owner_cookie,
                &json!({ "title": "Full Detail", "description": "Body text" }),
            )
            .await
            .json();
        let card_id = card["id"].as_str().unwrap();

        app.post_json_with_cookie(
            &format!("/api/cards/{card_id}/tags"),
            &owner_cookie,
            &json!({ "title": "backend" }),
        )
        .await;
        app.post_json_with_cookie(
            &format!("/api/cards/{card_id}/assignments"),
            &owner_cookie,
            &json!({ "assignee_id": user_id }),
        )
        .await;
        app.post_json_with_cookie(
            &format!("/api/cards/{card_id}/steps"),
            &owner_cookie,
            &json!({ "content": "Verify response" }),
        )
        .await;
        app.post_json_with_cookie(
            &format!("/api/cards/{card_id}/comments"),
            &owner_cookie,
            &json!({ "body": "First note" }),
        )
        .await;

        let shown = app
            .get_with_cookie(&format!("/api/cards/{card_id}"), &owner_cookie)
            .await;
        assert_eq!(shown.status, StatusCode::OK);
        let body: Value = shown.json();
        assert_eq!(body["title"], "Full Detail");
        assert_eq!(body["tags"], json!(["backend"]));
        assert_eq!(body["assignees"].as_array().unwrap().len(), 1);
        assert_eq!(body["steps"].as_array().unwrap().len(), 1);
        assert_eq!(body["comments"].as_array().unwrap().len(), 1);

        // Non-member cannot read private board card
        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "guest@example.com" }),
        )
        .await;
        let guest_code = app
            .sent_emails()
            .await
            .into_iter()
            .find(|e| e.to_addr == "guest@example.com")
            .unwrap()
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let guest_cookie = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({
                    "email": "guest@example.com",
                    "code": guest_code,
                    "join_code": join_code
                }),
            )
            .await
            .session_cookie()
            .unwrap();

        let denied = app
            .get_with_cookie(&format!("/api/cards/{card_id}"), &guest_cookie)
            .await;
        assert_eq!(denied.status, StatusCode::NOT_FOUND);
    }
}
