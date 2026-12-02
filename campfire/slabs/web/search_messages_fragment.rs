use axum::extract::{Query, State};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/web/search", handle)
        .name("web.search_messages_fragment")
        .summary("HTMX live FTS5 search returning server-rendered message cards for #feed")
}

#[derive(Debug, Deserialize)]
pub struct Params {
    pub q: Option<String>,
    pub room_id: String,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: String,
    author_name: String,
    body: String,
    created_at: String,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Query(params): Query<Params>,
) -> SlabResult<Markup> {
    let session = ctx.auth.require_session(&jar).await?;
    let q = params.q.as_deref().unwrap_or("").trim();

    let rows: Vec<Row> = if let Some(fts) = slabs::db::fts5_query(q) {
        sqlx::query_as(
            "SELECT m.id, m.author_name, m.body, m.created_at
             FROM messages_fts fts
             JOIN messages m ON m.id = fts.message_id
             JOIN memberships mem ON mem.room_id = m.room_id AND mem.user_id = ?
             WHERE messages_fts MATCH ?
             ORDER BY bm25(messages_fts), m.created_at DESC
             LIMIT 30",
        )
        .bind(&session.user_id)
        .bind(&fts)
        .fetch_all(ctx.db.pool())
        .await?
    } else {
        let mut r: Vec<Row> = sqlx::query_as(
            "SELECT id, author_name, body, created_at
             FROM messages
             WHERE room_id = ?
             ORDER BY created_at DESC, id DESC
             LIMIT 50",
        )
        .bind(&params.room_id)
        .fetch_all(ctx.db.pool())
        .await?;
        r.reverse();
        r
    };

    Ok(maud! {
        @if !q.is_empty() {
            div class="text-xs text-muted-foreground" {
                "Search results for \"" (q) "\" (" (rows.len()) ")"
            }
        }
        @for m in &rows {
            article id=(format!("msg-{}", m.id)) class="card p-3.5 space-y-1.5" {
                div class="flex items-baseline justify-between gap-2 text-xs" {
                    strong class="text-sm font-medium text-foreground" { (m.author_name) }
                    span class="text-muted-foreground" { (m.created_at) }
                }
                p class="text-sm leading-relaxed" { (m.body) }
            }
        }
    })
}
