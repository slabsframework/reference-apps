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
pub const DEMO_USER_ID: &str = "usr_demo_reader";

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

/// Idempotently seed a showcase library and locked demo account when `DEMO_MODE=true`.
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

    sqlx::query(
        "INSERT OR IGNORE INTO accounts (id, name, join_code, custom_styles)
         VALUES ('acc_demo_press', 'Slabs Press', 'DEMO-LOCKED', '')",
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT OR IGNORE INTO users (id, name, email, password_hash, role, active)
         VALUES (?, 'Demo Reader', 'demo@writebook.example', ?, 'member', 1)",
    )
    .bind(DEMO_USER_ID)
    .bind(&password_hash)
    .execute(&mut *tx)
    .await?;

    struct SeedBook<'a> {
        id: &'a str,
        title: &'a str,
        subtitle: &'a str,
        author: &'a str,
        slug: &'a str,
        theme: &'a str,
    }

    let books: &[SeedBook<'_>] = &[
        SeedBook {
            id: "bk_demo_slabs",
            title: "The Slabs Field Guide",
            subtitle: "One file per endpoint, raw SQL, and zero merge conflicts",
            author: "Slabs Team",
            slug: "the-slabs-field-guide",
            theme: "blue",
        },
        SeedBook {
            id: "bk_demo_sqlite",
            title: "SQLite in Production",
            subtitle: "WAL mode, BEGIN IMMEDIATE, and Litestream backups",
            author: "Elena Vance",
            slug: "sqlite-in-production",
            theme: "green",
        },
        SeedBook {
            id: "bk_demo_small",
            title: "Shipping Small Software",
            subtitle: "Single-binary web apps without JavaScript build chains",
            author: "Marco Diaz",
            slug: "shipping-small-software",
            theme: "orange",
        },
    ];

    for book in books {
        sqlx::query(
            "INSERT OR IGNORE INTO books (id, title, subtitle, author, slug, theme, published, everyone_access)
             VALUES (?, ?, ?, ?, ?, ?, 1, 1)",
        )
        .bind(book.id)
        .bind(book.title)
        .bind(book.subtitle)
        .bind(book.author)
        .bind(book.slug)
        .bind(book.theme)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "INSERT OR IGNORE INTO accesses (user_id, book_id, level) VALUES (?, ?, 'reader')",
        )
        .bind(DEMO_USER_ID)
        .bind(book.id)
        .execute(&mut *tx)
        .await?;
    }

    struct SeedLeaf<'a> {
        id: &'a str,
        book_id: &'a str,
        kind: &'a str,
        title: &'a str,
        slug: &'a str,
        body: &'a str,
        pos: f64,
        fp: &'a str,
    }

    let leaves: &[SeedLeaf<'_>] = &[
        SeedLeaf {
            id: "lf_demo_1",
            book_id: "bk_demo_slabs",
            kind: "section",
            title: "Part I — Architecture",
            slug: "part-1-architecture",
            body: "",
            pos: 1.0,
            fp: "fp_demo_1",
        },
        SeedLeaf {
            id: "lf_demo_2",
            book_id: "bk_demo_slabs",
            kind: "page",
            title: "Why One File Per Endpoint Works",
            slug: "why-one-file-per-endpoint-works",
            body: "Conventional MVC frameworks scatter a single feature across controllers, models, routes, serializers, and services.\n\nIn **Slabs**, every HTTP endpoint lives in a single self-contained file under `slabs/<feature>/<action>.rs`:\n\n- Route declaration (`pub fn slab() -> SlabDef`)\n- Explicit line-1 auth and rate-limit guards\n- Parameterized raw SQL inside `BEGIN IMMEDIATE` transactions\n- Co-located `#[cfg(test)] mod tests` running in parallel against ephemeral SQLite\n\nWhen twenty contributors or AI agents open twenty pull requests at once, they touch twenty distinct files with zero merge conflicts.",
            pos: 2.0,
            fp: "fp_demo_2",
        },
        SeedLeaf {
            id: "lf_demo_3",
            book_id: "bk_demo_slabs",
            kind: "page",
            title: "Compile-Time Discovery & Static Checks",
            slug: "compile-time-discovery-and-static-checks",
            body: "There is no central `routes.rs` to edit. A three-line `build.rs` discovers every slab and background job at compile time.\n\nBefore code ever deploys, `slabs check --strict-explain` verifies:\n\n1. Zero unsafe code (`unsafe_code = \"forbid\"`) and zero `.unwrap()` in handlers\n2. Every static SQL query prepares cleanly against `migrations/`\n3. Every static read query uses an index instead of a full-table `SCAN`\n4. Every slab passes Clippy `-D warnings` and its co-located isolated tests",
            pos: 3.0,
            fp: "fp_demo_3",
        },
        SeedLeaf {
            id: "lf_demo_4",
            book_id: "bk_demo_sqlite",
            kind: "page",
            title: "Split Read & Write Pools in WAL Mode",
            slug: "split-read-and-write-pools-in-wal-mode",
            body: "SQLite in WAL mode handles concurrent readers alongside a single writer effortlessly when you separate the pools:\n\n- **16-connection read-only pool** (`ctx.db.reader()`) for concurrent `SELECT` queries\n- **1-connection writer pool** (`ctx.db.writer()`) executing `BEGIN IMMEDIATE` transactions so two writers never deadlock on a deferred lock upgrade\n- **Off-path background WAL checkpointer** keeping the `-wal` file bounded without blocking request latency",
            pos: 1.0,
            fp: "fp_demo_4",
        },
        SeedLeaf {
            id: "lf_demo_5",
            book_id: "bk_demo_sqlite",
            kind: "page",
            title: "Continuous Replication with Litestream",
            slug: "continuous-replication-with-litestream",
            body: "Pairing a single native Rust binary with pinned **Litestream** WAL streaming to S3 or R2 gives you point-in-time recovery without managing a separate database cluster.\n\nOn `SIGTERM`, Slabs drains active HTTP requests, finishes in-flight jobs, and runs `PRAGMA wal_checkpoint(TRUNCATE)` cleanly before exit.",
            pos: 2.0,
            fp: "fp_demo_5",
        },
        SeedLeaf {
            id: "lf_demo_6",
            book_id: "bk_demo_small",
            kind: "page",
            title: "Server-Rendered HTML Without Build Chains",
            slug: "server-rendered-html-without-build-chains",
            body: "Most web applications do not need a 500 MB `node_modules` tree, a bundler, and a duplicated client-side state store.\n\nWritebook renders HTML5 at compile time with **Maud**, compiles Tailwind v4 via a single standalone binary, and uses native `<dialog>`, HTMX, and Alpine.js directly from the server binary.",
            pos: 1.0,
            fp: "fp_demo_6",
        },
        SeedLeaf {
            id: "lf_demo_7",
            book_id: "bk_demo_small",
            kind: "page",
            title: "Boring Deployments and Fast Rollbacks",
            slug: "boring-deployments-and-fast-rollbacks",
            body: "One stripped 43 MB Docker image contains the entire application: server, migrations, content-hashed assets, and Litestream.\n\nDeploying is a single command; rolling back to a previous immutable image takes seconds.",
            pos: 2.0,
            fp: "fp_demo_7",
        },
    ];

    for leaf in leaves {
        sqlx::query(
            "INSERT INTO leaves (id, book_id, kind, title, slug, body, position_score, status, fingerprint)
             VALUES (?, ?, ?, ?, ?, ?, ?, 'active', ?)",
        )
        .bind(leaf.id)
        .bind(leaf.book_id)
        .bind(leaf.kind)
        .bind(leaf.title)
        .bind(leaf.slug)
        .bind(leaf.body)
        .bind(leaf.pos)
        .bind(leaf.fp)
        .execute(&mut *tx)
        .await?;

        if leaf.kind == "page" {
            sqlx::query(
                "INSERT INTO leaf_search_index (leaf_id, book_id, title, content)
                 VALUES (?, ?, ?, ?)",
            )
            .bind(leaf.id)
            .bind(leaf.book_id)
            .bind(leaf.title)
            .bind(leaf.body)
            .execute(&mut *tx)
            .await?;
        }
    }

    tx.commit().await?;
    tracing::info!("seeded Writebook read-only demo library");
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
    slabs::test::TestApp::boot("writebook", &MIGRATOR, collect_slabs(), collect_jobs()).await
}
