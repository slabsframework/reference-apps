use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;
use slabs::prelude::*;
use slabs::SlabsApp;
use sqlx::migrate::Migrator;

slabs::discover_slabs!();

pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// Stable user ID of the locked read-only demo visitor account.
pub const DEMO_USER_ID: &str = "usr_demo_visitor";
/// Stable primary showcase board ID seeded when `DEMO_MODE=true`.
pub const DEMO_BOARD_ID: &str = "brd_demo_launch";

/// Returns `true` when `DEMO_MODE` is enabled (`true`, `1`, or `yes`).
#[must_use]
pub fn is_demo_mode() -> bool {
    std::env::var("DEMO_MODE")
        .map(|v| {
            let trimmed = v.trim();
            trimmed.eq_ignore_ascii_case("true")
                || trimmed == "1"
                || trimmed.eq_ignore_ascii_case("yes")
        })
        .unwrap_or(false)
}

/// Returns `true` if `method` + `path` is permitted while running in locked read-only demo mode.
#[must_use]
pub fn demo_read_only_allows(method: &Method, path: &str) -> bool {
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return true;
    }
    (*method == Method::POST && path == "/web/demo-sign-in")
        || (*method == Method::POST && path == "/web/sign-out")
        || (*method == Method::DELETE && path == "/api/session")
}

async fn demo_read_only_guard(req: Request<Body>, next: Next) -> Response {
    if demo_read_only_allows(req.method(), req.uri().path()) {
        return next.run(req).await;
    }

    let is_htmx = req.headers().contains_key("hx-request");
    let wants_html = is_htmx
        || req
            .headers()
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|a| a.contains("text/html"));

    if wants_html {
        let html = maud! {
            div class="rounded-xl border border-amber-500/40 bg-amber-500/10 px-3.5 py-2.5 text-xs font-medium text-amber-800 dark:text-amber-300" role="alert" {
                "Read-only demo mode — creating, editing, and deleting are locked on this public preview."
            }
        };
        return (StatusCode::FORBIDDEN, html).into_response();
    }

    (
        StatusCode::FORBIDDEN,
        Json(json!({
            "error": "demo_read_only",
            "message": "Read-only demo mode — mutations are disabled on this public preview."
        })),
    )
        .into_response()
}

/// Idempotently seed a rich showcase workspace and locked demo visitor account when `DEMO_MODE=true`.
pub async fn seed_demo_data(ctx: &AppCtx) -> SlabResult<()> {
    let existing: Option<(String,)> = sqlx::query_as("SELECT id FROM users WHERE id = ?")
        .bind(DEMO_USER_ID)
        .fetch_optional(ctx.db.reader())
        .await?;
    if existing.is_some() {
        return Ok(());
    }

    let mut tx = ctx.db.begin().await?;
    let account_id = "acc_demo_slabs";
    let elena_id = "usr_demo_elena";
    let marco_id = "usr_demo_marco";

    sqlx::query(
        "INSERT OR IGNORE INTO accounts (id, name, cards_count, auto_postpone_days, join_code)
         VALUES (?, 'Slabs Demo Studio', 8, 30, 'DEMO-LOCKED')",
    )
    .bind(account_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT OR IGNORE INTO users (id, account_id, handle, name, email, role) VALUES
         (?, ?, 'demo', 'Demo Visitor', 'demo@fizzy.example', 'member'),
         (?, ?, 'elena', 'Elena Vance', 'elena@fizzy.example', 'admin'),
         (?, ?, 'marco', 'Marco Diaz', 'marco@fizzy.example', 'member')",
    )
    .bind(DEMO_USER_ID)
    .bind(account_id)
    .bind(elena_id)
    .bind(account_id)
    .bind(marco_id)
    .bind(account_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT OR IGNORE INTO boards (id, account_id, creator_id, name, all_access)
         VALUES (?, ?, ?, 'Slabs v0.15 Launch', 1)",
    )
    .bind(DEMO_BOARD_ID)
    .bind(account_id)
    .bind(elena_id)
    .execute(&mut *tx)
    .await?;

    let col_next = "col_demo_next";
    let col_progress = "col_demo_progress";
    let col_review = "col_demo_review";

    sqlx::query(
        "INSERT OR IGNORE INTO columns (id, account_id, board_id, name, color, position) VALUES
         (?, ?, ?, 'Up Next', '#3b82f6', 1),
         (?, ?, ?, 'In Progress', '#f59e0b', 2),
         (?, ?, ?, 'In Review', '#8b5cf6', 3)",
    )
    .bind(col_next)
    .bind(account_id)
    .bind(DEMO_BOARD_ID)
    .bind(col_progress)
    .bind(account_id)
    .bind(DEMO_BOARD_ID)
    .bind(col_review)
    .bind(account_id)
    .bind(DEMO_BOARD_ID)
    .execute(&mut *tx)
    .await?;

    let tag_rust = "tag_demo_rust";
    let tag_ui = "tag_demo_ui";
    let tag_sql = "tag_demo_sql";
    let tag_ops = "tag_demo_ops";

    sqlx::query(
        "INSERT OR IGNORE INTO tags (id, account_id, title) VALUES
         (?, ?, 'rust'),
         (?, ?, 'ui'),
         (?, ?, 'sqlite'),
         (?, ?, 'deploy')",
    )
    .bind(tag_rust)
    .bind(account_id)
    .bind(tag_ui)
    .bind(account_id)
    .bind(tag_sql)
    .bind(account_id)
    .bind(tag_ops)
    .bind(account_id)
    .execute(&mut *tx)
    .await?;

    struct SeedCard<'a> {
        id: &'a str,
        column_id: Option<&'a str>,
        creator_id: &'a str,
        number: i64,
        title: &'a str,
        description: &'a str,
    }

    // Cards across Maybe? (NULL column), Up Next, In Progress, In Review, Not Now, and Done
    let cards: &[SeedCard<'_>] = &[
        SeedCard {
            id: "crd_demo_1",
            column_id: None,
            creator_id: marco_id,
            number: 1,
            title: "Explore Bombadil property-based UI tests against ephemeral dev",
            description: "Run autonomous browser LTL checks against `slabs dev --ephemeral` with zero Node.js dependencies.",
        },
        SeedCard {
            id: "crd_demo_2",
            column_id: None,
            creator_id: elena_id,
            number: 2,
            title: "Add PostgreSQL DbAdapter implementation crate",
            description: "Implement the pluggable `DbAdapter` boundary for teams that need multi-writer Postgres.",
        },
        SeedCard {
            id: "crd_demo_3",
            column_id: Some(col_next),
            creator_id: elena_id,
            number: 3,
            title: "Publish signed-cookie theme toggle guide in Slabs Docs",
            description: "Document how apps like Beacon opt into a zero-JS Light / Dark / System switcher.",
        },
        SeedCard {
            id: "crd_demo_4",
            column_id: Some(col_progress),
            creator_id: elena_id,
            number: 4,
            title: "Formal verification model for slabs-jobs leasing & retries",
            description: "Model `BEGIN IMMEDIATE` outbox enqueues, worker crashes mid-lease, and dead-letter transitions.",
        },
        SeedCard {
            id: "crd_demo_5",
            column_id: Some(col_progress),
            creator_id: marco_id,
            number: 5,
            title: "Live Probe Stream terminal on Beacon status page",
            description: "Tail SSE probe, heartbeat, and incident events above an animated radar waiting prompt.",
        },
        SeedCard {
            id: "crd_demo_6",
            column_id: Some(col_review),
            creator_id: marco_id,
            number: 6,
            title: "Pin cargo-chef bookworm base image in generated Dockerfiles",
            description: "Eliminates Depot layer digest mismatches and keeps warm Fly.io deploys around 60 seconds.",
        },
        SeedCard {
            id: "crd_demo_7",
            column_id: None,
            creator_id: marco_id,
            number: 7,
            title: "Investigate WebTransport experimental transport",
            description: "Parking in Not Now until browser adoption and HTTP/3 proxy support mature.",
        },
        SeedCard {
            id: "crd_demo_8",
            column_id: Some(col_review),
            creator_id: elena_id,
            number: 8,
            title: "Release Slabs v0.14.1 across all 16 crates on crates.io",
            description: "Shipped `Realtime::shutdown()` fix, package-name inference in `slabs deploy init`, and Bookworm pin.",
        },
    ];

    for card in cards {
        sqlx::query(
            "INSERT OR IGNORE INTO cards (id, account_id, board_id, column_id, creator_id, number, status, title, description)
             VALUES (?, ?, ?, ?, ?, ?, 'published', ?, ?)",
        )
        .bind(card.id)
        .bind(account_id)
        .bind(DEMO_BOARD_ID)
        .bind(card.column_id)
        .bind(card.creator_id)
        .bind(card.number)
        .bind(card.title)
        .bind(card.description)
        .execute(&mut *tx)
        .await?;
    }

    // Golden ticket on Card #4
    sqlx::query(
        "INSERT OR IGNORE INTO card_goldnesses (id, account_id, card_id, user_id)
         VALUES ('gld_demo_1', ?, 'crd_demo_4', ?)",
    )
    .bind(account_id)
    .bind(elena_id)
    .execute(&mut *tx)
    .await?;

    // Card #7 postponed in Not Now
    sqlx::query(
        "INSERT OR IGNORE INTO card_not_nows (id, account_id, card_id, user_id)
         VALUES ('nnw_demo_1', ?, 'crd_demo_7', ?)",
    )
    .bind(account_id)
    .bind(marco_id)
    .execute(&mut *tx)
    .await?;

    // Card #8 closed in Done
    sqlx::query(
        "INSERT OR IGNORE INTO closures (id, account_id, card_id, user_id)
         VALUES ('cls_demo_1', ?, 'crd_demo_8', ?)",
    )
    .bind(account_id)
    .bind(elena_id)
    .execute(&mut *tx)
    .await?;

    // Assignments
    sqlx::query(
        "INSERT OR IGNORE INTO assignments (id, account_id, card_id, assignee_id, assigner_id) VALUES
         ('asg_demo_1', ?, 'crd_demo_4', ?, ?),
         ('asg_demo_2', ?, 'crd_demo_5', ?, ?),
         ('asg_demo_3', ?, 'crd_demo_6', ?, ?)",
    )
    .bind(account_id)
    .bind(elena_id)
    .bind(elena_id)
    .bind(account_id)
    .bind(marco_id)
    .bind(elena_id)
    .bind(account_id)
    .bind(marco_id)
    .bind(elena_id)
    .execute(&mut *tx)
    .await?;

    // Taggings
    sqlx::query(
        "INSERT OR IGNORE INTO taggings (id, account_id, card_id, tag_id) VALUES
         ('tgg_demo_1', ?, 'crd_demo_4', ?),
         ('tgg_demo_2', ?, 'crd_demo_4', ?),
         ('tgg_demo_3', ?, 'crd_demo_5', ?),
         ('tgg_demo_4', ?, 'crd_demo_6', ?),
         ('tgg_demo_5', ?, 'crd_demo_8', ?)",
    )
    .bind(account_id)
    .bind(tag_rust)
    .bind(account_id)
    .bind(tag_sql)
    .bind(account_id)
    .bind(tag_ui)
    .bind(account_id)
    .bind(tag_ops)
    .bind(account_id)
    .bind(tag_rust)
    .execute(&mut *tx)
    .await?;

    // Checklist steps on Card #4
    sqlx::query(
        "INSERT OR IGNORE INTO steps (id, account_id, card_id, content, completed, position) VALUES
         ('stp_demo_1', ?, 'crd_demo_4', 'Model single-lease safety invariant', 1, 1),
         ('stp_demo_2', ?, 'crd_demo_4', 'Verify counterexample on broken lease timeout', 1, 2),
         ('stp_demo_3', ?, 'crd_demo_4', 'Record sync commit in project-local verify skill', 0, 3)",
    )
    .bind(account_id)
    .bind(account_id)
    .bind(account_id)
    .execute(&mut *tx)
    .await?;

    // Sample comments on Card #4
    sqlx::query(
        "INSERT OR IGNORE INTO comments (id, account_id, card_id, creator_id, body, is_system) VALUES
         ('cmt_demo_1', ?, 'crd_demo_4', ?, 'BEGIN IMMEDIATE keeps the SQLite writer pool serialized, so the model focuses on visibility timeout expiry and crash recovery.', 0),
         ('cmt_demo_2', ?, 'crd_demo_4', ?, 'Confirmed the broken-variant check catches duplicate leases in under a second.', 0)",
    )
    .bind(account_id)
    .bind(elena_id)
    .bind(account_id)
    .bind(marco_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    tracing::info!("seeded Fizzy read-only demo workspace");
    Ok(())
}

pub async fn boot(config: slabs::AppConfig) -> slabs::SlabResult<SlabsApp> {
    let mut app = SlabsApp::boot(config, &MIGRATOR, collect_slabs(), collect_jobs()).await?;
    if is_demo_mode() {
        seed_demo_data(&app.ctx).await?;
        app.router = app.router.layer(middleware::from_fn(demo_read_only_guard));
    }
    Ok(app.with_schedules(collect_schedules()))
}

pub async fn test_app() -> slabs::test::TestApp {
    slabs::test::TestApp::boot("fizzy", &MIGRATOR, collect_slabs(), collect_jobs()).await
}
