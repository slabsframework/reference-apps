use axum::extract::State;
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;
use std::collections::HashMap;

use crate::discovered_slabs::_layout;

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
    user_id: Option<String>,
    author_name: String,
    body: String,
    attachment_blob_id: Option<String>,
    created_at: String,
}

#[derive(sqlx::FromRow)]
struct BoostRow {
    message_id: String,
    emoji: String,
    count: i64,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    SlabQuery(params): SlabQuery<Params>,
) -> SlabResult<Markup> {
    let session = ctx.auth.require_session(&jar).await?;
    let q = params.q.as_deref().unwrap_or("").trim();

    let is_search = !q.is_empty();
    let mut room_intro: Option<(String, String)> = None;

    let rows: Vec<Row> = if is_search {
        if let Some(fts) = slabs::db::fts5_query(q) {
            // slabs:allow-scan: FTS5 virtual table MATCH reports SCAN VIRTUAL TABLE INDEX in EXPLAIN QUERY PLAN
            sqlx::query_as(
                "SELECT m.id, m.user_id, m.author_name, m.body, m.attachment_blob_id, m.created_at
                 FROM messages_fts fts
                 JOIN messages m ON m.id = fts.message_id
                 JOIN rooms r ON r.id = m.room_id
                 JOIN users u ON u.id = ?
                 LEFT JOIN memberships mem ON mem.room_id = m.room_id AND mem.user_id = u.id
                 WHERE r.account_id = u.account_id
                   AND (r.kind = 'open' OR mem.id IS NOT NULL)
                   AND messages_fts MATCH ?
                 ORDER BY bm25(messages_fts), m.created_at DESC
                 LIMIT 30",
            )
            .bind(&session.user_id)
            .bind(&fts)
            .fetch_all(ctx.db.reader())
            .await?
        } else {
            Vec::new()
        }
    } else {
        let allowed: Option<(String, String)> = sqlx::query_as(
            "SELECT r.name, r.kind
             FROM rooms r
             JOIN users u ON u.id = ?
             LEFT JOIN memberships m ON m.room_id = r.id AND m.user_id = u.id
             WHERE r.id = ?
               AND r.account_id = u.account_id
               AND (r.kind = 'open' OR m.id IS NOT NULL)",
        )
        .bind(&session.user_id)
        .bind(&params.room_id)
        .fetch_optional(ctx.db.reader())
        .await?;

        let Some((room_name, room_kind)) = allowed else {
            return Err(SlabError::forbidden("no access to this room"));
        };
        room_intro = Some((room_name, room_kind));

        let mut r: Vec<Row> = sqlx::query_as(
            "SELECT id, user_id, author_name, body, attachment_blob_id, created_at
             FROM messages
             WHERE room_id = ?
             ORDER BY created_at DESC, id DESC
             LIMIT 50",
        )
        .bind(&params.room_id)
        .fetch_all(ctx.db.reader())
        .await?;
        r.reverse();
        r
    };

    let boost_rows: Vec<BoostRow> = if rows.is_empty() {
        Vec::new()
    } else {
        let mut qb: QueryBuilder<sqlx::Sqlite> = QueryBuilder::new(
            "SELECT message_id, emoji, COUNT(*) AS count FROM boosts WHERE message_id IN (",
        );
        let mut separated = qb.separated(", ");
        for msg in &rows {
            separated.push_bind(&msg.id);
        }
        separated.push_unseparated(") GROUP BY message_id, emoji ORDER BY emoji ASC");
        qb.build_query_as::<BoostRow>()
            .fetch_all(ctx.db.reader())
            .await?
    };

    let mut boosts_by_msg: HashMap<String, Vec<(String, i64)>> = HashMap::new();
    for b in boost_rows {
        boosts_by_msg
            .entry(b.message_id)
            .or_default()
            .push((b.emoji, b.count));
    }

    let mut rendered: Vec<Markup> = Vec::with_capacity(rows.len());
    let mut prev_day: Option<&str> = None;
    let mut prev_author: Option<&str> = None;

    for m in &rows {
        let cur_day = _layout::day_key(&m.created_at);
        let day_changed = !is_search && cur_day.is_some() && cur_day != prev_day;
        let day_label = day_changed
            .then(|| cur_day.map(_layout::format_day_label))
            .flatten();
        let author_key = m.user_id.as_deref().unwrap_or(m.author_name.as_str());
        let is_threaded = !is_search && !day_changed && prev_author == Some(author_key);
        let is_me = m.user_id.as_deref() == Some(session.user_id.as_str());
        let msg_boosts = boosts_by_msg.get(&m.id).map(Vec::as_slice).unwrap_or(&[]);

        rendered.push(_layout::render_message(&_layout::MessageView {
            id: &m.id,
            author_id: m.user_id.as_deref(),
            author_name: &m.author_name,
            body: &m.body,
            created_at: &m.created_at,
            attachment_blob_id: m.attachment_blob_id.as_deref(),
            boosts: Some(msg_boosts),
            is_me,
            is_threaded,
            day_separator: day_label.as_deref(),
        }));

        if cur_day.is_some() {
            prev_day = cur_day;
        }
        prev_author = Some(author_key);
    }

    Ok(maud! {
        @if let Some((room_name, room_kind)) = room_intro {
            @let room_kind_label = match room_kind.as_str() {
                "closed" => "Private room",
                "direct" => "Direct conversation",
                _ => "Open room",
            };
            div class="cf-room-intro" {
                p class="cf-room-intro-title" {
                    (room_kind_label) " · " (room_name)
                }
                p class="cf-room-intro-sub" {
                    "Messages stream live over SSE. Mention teammates with @handle or react with emoji boosts."
                }
            }
        }
        @if is_search {
            div class="cf-search-banner" {
                span { "Search results for \"" (q) "\"" }
                span class="font-mono text-xs" { (rows.len()) " found" }
            }
        }
        @if is_search && rows.is_empty() {
            div class="py-8 text-center text-sm text-muted-foreground" {
                "No messages matched \"" (q) "\"."
            }
        }
        @for msg_markup in &rendered {
            (msg_markup)
        }
    })
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn empty_search_query_blocks_idor_on_closed_room() {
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
        let admin_cookie = setup_res.session_cookie().unwrap();
        let setup: Value = setup_res.json();
        let join_code = setup["join_code"].as_str().unwrap();

        let closed_room: Value = app
            .post_json_with_cookie(
                "/api/rooms",
                &admin_cookie,
                &json!({ "name": "Executive", "kind": "closed" }),
            )
            .await
            .json();
        let closed_room_id = closed_room["id"].as_str().unwrap();

        let post_res = app
            .post_json_with_cookie(
                &format!("/api/rooms/{closed_room_id}/messages"),
                &admin_cookie,
                &json!({ "body": "Q4 confidential acquisition" }),
            )
            .await;
        assert_eq!(post_res.status, StatusCode::CREATED);

        let bob_res = app
            .post_json(
                "/api/auth/sign-up",
                &json!({
                    "join_code": join_code,
                    "name": "Bob",
                    "handle": "bob",
                    "email": "bob@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let bob_cookie = bob_res.session_cookie().unwrap();

        // Bob tries to read the closed room via empty-query fallback on /web/search
        let idor_res = app
            .get_with_cookie(
                &format!("/web/search?room_id={closed_room_id}"),
                &bob_cookie,
            )
            .await;
        assert_eq!(idor_res.status, StatusCode::FORBIDDEN);
        assert!(!idor_res.text().contains("confidential acquisition"));

        // Alice (member of closed room) can still load messages via empty query and keeps room intro
        let ok_res = app
            .get_with_cookie(
                &format!("/web/search?room_id={closed_room_id}"),
                &admin_cookie,
            )
            .await;
        assert_eq!(ok_res.status, StatusCode::OK);
        let ok_html = ok_res.text();
        assert!(ok_html.contains("cf-room-intro"));
        assert!(ok_html.contains("Private room · Executive"));
        assert!(ok_html.contains("Q4 confidential acquisition"));

        // Punctuation-only query must return zero matches, never fall back to full room history.
        let punct_res = app
            .get_with_cookie(
                &format!("/web/search?room_id={closed_room_id}&q=%3F%3F%3F"),
                &admin_cookie,
            )
            .await;
        assert_eq!(punct_res.status, StatusCode::OK);
        let punct_html = punct_res.text();
        assert!(punct_html.contains("0 found"));
        assert!(punct_html.contains("No messages matched"));
        assert!(!punct_html.contains("Q4 confidential acquisition"));

        // Quote-only query (fts5_query == None) must also return zero matches, never full room history.
        let quotes_res = app
            .get_with_cookie(
                &format!("/web/search?room_id={closed_room_id}&q=%22%22%22"),
                &admin_cookie,
            )
            .await;
        assert_eq!(quotes_res.status, StatusCode::OK);
        let quotes_html = quotes_res.text();
        assert!(quotes_html.contains("0 found"));
        assert!(quotes_html.contains("No messages matched"));
        assert!(!quotes_html.contains("Q4 confidential acquisition"));
    }
}
