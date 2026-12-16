use axum::extract::{Path, State};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use slabs::prelude::*;

use crate::discovered_slabs::_board_ui::{
    render_board_columns_stage, render_filtered_grid, CardSummary, ColInfo,
};

pub fn slab() -> SlabDef {
    SlabDef::get("/web/boards/{board_id}/cards", handle)
        .name("web.filter_board_fragment")
        .summary(
            "HTMX live Kanban filter (state, tag, FTS5 q) returning server-rendered columns HTML",
        )
}

#[derive(Debug, Deserialize)]
pub struct Params {
    #[serde(default = "default_state")]
    pub state: String,
    pub q: Option<String>,
    pub tag: Option<String>,
}

fn default_state() -> String {
    "open".to_string()
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(board_id): Path<String>,
    SlabQuery(params): SlabQuery<Params>,
) -> SlabResult<Markup> {
    let session = ctx.auth.require_session(&jar).await?;

    // Verify board access BEFORE querying columns or cards
    let allowed: Option<(String, String)> = sqlx::query_as(
        "SELECT b.account_id, b.name FROM boards b
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE b.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&session.user_id)
    .bind(&board_id)
    .fetch_optional(ctx.db.reader())
    .await?;

    let Some((account_id, board_name)) = allowed else {
        return Err(SlabError::forbidden("board not found or no access"));
    };

    let columns: Vec<ColInfo> = sqlx::query_as(
        "SELECT id, name, color FROM columns WHERE board_id = ? AND account_id = ? ORDER BY position ASC, created_at ASC",
    )
    .bind(&board_id)
    .bind(&account_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let tag_filter = params
        .tag
        .as_deref()
        .map(|s| s.trim().trim_start_matches('#').trim())
        .filter(|s| !s.is_empty());
    let raw_q = params.q.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let fts_filter = raw_q.and_then(slabs::db::fts5_query);

    // Unfiltered active board -> render full 3-zone Fizzy stage (Not Now | Maybe? | Columns | Done)
    if params.state == "open" && tag_filter.is_none() && raw_q.is_none() {
        let all_cards: Vec<CardSummary> = sqlx::query_as(
            "SELECT c.id, c.column_id, c.number, c.title,
                    cu.name AS creator_name,
                    c.created_at, c.last_active_at,
                    COALESCE((SELECT GROUP_CONCAT(t.title, ', ') FROM taggings tg JOIN tags t ON t.id = tg.tag_id WHERE tg.card_id = c.id), '') AS tags_csv,
                    COALESCE((SELECT GROUP_CONCAT(au.name, ', ') FROM assignments asg JOIN users au ON au.id = asg.assignee_id WHERE asg.card_id = c.id), '') AS assignees_csv,
                    (g.id IS NOT NULL) AS is_golden,
                    (cl.id IS NOT NULL) AS is_closed,
                    cl.created_at AS closed_at,
                    clu.name AS closed_by_name,
                    (nn.id IS NOT NULL) AS is_postponed,
                    nn.created_at AS postponed_at,
                    nnu.name AS postponed_by_name,
                    (SELECT COUNT(*) FROM steps s WHERE s.card_id = c.id) AS steps_total,
                    (SELECT COUNT(*) FROM steps s WHERE s.card_id = c.id AND s.completed = 1) AS steps_done,
                    (SELECT COUNT(*) FROM comments cm WHERE cm.card_id = c.id AND cm.is_system = 0) AS comments_count
             FROM cards c
             LEFT JOIN users cu ON cu.id = c.creator_id
             LEFT JOIN closures cl ON cl.card_id = c.id
             LEFT JOIN users clu ON clu.id = cl.user_id
             LEFT JOIN card_not_nows nn ON nn.card_id = c.id
             LEFT JOIN users nnu ON nnu.id = nn.user_id
             LEFT JOIN card_goldnesses g ON g.card_id = c.id
             WHERE c.board_id = ? AND c.account_id = ? AND c.status = 'published'
             ORDER BY c.last_active_at DESC, c.id DESC",
        )
        .bind(&board_id)
        .bind(&account_id)
        .fetch_all(ctx.db.reader())
        .await?;

        let mut open_cards = Vec::new();
        let mut not_now_cards = Vec::new();
        let mut closed_cards = Vec::new();
        for card in all_cards {
            if card.is_closed {
                closed_cards.push(card);
            } else if card.is_postponed {
                not_now_cards.push(card);
            } else {
                open_cards.push(card);
            }
        }

        return Ok(render_board_columns_stage(
            &board_id,
            &board_name,
            &columns,
            &open_cards,
            &not_now_cards,
            &closed_cards,
        ));
    }

    let mut qb: QueryBuilder<sqlx::Sqlite> = QueryBuilder::new(
        "SELECT c.id, c.column_id, c.number, c.title,
                cu.name AS creator_name,
                c.created_at, c.last_active_at,
                COALESCE((SELECT GROUP_CONCAT(t.title, ', ') FROM taggings tg JOIN tags t ON t.id = tg.tag_id WHERE tg.card_id = c.id), '') AS tags_csv,
                COALESCE((SELECT GROUP_CONCAT(au.name, ', ') FROM assignments asg JOIN users au ON au.id = asg.assignee_id WHERE asg.card_id = c.id), '') AS assignees_csv,
                (g.id IS NOT NULL) AS is_golden,
                (cl.id IS NOT NULL) AS is_closed,
                cl.created_at AS closed_at,
                clu.name AS closed_by_name,
                (nn.id IS NOT NULL) AS is_postponed,
                nn.created_at AS postponed_at,
                nnu.name AS postponed_by_name,
                (SELECT COUNT(*) FROM steps s WHERE s.card_id = c.id) AS steps_total,
                (SELECT COUNT(*) FROM steps s WHERE s.card_id = c.id AND s.completed = 1) AS steps_done,
                (SELECT COUNT(*) FROM comments cm WHERE cm.card_id = c.id AND cm.is_system = 0) AS comments_count
         FROM cards c
         JOIN boards b ON b.id = c.board_id
         JOIN users u ON u.id = ",
    );
    qb.push_bind(&session.user_id);
    qb.push(
        " LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
          LEFT JOIN users cu ON cu.id = c.creator_id
          LEFT JOIN closures cl ON cl.card_id = c.id
          LEFT JOIN users clu ON clu.id = cl.user_id
          LEFT JOIN card_not_nows nn ON nn.card_id = c.id
          LEFT JOIN users nnu ON nnu.id = nn.user_id
          LEFT JOIN card_goldnesses g ON g.card_id = c.id
          WHERE c.board_id = ",
    );
    qb.push_bind(&board_id);
    qb.push(
        " AND b.account_id = u.account_id AND c.status = 'published' AND (b.all_access = 1 OR a.id IS NOT NULL)",
    );

    let (heading, container_id) = match params.state.as_str() {
        "closed" => {
            qb.push(" AND cl.id IS NOT NULL");
            ("Done", "col-done-cards")
        }
        "not_now" => {
            qb.push(" AND cl.id IS NULL AND nn.id IS NOT NULL");
            ("Not Now", "col-not-now-cards")
        }
        "awaiting_triage" => {
            qb.push(" AND cl.id IS NULL AND nn.id IS NULL AND c.column_id IS NULL");
            ("Maybe? (Triage)", "col-triage-cards")
        }
        _ => {
            qb.push(" AND cl.id IS NULL AND nn.id IS NULL");
            ("Filtered Results", "col-filtered-cards")
        }
    };

    if let Some(tag) = tag_filter {
        qb.push(
            " AND EXISTS (SELECT 1 FROM taggings tg JOIN tags t ON t.id = tg.tag_id
                          WHERE tg.card_id = c.id AND lower(t.title) = lower(",
        );
        qb.push_bind(tag);
        qb.push("))");
    }

    if raw_q.is_some() && fts_filter.is_none() {
        return Ok(render_filtered_grid(
            &board_name,
            &columns,
            &[],
            heading,
            container_id,
        ));
    }

    if let Some(q) = fts_filter {
        qb.push(" AND c.id IN (SELECT card_id FROM cards_fts WHERE cards_fts MATCH ");
        qb.push_bind(q);
        qb.push(")");
    }

    qb.push(" ORDER BY c.last_active_at DESC, c.id DESC LIMIT 100");
    let cards: Vec<CardSummary> = qb.build_query_as().fetch_all(ctx.db.reader()).await?;

    Ok(render_filtered_grid(
        &board_name,
        &columns,
        &cards,
        heading,
        container_id,
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn tailwind_basecoat_htmx_alpine_board_and_sse_oob_flow() {
        let app = crate::test_app().await;

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "alice@example.com" }),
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
                &json!({ "email": "alice@example.com", "code": code, "name": "Alice" }),
            )
            .await;
        let cookie = auth_res.session_cookie().unwrap();
        let user: Value = auth_res.json();
        let board_id = user["default_board_id"].as_str().unwrap();

        // All 6 vendored UI libs serve cleanly with 200 OK
        for path in [
            "/_slabs/vendor/basecoat.min.css",
            "/_slabs/vendor/basecoat.min.js",
            "/_slabs/vendor/htmx.min.js",
            "/_slabs/vendor/htmx-ext-sse.js",
            "/_slabs/vendor/idiomorph-ext.min.js",
            "/_slabs/vendor/alpine.min.js",
        ] {
            let res = app.get(path).await;
            assert_eq!(res.status, StatusCode::OK, "expected 200 on {path}");
            if path == "/_slabs/vendor/basecoat.min.css" {
                assert!(res
                    .text()
                    .contains("@view-transition { navigation: auto; }"));
            }
        }

        // Board page includes Idiomorph morphing, native <dialog> & popover, and no inline onclick
        let page = app
            .get_with_cookie(&format!("/boards/{board_id}"), &cookie)
            .await;
        assert_eq!(page.status, StatusCode::OK);
        let page_html = page.text();
        assert!(page_html.contains("idiomorph-ext.min.js"));
        assert!(page_html.contains("hx-swap=\"morph:innerHTML\""));
        assert!(page_html.contains("<dialog id=\"card-dialog\""));
        assert!(page_html.contains("popover=\"auto\""));
        assert!(page_html.contains("hx-ext=\"sse\""));
        assert!(page_html.contains("x-data="));
        assert!(page_html.contains("basecoat.min.css"));
        for href in app.ctx.assets.stylesheet_urls() {
            assert!(page_html.contains(&href));
        }
        assert!(!page_html.contains("onclick="));

        // Create card via HTMX form -> returns & broadcasts standard hx-swap-oob HTML
        let mut rx = app.ctx.realtime.scoped(board_id).subscribe("events");
        let created = app
            .post_form_with_cookie(
                &format!("/web/boards/{board_id}/cards"),
                &cookie,
                "title=Tailwind+%3Cscript%3Ealert(1)%3C%2Fscript%3E",
            )
            .await;
        assert_eq!(created.status, StatusCode::OK);
        let oob_html = created.text();
        assert!(oob_html.contains(r##"hx-swap-oob="afterbegin:#col-triage-cards""##));
        assert!(oob_html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));

        let evt = rx.try_recv().expect("expected SSE board-oob event");
        assert_eq!(evt.event, "board-oob");

        // Live HTMX FTS5 filter returns column markup containing the matching card
        let filtered = app
            .get_with_cookie(&format!("/web/boards/{board_id}/cards?q=Tailwind"), &cookie)
            .await;
        assert_eq!(filtered.status, StatusCode::OK);
        assert!(filtered.text().contains("Tailwind &lt;script&gt;"));

        // Punctuation-only and quote-only queries return empty filtered grid rather than full board
        let punct = app
            .get_with_cookie(&format!("/web/boards/{board_id}/cards?q=!!!"), &cookie)
            .await;
        assert_eq!(punct.status, StatusCode::OK);
        assert!(punct.text().contains("No matching cards found."));

        let quotes = app
            .get_with_cookie(
                &format!("/web/boards/{board_id}/cards?q=%22%22%22"),
                &cookie,
            )
            .await;
        assert_eq!(quotes.status, StatusCode::OK);
        assert!(quotes.text().contains("No matching cards found."));
    }

    #[tokio::test]
    async fn blocks_idor_on_private_board_columns() {
        let app = crate::test_app().await;

        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "admin@example.com" }),
        )
        .await;
        let admin_code = app.sent_emails().await[0]
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let admin_res = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({ "email": "admin@example.com", "code": admin_code, "name": "Admin" }),
            )
            .await;
        let admin_cookie = admin_res.session_cookie().unwrap();
        let admin_body: Value = admin_res.json();
        let join_code = admin_body["join_code"].as_str().unwrap().to_string();

        // Create private board with a confidential column
        let priv_board: Value = app
            .post_json_with_cookie(
                "/api/boards",
                &admin_cookie,
                &json!({ "name": "M&A Confidential", "all_access": false }),
            )
            .await
            .json();
        let priv_board_id = priv_board["id"].as_str().unwrap();

        let col_res = app
            .post_json_with_cookie(
                &format!("/api/boards/{priv_board_id}/columns"),
                &admin_cookie,
                &json!({ "name": "Secret Term Sheets", "color": "#8b5cf6" }),
            )
            .await;
        assert_eq!(col_res.status, StatusCode::CREATED);

        // Unauthorized member joins the workspace
        app.post_json(
            "/api/auth/magic-link",
            &json!({ "email": "bob@example.com" }),
        )
        .await;
        let bob_code = app
            .sent_emails()
            .await
            .into_iter()
            .find(|e| e.to_addr == "bob@example.com")
            .unwrap()
            .subject
            .rsplit(": ")
            .next()
            .unwrap()
            .to_string();
        let bob_res = app
            .post_json(
                "/api/auth/magic-link/consume",
                &json!({
                    "email": "bob@example.com",
                    "code": bob_code,
                    "name": "Bob",
                    "join_code": join_code
                }),
            )
            .await;
        assert_eq!(bob_res.status, StatusCode::OK);
        let bob_cookie = bob_res.session_cookie().unwrap();

        // Bob MUST receive 403 and MUST NOT see the private column name
        let leak_attempt = app
            .get_with_cookie(&format!("/web/boards/{priv_board_id}/cards"), &bob_cookie)
            .await;
        assert_eq!(leak_attempt.status, StatusCode::FORBIDDEN);
        assert!(!leak_attempt.text().contains("Secret Term Sheets"));
    }
}
