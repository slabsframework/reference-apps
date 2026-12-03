use axum::{
    extract::{Query, State},
    http::HeaderMap,
    Json,
};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/events", handle)
        .name("events.list_events")
        .summary("List the chronological activity event timeline across accessible boards")
}

#[derive(Debug, Deserialize)]
pub struct Params {
    pub board_id: Option<String>,
    #[serde(default = "default_limit")]
    pub limit: i64,
}

fn default_limit() -> i64 {
    50
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct EventItem {
    pub id: String,
    pub board_id: String,
    pub card_id: Option<String>,
    pub creator_name: Option<String>,
    pub action: String,
    pub particulars_json: String,
    pub created_at: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub events: Vec<EventItem>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    Query(params): Query<Params>,
) -> SlabResult<Json<Output>> {
    let principal = ctx.auth.require_auth(&jar, &headers).await?;
    let limit = params.limit.clamp(1, 200);

    let mut qb: QueryBuilder<'_, sqlx::Sqlite> = QueryBuilder::new(
        "SELECT e.id, e.board_id, e.card_id, u.name AS creator_name,
                e.action, e.particulars_json, e.created_at
         FROM events e
         JOIN boards b ON b.id = e.board_id
         JOIN users cu ON cu.id = ",
    );
    qb.push_bind(&principal.user_id);
    qb.push(
        " LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = cu.id
          LEFT JOIN users u ON u.id = e.creator_id
          WHERE b.account_id = cu.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    );

    if let Some(board_id) = &params.board_id {
        qb.push(" AND e.board_id = ");
        qb.push_bind(board_id);
    }

    qb.push(" ORDER BY e.created_at DESC, e.id DESC LIMIT ");
    qb.push_bind(limit);

    let events: Vec<EventItem> = qb.build_query_as().fetch_all(ctx.db.pool()).await?;
    Ok(Json(Output { events }))
}
