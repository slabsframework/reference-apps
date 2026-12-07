---
name: add-slab
description: End-to-end procedure for creating a new self-contained HTTP Transaction Script in a Slabs application. Use when adding any new endpoint, page, or HTMX fragment handler.
---

# Add a slab

Follow every step in order. Do not create `models/`, `controllers/`, `repositories/`, `services/`, or a central `routes.rs`, and do not edit `src/lib.rs` to wire up routes, jobs, or schedules. Run `slabs docs read principles` for the design rules behind this layout.

## 1. Inspect the schema and version-matched docs

Read domain-only `schema.sql` in the application directory before writing any SQL. Confirm exact table names, column types, foreign keys, and indexes. (Framework `slabs_*` system tables are managed automatically.) If you need exact framework signatures for your `Cargo.lock` version, run `slabs docs read <topic>` (or `slabs docs list`).

## 2. Create the slab file

Place the file at `slabs/<feature>/<action>.rs` (for example `slabs/cards/create_card.rs`), or generate a starter with:

```bash
slabs new slab <feature> <action> --method <get|post|put|patch|delete> --path <route>
# Add --html to scaffold a Maud + HTMX server-rendered slab instead of JSON
slabs new slab <feature> <action> --method get --path /<feature> --html
```

Use Axum 0.8 path syntax: `{id}` for parameters and `{*path}` for wildcards. Never use `:id` or `*path`. Keep `<feature>` and `<action>` lowercase snake_case Rust identifiers.

## 3. Implement the Transaction Script

Structure the file from top to bottom:

1. `pub fn slab() -> SlabDef` with `.name("<feature>.<action>")`, `.summary("...")`, `.public()` if the endpoint intentionally accepts unauthenticated requests (`slabs check` fails with `missing-auth-guard` if a slab neither calls an auth guard nor declares `.public()`), and optional per-slab `.max_body_bytes(...)` to raise or lower the payload limit for upload or webhook endpoints without raising the app-wide cap.
2. Local `Input` and `Output` structs: duplicate small read queries and DTOs freely across slabs instead of creating shared `models/` or `services/` abstractions, but **never** duplicate security invariants or multi-step write state machines across sibling API and HTML slabs (handle content negotiation in one slab or extract feature-local `slabs/<feature>/_helpers.rs`).
3. `async fn handle(...)`:
   - Put authentication and rate-limit guards on line 1 (`ctx.auth.require_session(&jar).await?`, `require_admin`, `require_auth`, `require_write_auth`, and `ctx.rate_limit.check(&key, limit, window_secs)?` on auth or expensive routes). If the route is intentionally public (including routes using `optional_session` or `optional_auth`), call `.public()` on `SlabDef`.
   - Verify resource ownership or tenant/role permissions against `session.user_id` before reading private data or mutating rows (`slabs check` flags unguarded parameterized domain queries with `possible-idor`; annotate intentional public or shared access with `// slabs:allow-unscoped: <reason>`).
   - Validate and trim inputs, returning `SlabError::validation(field, message)`, `SlabError::ValidationErrors`, or `SlabError::bad_request(message)`.
   - Never use `.unwrap()` or `.expect()` in request handler code; propagate errors with `?`. `slabs check` fails on `.unwrap()` and `.expect()` outside `#[cfg(test)]` in `slabs/` and `jobs/`.
   - For read-only `SELECT` queries, execute against `ctx.db.reader()`.
   - For any multi-step write or write with side effects, open `let mut tx = ctx.db.begin().await?;` (`BEGIN IMMEDIATE` on the single writer pool).
   - Use parameterized `sqlx::query` / `sqlx::query_as` only, matching every `?` placeholder 1:1 with `.bind(...)` (`[sql]` verifies schema, syntax, and `?`/`.bind(...)` counts automatically). Never build SQL strings with `format!(` or `+`. Build optional filters and sorts with `QueryBuilder` (`push` for fixed fragments, `push_bind` for values). Wrap SQL in `sqlx::AssertSqlSafe` only when your code assembles it from fixed fragments, with `// slabs:allow-dynamic-sql: <reason>` on the same or preceding line. Escape FTS5 search terms with `slabs::db::fts5_query`.
   - Enqueue background jobs inside the transaction with `ctx.jobs.enqueue_in_tx(&mut tx, ...)` and queue webhooks with `ctx.webhooks.dispatch_in_tx(&mut tx, ...)`. Never rely on `ctx.mail.send(...)` being atomic with `tx`; enqueue a job instead.
   - For recurring background jobs in `jobs/<name>.rs`, export `pub fn schedule() -> ScheduleDef`; `slabs-build` auto-discovers it into `collect_schedules()` without editing `src/lib.rs`.
   - For large uploads and downloads, use streaming blob APIs (`ctx.storage.put_stream(...)` / `put_scoped_stream(...)` and `ctx.storage.get_stream(...)`) paired with `.max_body_bytes(...)` instead of buffering entire files in memory.
   - For shared form edits where stale saves could overwrite concurrent changes, use the opt-in **Optimistic Offline Lock** pattern: add `version INTEGER NOT NULL DEFAULT 1` to the table, run `UPDATE ... SET ..., version = version + 1 WHERE id = ? AND version = ?`, and return `SlabError::conflict("record was modified by another user")` (`409 Conflict`) when `res.rows_affected() == 0`. Skip this pattern for append-only rows, hot counters, or CRDT collaborative documents.
   - Commit with `tx.commit().await?;`.
   - For HTML responses, render with `maud!`, `html::Page::new(title, body)` (or `html::document(...)`), optional app-level chrome in `slabs/_layout.rs` (`crate::discovered_slabs::_layout::...`), and `html::render_markdown(&untrusted_md)` for user-authored Markdown. Avoid `PreEscaped(`; if a trusted static snippet requires it, document why on the same or preceding line with `// slabs:allow-raw-html: <reason>`.

## 4. Add a co-located test

Add `#[cfg(test)] mod tests` at the bottom of the same slab file using `crate::test_app().await` with at least one `#[test]` or `#[tokio::test]`. Use `app.acting_as(user_id, role).await` or `app.acting_as_bearer(...)` plus chainable assertions (`assert_ok()`, `assert_created()`, `assert_unauthorized()`, `assert_contains(...)`, `assert_redirect(...)`) to verify status codes, database state or JSON/HTML output, and at least one unauthorized or invalid-input case. `slabs check --slab` and `slabs check --changed` fail on zero tests when a targeted slab has no co-located test.

## 5. Verify before finishing

Run these commands from the application directory:

```bash
# Only needed if you added new Tailwind CSS classes in slabs/
slabs css

slabs fmt --check || slabs fmt

# Fast targeted verification while iterating on one slab (fails on 0 tests)
slabs check --slab <feature>/<action> --explain

# Or check only git-modified slabs (falls back to full suite if shared files changed)
slabs check --changed --explain

# Full verification before opening a pull request
slabs check --no-docs --explain

# When adding or modifying HTML pages, public routes, HTMX/SSE flows, or `assets/behaviors/*.js`,
# update `tests/bombadil/*.ts` with any new UI or security invariants and run:
slabs verify ui
```
