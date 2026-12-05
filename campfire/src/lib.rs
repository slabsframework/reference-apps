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

// Compile-time auto-discovery: every .rs file in slabs/<feature>/ and jobs/
// is compiled and wired automatically with zero shared routes.rs or mod.rs files.
slabs::discover_slabs!();

pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// Stable user ID of the locked read-only demo visitor account.
pub const DEMO_USER_ID: &str = "usr_demo_visitor";
/// Stable primary showcase room ID seeded when `DEMO_MODE=true`.
pub const DEMO_ROOM_ID: &str = "rm_demo_general";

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
        || (*method == Method::POST && path == "/api/auth/sign-out")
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
                "Read-only demo mode — posting, editing, and sign-ups are locked on this public preview."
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

/// Idempotently seed a showcase chat workspace and locked demo account when `DEMO_MODE=true`.
pub async fn seed_demo_data(ctx: &AppCtx) -> SlabResult<()> {
    let existing: Option<(String,)> = sqlx::query_as("SELECT id FROM users WHERE id = ?")
        .bind(DEMO_USER_ID)
        .fetch_optional(ctx.db.reader())
        .await?;
    if existing.is_some() {
        return Ok(());
    }

    let password_hash = ctx
        .auth
        .hash_password(&format!("locked-demo-{}", id::new("pw")))
        .await?;

    let mut tx = ctx.db.begin().await?;
    let account_id = "acc_demo_camp";
    let elena_id = "usr_demo_elena";
    let marco_id = "usr_demo_marco";

    sqlx::query(
        "INSERT OR IGNORE INTO accounts (id, name, join_code)
         VALUES (?, 'Slabs Camp', 'DEMO-LOCKED')",
    )
    .bind(account_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT OR IGNORE INTO users (id, account_id, handle, name, email, password_hash, role) VALUES
         (?, ?, 'demo', 'Demo Visitor', 'demo@campfire.example', ?, 'member'),
         (?, ?, 'elena', 'Elena Vance', 'elena@campfire.example', ?, 'admin'),
         (?, ?, 'marco', 'Marco Diaz', 'marco@campfire.example', ?, 'member')",
    )
    .bind(DEMO_USER_ID)
    .bind(account_id)
    .bind(&password_hash)
    .bind(elena_id)
    .bind(account_id)
    .bind(&password_hash)
    .bind(marco_id)
    .bind(account_id)
    .bind(&password_hash)
    .execute(&mut *tx)
    .await?;

    let rm_shipping = "rm_demo_shipping";
    let rm_design = "rm_demo_design";

    sqlx::query(
        "INSERT OR IGNORE INTO rooms (id, account_id, name, kind, creator_id) VALUES
         (?, ?, 'General', 'open', ?),
         (?, ?, 'Shipping', 'open', ?),
         (?, ?, 'Design', 'open', ?)",
    )
    .bind(DEMO_ROOM_ID)
    .bind(account_id)
    .bind(elena_id)
    .bind(rm_shipping)
    .bind(account_id)
    .bind(elena_id)
    .bind(rm_design)
    .bind(account_id)
    .bind(marco_id)
    .execute(&mut *tx)
    .await?;

    for (idx, rid) in [DEMO_ROOM_ID, rm_shipping, rm_design].iter().enumerate() {
        for (uidx, uid) in [DEMO_USER_ID, elena_id, marco_id].iter().enumerate() {
            sqlx::query(
                "INSERT OR IGNORE INTO memberships (id, room_id, user_id, involvement)
                 VALUES (?, ?, ?, 'everything')",
            )
            .bind(format!("mem_demo_{idx}_{uidx}"))
            .bind(rid)
            .bind(uid)
            .execute(&mut *tx)
            .await?;
        }
    }

    sqlx::query(
        "INSERT OR IGNORE INTO messages (id, room_id, user_id, author_name, body) VALUES
         ('msg_demo_1', ?, ?, 'Elena Vance', 'Welcome to Slabs Camp! Every room streams live over SSE and WebSockets straight from a single 43 MB Rust binary.'),
         ('msg_demo_2', ?, ?, 'Marco Diaz', 'And full-text search uses SQLite FTS5 — try searching for \"SQLite\" or \"binary\" in the top bar.'),
         ('msg_demo_3', ?, ?, 'Elena Vance', 'Slabs v0.14.1 is live on crates.io! Warm Fly.io deploys are down to ~60s with cargo-chef on Bookworm.'),
         ('msg_demo_4', ?, ?, 'Marco Diaz', 'Switched the sidebar, transcript spacing, and emoji boost pills to match ONCE Campfire closely.')",
    )
    .bind(DEMO_ROOM_ID)
    .bind(elena_id)
    .bind(DEMO_ROOM_ID)
    .bind(marco_id)
    .bind(rm_shipping)
    .bind(elena_id)
    .bind(rm_design)
    .bind(marco_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT OR IGNORE INTO boosts (id, message_id, user_id, emoji) VALUES
         ('bst_demo_1', 'msg_demo_1', ?, '🔥'),
         ('bst_demo_2', 'msg_demo_1', ?, '👍'),
         ('bst_demo_3', 'msg_demo_3', ?, '🚀')",
    )
    .bind(marco_id)
    .bind(DEMO_USER_ID)
    .bind(marco_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    tracing::info!("seeded Campfire read-only demo workspace");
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

/// Helper for co-located parallel slab tests.
pub async fn test_app() -> slabs::test::TestApp {
    slabs::test::TestApp::boot("campfire", &MIGRATOR, collect_slabs(), collect_jobs()).await
}
