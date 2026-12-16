use axum::http::Method;
use slabs::prelude::*;
use slabs::{ReadOnlyMode, SlabsApp};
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

/// Build the read-only demo mode policy for public Campfire previews.
#[must_use]
pub fn demo_read_only_mode() -> ReadOnlyMode {
    ReadOnlyMode::new()
        .allow(Method::POST, "/web/demo-sign-in")
        .allow(Method::POST, "/web/sign-out")
        .allow(Method::POST, "/api/auth/sign-out")
        .message(
            "Read-only demo mode. Posting and account changes are disabled on this public preview.",
        )
}

/// Returns `true` if `method` + `path` is permitted while running in locked read-only demo mode.
#[must_use]
pub fn demo_read_only_allows(method: &Method, path: &str) -> bool {
    demo_read_only_mode().allows(method, path)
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
         ('msg_demo_2', ?, ?, 'Marco Diaz', 'Full-text search runs on SQLite FTS5. Try searching for \"SQLite\" or \"binary\" in the sidebar.'),
         ('msg_demo_3', ?, ?, 'Elena Vance', 'Slabs v0.21.5 is live on crates.io. Warm Fly.io deploys finish in about 60 seconds with cargo-chef on Bookworm.'),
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
        app = app.with_read_only_mode(demo_read_only_mode());
    }
    Ok(app.with_schedules(collect_schedules()))
}

/// Helper for co-located parallel slab tests.
pub async fn test_app() -> slabs::test::TestApp {
    slabs::test::TestApp::boot("campfire", &MIGRATOR, collect_slabs(), collect_jobs()).await
}

/// Boots the test app with a customized [`AppConfig`], for example to set mail quotas.
#[cfg(test)]
pub async fn test_app_with_config(
    configure: impl FnOnce(AppConfig) -> AppConfig,
) -> slabs::test::TestApp {
    slabs::test::TestApp::boot_with_config(
        "campfire",
        &MIGRATOR,
        collect_slabs(),
        collect_jobs(),
        configure,
    )
    .await
}
