use axum::{extract::State, Json};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/messages/search", handle)
        .name("messages.search_messages")
        .summary("Full-text search across accessible rooms using SQLite FTS5 raw SQL")
}

#[derive(Debug, Deserialize)]
pub struct Params {
    pub q: String,
    #[serde(default = "default_limit")]
    pub limit: i64,
}

fn default_limit() -> i64 {
    30
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct SearchHit {
    pub id: String,
    pub room_id: String,
    pub author_name: String,
    pub body: String,
    pub created_at: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub query: String,
    pub results: Vec<SearchHit>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    SlabQuery(params): SlabQuery<Params>,
) -> SlabResult<Json<Output>> {
    let session = ctx.auth.require_session(&jar).await?;
    let raw_query = params.q.trim();
    if raw_query.is_empty() {
        return Ok(Json(Output {
            query: String::new(),
            results: vec![],
        }));
    }

    let Some(fts_query) = slabs::db::fts5_query(raw_query) else {
        return Ok(Json(Output {
            query: raw_query.to_string(),
            results: vec![],
        }));
    };

    let limit = params.limit.clamp(1, 100);

    // slabs:allow-scan: FTS5 virtual table MATCH reports SCAN VIRTUAL TABLE INDEX in EXPLAIN QUERY PLAN
    let results: Vec<SearchHit> = sqlx::query_as(
        "SELECT m.id, m.room_id, m.author_name, m.body, m.created_at
         FROM messages_fts fts
         JOIN messages m ON m.id = fts.message_id
         JOIN rooms r ON r.id = m.room_id
         JOIN users u ON u.id = ?
         LEFT JOIN memberships mem ON mem.room_id = m.room_id AND mem.user_id = u.id
         WHERE r.account_id = u.account_id
           AND (r.kind = 'open' OR mem.id IS NOT NULL)
           AND messages_fts MATCH ?
         ORDER BY bm25(messages_fts), m.created_at DESC
         LIMIT ?",
    )
    .bind(&session.user_id)
    .bind(&fts_query)
    .bind(limit)
    .fetch_all(ctx.db.reader())
    .await?;

    Ok(Json(Output {
        query: raw_query.to_string(),
        results,
    }))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn fts5_search_finds_matching_messages_in_joined_rooms() {
        let app = crate::test_app().await;

        let setup_res = app
            .post_json(
                "/api/setup",
                &json!({
                    "account_name": "Acme",
                    "admin_name": "Alice",
                    "admin_handle": "alice",
                    "admin_email": "alice@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let cookie = setup_res.session_cookie().unwrap();
        let setup: Value = setup_res.json();
        let room_id = setup["general_room_id"].as_str().unwrap();

        app.post_json_with_cookie(
            &format!("/api/rooms/{room_id}/messages"),
            &cookie,
            &json!({ "body": "Transaction scripts with raw SQLite FTS5 rock" }),
        )
        .await;
        app.post_json_with_cookie(
            &format!("/api/rooms/{room_id}/messages"),
            &cookie,
            &json!({ "body": "Lunch at noon" }),
        )
        .await;

        let res = app
            .get_with_cookie("/api/messages/search?q=SQLite+FTS5", &cookie)
            .await;
        assert_eq!(res.status, StatusCode::OK);
        let body: Value = res.json();
        let hits = body["results"].as_array().unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0]["body"]
            .as_str()
            .unwrap()
            .contains("Transaction scripts"));

        // Punctuation-only query echoes the query string and returns zero results.
        let punct = app
            .get_with_cookie("/api/messages/search?q=%3F%3F%3F", &cookie)
            .await;
        assert_eq!(punct.status, StatusCode::OK);
        let punct_body: Value = punct.json();
        assert_eq!(punct_body["query"], "???");
        assert!(punct_body["results"].as_array().unwrap().is_empty());

        // Quote-only query returns None from fts5_query, echoes the query, and returns zero results.
        let quotes = app
            .get_with_cookie("/api/messages/search?q=%22%22%22", &cookie)
            .await;
        assert_eq!(quotes.status, StatusCode::OK);
        let quotes_body: Value = quotes.json();
        assert_eq!(quotes_body["query"], "\"\"\"");
        assert!(quotes_body["results"].as_array().unwrap().is_empty());
    }
}
