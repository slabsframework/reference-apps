use axum::{extract::State, http::HeaderMap, Json};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/search", handle)
        .name("search.search_books")
        .summary("Full-text search across books or a single book via SQLite FTS5, enforcing book visibility and access")
        .public()
}

#[derive(Debug, Deserialize)]
pub struct Params {
    pub q: String,
    pub book_id: Option<String>,
    #[serde(default = "default_limit")]
    pub limit: i64,
}

fn default_limit() -> i64 {
    30
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct SearchHit {
    pub leaf_id: String,
    pub book_id: String,
    pub book_title: String,
    pub book_slug: String,
    pub kind: String,
    pub title: String,
    pub slug: String,
    pub snippet: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub query: String,
    pub results: Vec<SearchHit>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    SlabQuery(params): SlabQuery<Params>,
) -> SlabResult<Json<Output>> {
    let principal = ctx.auth.optional_auth(&jar, &headers).await?;
    let raw_query = params.q.trim();
    if raw_query.is_empty() {
        return Ok(Json(Output {
            query: String::new(),
            results: vec![],
        }));
    }

    let Some(fts_expr) = slabs::db::fts5_query(raw_query) else {
        return Ok(Json(Output {
            query: raw_query.to_string(),
            results: vec![],
        }));
    };

    let limit = params.limit.clamp(1, 100);

    let mut qb: QueryBuilder<sqlx::Sqlite> = QueryBuilder::new(
        "SELECT l.id AS leaf_id,
                b.id AS book_id,
                b.title AS book_title,
                b.slug AS book_slug,
                l.kind,
                l.title,
                l.slug,
                snippet(leaf_search_index, 3, '', '', '...', 24) AS snippet
         FROM leaf_search_index
         JOIN leaves l ON l.id = leaf_search_index.leaf_id
         JOIN books b ON b.id = l.book_id
         WHERE leaf_search_index MATCH ",
    );
    qb.push_bind(&fts_expr);
    qb.push(" AND l.status = 'active'");

    if let Some(book_id) = params.book_id.as_deref().filter(|s| !s.trim().is_empty()) {
        qb.push(" AND b.id = ");
        qb.push_bind(book_id.trim());
    }

    match &principal {
        Some(p) if p.role == "admin" => {}
        Some(p) => {
            qb.push(" AND (b.published = 1 OR b.everyone_access = 1 OR EXISTS (SELECT 1 FROM accesses a WHERE a.book_id = b.id AND a.user_id = ");
            qb.push_bind(&p.user_id);
            qb.push("))");
        }
        None => {
            qb.push(" AND b.published = 1");
        }
    }

    qb.push(" ORDER BY bm25(leaf_search_index), l.updated_at DESC LIMIT ");
    qb.push_bind(limit);

    let mut results: Vec<SearchHit> = qb
        .build_query_as::<SearchHit>()
        .fetch_all(ctx.db.reader())
        .await?;

    for hit in &mut results {
        hit.snippet = html::markdown_to_plain_text(&hit.snippet);
    }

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
    async fn search_respects_published_visibility_and_book_scope() {
        let app = crate::test_app().await;

        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Press",
                    "admin_name": "Ada",
                    "admin_email": "ada@example.com",
                    "password": "password123"
                }),
            )
            .await;
        let admin_cookie = setup.session_cookie().unwrap();

        let public_book: Value = app
            .post_json_with_cookie(
                "/api/books",
                &admin_cookie,
                &json!({ "title": "Public Handbook", "published": true }),
            )
            .await
            .json();
        let private_book: Value = app
            .post_json_with_cookie(
                "/api/books",
                &admin_cookie,
                &json!({ "title": "Secret Roadmap", "published": false }),
            )
            .await
            .json();

        app.post_json_with_cookie(
            &format!("/api/books/{}/pages", public_book["id"].as_str().unwrap()),
            &admin_cookie,
            &json!({
                "title": "Architecture",
                "body": "## Overview\n\nUse **SQLite WAL** with `BEGIN IMMEDIATE` and [Slabs docs](https://slabsframework.github.io/slabs/docs/)."
            }),
        )
        .await;
        app.post_json_with_cookie(
            &format!("/api/books/{}/pages", private_book["id"].as_str().unwrap()),
            &admin_cookie,
            &json!({ "title": "Confidential", "body": "SQLite WAL secret launch plan" }),
        )
        .await;

        let guest_res = app.get("/api/search?q=SQLite+WAL").await;
        assert_eq!(guest_res.status, StatusCode::OK);
        let guest_body: Value = guest_res.json();
        assert_eq!(guest_body["results"].as_array().unwrap().len(), 1);
        assert_eq!(guest_body["results"][0]["title"], "Architecture");
        let snippet = guest_body["results"][0]["snippet"].as_str().unwrap();
        assert!(snippet.contains("SQLite WAL"));
        assert!(!snippet.contains("**"));
        assert!(!snippet.contains('`'));
        assert!(!snippet.contains("##"));
        assert!(!snippet.contains("https://slabsframework.github.io"));

        let admin_res = app
            .get_with_cookie("/api/search?q=SQLite+WAL", &admin_cookie)
            .await;
        let admin_body: Value = admin_res.json();
        assert_eq!(admin_body["results"].as_array().unwrap().len(), 2);

        // Quote-only search yields no FTS5 terms and returns zero results instead of unfiltered rows
        let quote_only_res = app
            .get_with_cookie("/api/search?q=%22%22%22", &admin_cookie)
            .await;
        assert_eq!(quote_only_res.status, StatusCode::OK);
        let quote_only_body: Value = quote_only_res.json();
        assert_eq!(quote_only_body["results"].as_array().unwrap().len(), 0);
    }
}
