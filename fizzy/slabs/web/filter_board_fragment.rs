use axum::extract::{Path, Query, State};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/web/boards/{board_id}/cards", handle)
        .name("web.filter_board_fragment")
        .summary(
            "HTMX live Kanban filter (state, tag, FTS5 q) returning server-rendered columns HTML",
        )
}

fn safe_column_accent_class(color: &str) -> &'static str {
    match color.trim().to_ascii_lowercase().as_str() {
        "#3b82f6" | "#7aa2f7" => "col-accent-blue",
        "#f59e0b" | "#e0af68" => "col-accent-amber",
        "#8b5cf6" | "#bb9af7" => "col-accent-violet",
        "#10b981" | "#9ece6a" => "col-accent-emerald",
        "#ef4444" | "#f7768e" => "col-accent-rose",
        _ => "col-accent-slate",
    }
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

#[derive(sqlx::FromRow)]
struct ColRow {
    id: String,
    name: String,
    color: String,
}

#[derive(sqlx::FromRow)]
struct CardRow {
    id: String,
    column_id: Option<String>,
    number: i64,
    title: String,
    is_golden: bool,
    steps_total: i64,
    steps_done: i64,
    comments_count: i64,
}

async fn handle(
    State(ctx): State<AppCtx>,
    jar: CookieJar,
    Path(board_id): Path<String>,
    Query(params): Query<Params>,
) -> SlabResult<Markup> {
    let session = ctx.auth.require_session(&jar).await?;

    // Verify board access BEFORE querying columns or cards
    let allowed: Option<(i64,)> = sqlx::query_as(
        "SELECT 1 FROM boards b
         JOIN users u ON u.id = ?
         LEFT JOIN accesses a ON a.board_id = b.id AND a.user_id = u.id
         WHERE b.id = ? AND b.account_id = u.account_id AND (b.all_access = 1 OR a.id IS NOT NULL)",
    )
    .bind(&session.user_id)
    .bind(&board_id)
    .fetch_optional(ctx.db.reader())
    .await?;

    if allowed.is_none() {
        return Err(SlabError::forbidden("board not found or no access"));
    }

    let columns: Vec<ColRow> = sqlx::query_as(
        "SELECT id, name, color FROM columns WHERE board_id = ? ORDER BY position ASC, created_at ASC",
    )
    .bind(&board_id)
    .fetch_all(ctx.db.reader())
    .await?;

    let mut qb: QueryBuilder<'_, sqlx::Sqlite> = QueryBuilder::new(
        "SELECT c.id, c.column_id, c.number, c.title,
                (g.id IS NOT NULL) AS is_golden,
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
          LEFT JOIN closures cl ON cl.card_id = c.id
          LEFT JOIN card_not_nows nn ON nn.card_id = c.id
          LEFT JOIN card_goldnesses g ON g.card_id = c.id
          WHERE c.board_id = ",
    );
    qb.push_bind(&board_id);
    qb.push(
        " AND b.account_id = u.account_id AND c.status = 'published' AND (b.all_access = 1 OR a.id IS NOT NULL)",
    );

    match params.state.as_str() {
        "closed" => qb.push(" AND cl.id IS NOT NULL"),
        "not_now" => qb.push(" AND cl.id IS NULL AND nn.id IS NOT NULL"),
        "awaiting_triage" => {
            qb.push(" AND cl.id IS NULL AND nn.id IS NULL AND c.column_id IS NULL")
        }
        _ => qb.push(" AND cl.id IS NULL AND nn.id IS NULL"),
    };

    if let Some(tag) = params
        .tag
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        qb.push(
            " AND EXISTS (SELECT 1 FROM taggings tg JOIN tags t ON t.id = tg.tag_id
                          WHERE tg.card_id = c.id AND lower(t.title) = lower(",
        );
        qb.push_bind(tag);
        qb.push("))");
    }

    if let Some(q) = params.q.as_deref().and_then(slabs::db::fts5_query) {
        qb.push(" AND c.id IN (SELECT card_id FROM cards_fts WHERE cards_fts MATCH ");
        qb.push_bind(q);
        qb.push(")");
    }

    qb.push(" ORDER BY c.last_active_at DESC, c.id DESC LIMIT 100");
    let cards: Vec<CardRow> = qb.build_query_as().fetch_all(ctx.db.reader()).await?;

    let render_card = |c: &CardRow| -> Markup {
        maud! {
            article id=(format!("card-{}", c.id))
                    class=(if c.is_golden {
                        "rounded-lg border border-yellow-500/70 bg-background p-3 space-y-2 shadow-xs"
                    } else {
                        "rounded-lg border border-border bg-background p-3 space-y-2 shadow-xs"
                    }) {
                div class="text-sm leading-snug" {
                    span class="font-mono text-xs text-muted-foreground mr-1.5" { "#" (c.number) }
                    strong class="font-medium" { (c.title) }
                    @if c.is_golden { " ⭐" }
                }
                div class="text-xs text-muted-foreground" {
                    "Steps: " (c.steps_done) "/" (c.steps_total) " · Comments: " (c.comments_count)
                }
                div class="flex flex-wrap gap-1" {
                    @for col in &columns {
                        button class="badge-outline cursor-pointer hover:bg-accent"
                               hx-post=(format!("/web/cards/{}/triage", c.id))
                               hx-vals=(json!({ "column_id": col.id }).to_string())
                               hx-swap="none" {
                            "→ " (col.name)
                        }
                    }
                    button class="badge-outline cursor-pointer hover:bg-accent" hx-post=(format!("/web/cards/{}/goldness", c.id)) hx-swap="none" { "⭐" }
                    button class="badge-outline cursor-pointer hover:bg-accent" hx-post=(format!("/web/cards/{}/not-now", c.id)) hx-swap="none" { "Not Now" }
                    button class="badge-outline cursor-pointer hover:bg-accent" hx-post=(format!("/web/cards/{}/closure", c.id)) hx-swap="none" { "Done" }
                }
            }
        }
    };

    Ok(maud! {
        section class="card w-80 shrink-0 p-3 space-y-3" {
            h2 class="text-sm font-semibold text-muted-foreground" { "Awaiting Triage" }
            div id="col-triage-cards" class="flex flex-col gap-2" {
                @for c in cards.iter().filter(|c| c.column_id.is_none()) {
                    (render_card(c))
                }
            }
        }
        @for col in &columns {
            section class=(format!("card w-80 shrink-0 p-3 space-y-3 {}", safe_column_accent_class(&col.color))) {
                h2 class="text-sm font-semibold" { (col.name) }
                div id=(format!("col-{}-cards", col.id)) class="flex flex-col gap-2" {
                    @for c in cards.iter().filter(|c| c.column_id.as_deref() == Some(col.id.as_str())) {
                        (render_card(c))
                    }
                }
            }
        }
    })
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
        let mut rx = app.ctx.realtime.subscribe(&format!("board:{board_id}"));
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
