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
        "SELECT c.id, c.board_id, c.column_id, c.number, c.title, c.description,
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
    .fetch_optional(ctx.db.pool())
    .await?;

    let Some(card) = card else {
        return Err(SlabError::not_found("card not found or no access"));
    };

    let tags: Vec<(String,)> = sqlx::query_as(
        "SELECT t.title FROM taggings tg JOIN tags t ON t.id = tg.tag_id WHERE tg.card_id = ? ORDER BY t.title ASC",
    )
    .bind(&card_id)
    .fetch_all(ctx.db.pool())
    .await?;

    let assignees: Vec<AssigneeItem> = sqlx::query_as(
        "SELECT u.id, u.handle, u.name FROM assignments asg JOIN users u ON u.id = asg.assignee_id WHERE asg.card_id = ? ORDER BY u.name ASC",
    )
    .bind(&card_id)
    .fetch_all(ctx.db.pool())
    .await?;

    let steps: Vec<StepItem> = sqlx::query_as(
        "SELECT id, content, completed, position FROM steps WHERE card_id = ? ORDER BY position ASC, created_at ASC",
    )
    .bind(&card_id)
    .fetch_all(ctx.db.pool())
    .await?;

    let comments: Vec<CommentItem> = sqlx::query_as(
        "SELECT cm.id, u.name AS author_name, cm.body, cm.is_system, cm.created_at
         FROM comments cm
         LEFT JOIN users u ON u.id = cm.creator_id
         WHERE cm.card_id = ?
         ORDER BY cm.created_at ASC",
    )
    .bind(&card_id)
    .fetch_all(ctx.db.pool())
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
