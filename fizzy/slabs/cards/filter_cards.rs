use axum::{extract::State, http::HeaderMap, Json};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/api/cards", handle)
        .name("cards.filter_cards")
        .summary("Multi-dimensional raw SQL card filter (replaces Fizzy Filter model: board, column, status, assignee, tag, golden, FTS5 search, sort)")
}

#[derive(Debug, Deserialize)]
pub struct Params {
    pub board_id: Option<String>,
    pub column_id: Option<String>,
    /// open (default) | closed | not_now | awaiting_triage | all
    #[serde(default = "default_state")]
    pub state: String,
    pub assignee_id: Option<String>,
    pub tag: Option<String>,
    pub golden: Option<bool>,
    pub pinned: Option<bool>,
    pub q: Option<String>,
    /// latest (default) | newest | oldest
    #[serde(default = "default_sort")]
    pub sort: String,
    #[serde(default = "default_limit")]
    pub limit: i64,
}

fn default_state() -> String {
    "open".to_string()
}

fn default_sort() -> String {
    "latest".to_string()
}

fn default_limit() -> i64 {
    100
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct CardSummary {
    pub id: String,
    pub board_id: String,
    pub column_id: Option<String>,
    pub number: i64,
    pub title: String,
    pub description: String,
    pub due_on: Option<String>,
    pub is_closed: bool,
    pub is_not_now: bool,
    pub is_golden: bool,
    pub is_pinned: bool,
    pub steps_total: i64,
    pub steps_done: i64,
    pub comments_count: i64,
    pub last_active_at: String,
    pub created_at: String,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub cards: Vec<CardSummary>,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    headers: HeaderMap,
    SlabQuery(params): SlabQuery<Params>,
) -> SlabResult<Json<Output>> {
    let principal = ctx.auth.require_auth(&jar, &headers).await?;
    let limit = params.limit.clamp(1, 200);

    // Dynamic composable raw SQL via sqlx::QueryBuilder — zero ORM, 100% parameterized
    let mut qb: QueryBuilder<sqlx::Sqlite> = QueryBuilder::new(
        "SELECT
            c.id,
            c.board_id,
            c.column_id,
            c.number,
            c.title,
            c.description,
            c.due_on,
            (cl.id IS NOT NULL) AS is_closed,
            (nn.id IS NOT NULL) AS is_not_now,
            (g.id IS NOT NULL) AS is_golden,
            (p.id IS NOT NULL) AS is_pinned,
            (SELECT COUNT(*) FROM steps s WHERE s.card_id = c.id) AS steps_total,
            (SELECT COUNT(*) FROM steps s WHERE s.card_id = c.id AND s.completed = 1) AS steps_done,
            (SELECT COUNT(*) FROM comments cm WHERE cm.card_id = c.id AND cm.is_system = 0) AS comments_count,
            c.last_active_at,
            c.created_at
         FROM cards c
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ",
    );
    qb.push_bind(&principal.user_id);
    qb.push(
        " LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
          LEFT JOIN closures cl ON cl.card_id = c.id
          LEFT JOIN card_not_nows nn ON nn.card_id = c.id
          LEFT JOIN card_goldnesses g ON g.card_id = c.id
          LEFT JOIN pins p ON p.card_id = c.id AND p.user_id = ",
    );
    qb.push_bind(&principal.user_id);
    qb.push(
        " WHERE c.status = 'published' AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    );

    match params.state.as_str() {
        "open" => qb.push(" AND cl.id IS NULL AND nn.id IS NULL"),
        "closed" => qb.push(" AND cl.id IS NOT NULL"),
        "not_now" => qb.push(" AND cl.id IS NULL AND nn.id IS NOT NULL"),
        "awaiting_triage" => {
            qb.push(" AND cl.id IS NULL AND nn.id IS NULL AND c.column_id IS NULL")
        }
        "all" => &mut qb,
        _ => {
            return Err(SlabError::validation(
                "state",
                "must be open, closed, not_now, awaiting_triage, or all",
            ))
        }
    };

    if let Some(board_id) = params
        .board_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        qb.push(" AND c.board_id = ");
        qb.push_bind(board_id);
    }

    if let Some(column_id) = params
        .column_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        qb.push(" AND c.column_id = ");
        qb.push_bind(column_id);
    }

    if let Some(assignee_id) = params
        .assignee_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if assignee_id == "unassigned" {
            qb.push(" AND NOT EXISTS (SELECT 1 FROM assignments asg WHERE asg.card_id = c.id)");
        } else {
            qb.push(" AND EXISTS (SELECT 1 FROM assignments asg WHERE asg.card_id = c.id AND asg.assignee_id = ");
            qb.push_bind(assignee_id);
            qb.push(")");
        }
    }

    if let Some(tag) = params
        .tag
        .as_deref()
        .map(|s| s.trim().trim_start_matches('#').trim())
        .filter(|s| !s.is_empty())
    {
        qb.push(
            " AND EXISTS (
                SELECT 1 FROM taggings tg
                JOIN tags t ON t.id = tg.tag_id
                WHERE tg.card_id = c.id AND lower(t.title) = lower(",
        );
        qb.push_bind(tag);
        qb.push("))");
    }

    match params.golden {
        Some(true) => {
            qb.push(" AND g.id IS NOT NULL");
        }
        Some(false) => {
            qb.push(" AND g.id IS NULL");
        }
        None => {}
    }

    match params.pinned {
        Some(true) => {
            qb.push(" AND p.id IS NOT NULL");
        }
        Some(false) => {
            qb.push(" AND p.id IS NULL");
        }
        None => {}
    }

    if let Some(raw_q) = params.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(fts) = slabs::db::fts5_query(raw_q) {
            qb.push(" AND c.id IN (SELECT card_id FROM cards_fts WHERE cards_fts MATCH ");
            qb.push_bind(fts);
            qb.push(")");
        } else {
            return Ok(Json(Output { cards: Vec::new() }));
        }
    }

    match params.sort.as_str() {
        "newest" => qb.push(" ORDER BY c.created_at DESC, c.id DESC"),
        "oldest" => qb.push(" ORDER BY c.created_at ASC, c.id ASC"),
        _ => qb.push(" ORDER BY c.last_active_at DESC, c.id DESC"),
    };

    qb.push(" LIMIT ");
    qb.push_bind(limit);

    let cards: Vec<CardSummary> = qb.build_query_as().fetch_all(ctx.db.reader()).await?;
    Ok(Json(Output { cards }))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn filters_by_state_tag_flags_and_fts5_and_rejects_bad_state() {
        let app = crate::test_app().await;

        assert_eq!(app.get("/api/cards").await.status, StatusCode::UNAUTHORIZED);

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "filter@example.com" }),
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
                &json!({ "email": "filter@example.com", "code": code, "name": "Filter" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let board_id = auth_res.json::<Value>()["default_board_id"]
            .as_str()
            .unwrap()
            .to_string();

        let bad_state = app.get_with_cookie("/api/cards?state=bogus", &cookie).await;
        assert_eq!(bad_state.status, StatusCode::UNPROCESSABLE_ENTITY);

        let c1: Value = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/cards"),
                &cookie,
                &json!({ "title": "Alpha quantum parser" }),
            )
            .await
            .json();
        let c1_id = c1["id"].as_str().unwrap();

        let c2: Value = app
            .post_json_with_cookie(
                &format!("/api/boards/{board_id}/cards"),
                &cookie,
                &json!({ "title": "Beta closed task" }),
            )
            .await
            .json();
        let c2_id = c2["id"].as_str().unwrap();

        app.post_json_with_cookie(
            &format!("/api/cards/{c1_id}/tags"),
            &cookie,
            &json!({ "title": "priority" }),
        )
        .await;
        app.post_empty_with_cookie(&format!("/api/cards/{c1_id}/goldness"), &cookie)
            .await;
        app.post_empty_with_cookie(&format!("/api/cards/{c2_id}/closure"), &cookie)
            .await;

        let open: Value = app
            .get_with_cookie(
                "/api/cards?state=open&tag=%23priority&golden=true&assignee_id=unassigned&q=quantum",
                &cookie,
            )
            .await
            .json();
        let open_cards = open["cards"].as_array().unwrap();
        assert_eq!(open_cards.len(), 1);
        assert_eq!(open_cards[0]["id"], c1_id);

        // golden=false excludes golden cards
        let non_golden: Value = app
            .get_with_cookie("/api/cards?state=open&golden=false", &cookie)
            .await
            .json();
        assert!(non_golden["cards"].as_array().unwrap().is_empty());

        // punctuation-only and quote-only q return no matches instead of falling back to all cards
        let punct: Value = app
            .get_with_cookie("/api/cards?state=open&q=!!!", &cookie)
            .await
            .json();
        assert!(punct["cards"].as_array().unwrap().is_empty());

        let quotes: Value = app
            .get_with_cookie("/api/cards?state=open&q=%22%22%22", &cookie)
            .await
            .json();
        assert!(quotes["cards"].as_array().unwrap().is_empty());

        // empty optional query parameters are ignored rather than matching empty strings
        let empty_params: Value = app
            .get_with_cookie("/api/cards?state=open&tag=&board_id=", &cookie)
            .await
            .json();
        assert_eq!(empty_params["cards"].as_array().unwrap().len(), 1);

        let closed: Value = app
            .get_with_cookie("/api/cards?state=closed", &cookie)
            .await
            .json();
        let closed_cards = closed["cards"].as_array().unwrap();
        assert_eq!(closed_cards.len(), 1);
        assert_eq!(closed_cards[0]["id"], c2_id);
    }

    #[tokio::test]
    async fn board_cards_query_uses_index() {
        let app = crate::test_app().await;
        let plan = app
            .ctx
            .db
            .explain_query_plan(
                "SELECT id, title FROM cards WHERE board_id = ? ORDER BY last_active_at DESC LIMIT ?",
            )
            .await
            .unwrap();
        assert!(
            plan.iter().any(|step| step.contains("USING INDEX")),
            "expected indexed lookup for board cards, got: {plan:?}"
        );
    }
}
