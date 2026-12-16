---
name: review-slab
description: Audit a Slabs application or pull request for common agent and Rust pitfalls specific to the Slabs architecture. Use before merging or handing off a feature.
---

# Review a slab

Inspect every added or modified file in `slabs/` and `jobs/` against this checklist. Run `slabs docs read principles` for the architectural rules, and `slabs docs read authentication` or `slabs docs read sqlite-wal` when checking version-matched security or indexing rules. Report concrete `file:line` references for every defect found.

## Architecture and discovery

- No `models/`, `controllers/`, `repositories/`, `services/`, or central `routes.rs` directories were added.
- `src/lib.rs` was not edited to register routes, jobs, or recurring schedules (`pub fn schedule() -> ScheduleDef` in `jobs/*.rs` is auto-discovered), and `test_app()` is gated behind `#[cfg(test)]`.
- Helper files inside `slabs/<feature>/` or `jobs/` start with `_` (so `slabs-build` does not require `slab()` or `job()` and excludes them from route/job registration; feature-local `slabs/<feature>/_helpers.rs` is declared as `pub mod _helpers;` for sibling slabs).
- **Duplication boundary:** duplicate small read queries and DTOs freely across slabs, but **never** duplicate security invariants or multi-step write state machines across sibling API and HTML slabs (handle content negotiation in one slab or extract feature-local `slabs/<feature>/_helpers.rs`).
- Every route path uses Axum 0.8 `{param}` and `{*wildcard}` syntax, never `:param` or `*wildcard`.

## Database and transactions

- Read-only `SELECT` queries use `ctx.db.reader()`.
- Multi-step writes and domain writes paired with jobs or webhooks use `let mut tx = ctx.db.begin().await?;` (`BEGIN IMMEDIATE`), never `ctx.db.pool()` across multiple statements.
- All SQL uses parameterized binds (`.bind(...)`) with 1:1 `?` placeholder counts and zero `format!(` or `+` concatenation inside `sqlx::query(`, `sqlx::query_as(`, or `sqlx::raw_sql(` (`[sql]` verifies schema, syntax, and `?`/`.bind(...)` counts).
- Every `sqlx::AssertSqlSafe(` outside `#[cfg(test)]` wraps SQL that the code assembles from fixed fragments, never request data, and carries a `// slabs:allow-dynamic-sql: <reason>` comment on the same or preceding line (`slabs check` reports a missing one as `assert-sql-safe`).
- FTS5 search queries sanitize user input through `slabs::db::fts5_query` and branch on `!q.trim().is_empty()` first so quote-only input (`"""`) returning `None` yields zero hits instead of an unfiltered list.
- `ctx.mail.send(...)` is not called inside a `tx` block with the expectation of rollback; atomic mail delivery enqueues a job via `ctx.jobs.enqueue_in_tx(&mut tx, ...)`.
- Static read queries avoid unindexed full-table scans (`slabs check --explain` or `--strict-explain`), and any intentional table scan carries `// slabs:allow-scan: <reason>` on the same or preceding line.
- Domain-only `schema.sql` matches the latest SQL in `migrations/` (zero `[SCHEMA]` drift errors).

## Security, payloads, and HTML

- Every slab either calls `ctx.auth.require_session`, `require_admin`, `require_auth`, or `require_write_auth` on line 1 of `handle` or explicitly declares `.public()` on `SlabDef` (enforced as a hard `missing-auth-guard` error by `slabs check`). Protected slabs verify resource ownership or tenant scoping against `session.user_id`; review every `possible-idor` warning from `[security]` and add `// slabs:allow-unscoped: <reason>` only for genuinely public or shared resources.
- Auth, magic-link, and expensive endpoints call `ctx.rate_limit.check_in(namespace, key, max, window_secs)?` with isolated namespaces per route family.
- Upload and webhook slabs set explicit `.max_body_bytes(...)` limits and stream large blobs via `ctx.storage.put_stream(...)` / `get_stream(...)` instead of buffering entire payloads in RAM. Raster image upload slabs use `ctx.storage.put_image_stream(...)` / `put_scoped_image_stream(...)` or `slabs::storage::verify_image_magic_bytes(...)` so spoofed SVGs and HTML files cannot pass as images.
- App-specific environment variables use an app prefix (`MYAPP_*`), never `SLABS_*` (enforced by `unknown-slabs-env` in `[security]` and boot validation).
- State-changing endpoints rely on the Slabs Fetch Metadata and `Origin` CSRF checks. Only endpoints that authenticate a non-browser caller another way, such as signed inbound webhooks, declare `.skip_csrf()`.
- Slabs that delete data or change permissions verify an action token. Examples are account or organization deletion, member removal, role changes, and ownership transfer. Confirming POST forms render `html::action_token(&ctx.auth, &session.id, &Method::POST, path)` in a hidden `csrf_token` field and verify with `html::verify_action_token(&ctx.auth, &session.id, &Method::POST, uri.path(), &input.csrf_token)?`; `hx-delete` / `hx-put` / `hx-patch` buttons pass `htmx::action_token_headers(&ctx.auth, &session.id, &Method::DELETE, path)` in `hx-headers` and verify with `html::verify_action_token_header(&ctx.auth, &session.id, &Method::DELETE, uri.path(), &headers)?`. In `slabs manifest`, each of these slabs shows `(csrf_token)` next to its auth guard.
- User-authored Markdown is rendered with `html::render_markdown(&text)` rather than `PreEscaped(`. Any legitimate `PreEscaped(` outside `#[cfg(test)]` has a justifying `// slabs:allow-raw-html: <reason>` comment on the same or preceding line.
- Blob download slabs set safe `Content-Disposition` headers for untrusted uploads and do not serve user HTML or SVG inline under the app origin.
- No hardcoded secrets (Stripe live keys, Resend API keys, PEM private keys, or production placeholder secrets) exist anywhere in source or config files.
- `Cargo.toml` enforces `unsafe_code = "forbid"`, and no `unsafe {`, `unsafe fn`, or `#![allow(unsafe_code)]` appears in the codebase.
- Shared form edits that risk overwriting concurrent updates use an opt-in Optimistic Offline Lock (`version INTEGER NOT NULL DEFAULT 1`, `WHERE id = ? AND version = ?`, returning `SlabError::conflict(...)` `409 Conflict` when `rows_affected() == 0`) or a `fingerprint` check. Skip optimistic locks on append-only rows, hot counters, and CRDT collaborative documents.
- Browser-submitted HTML forms do not return bare `Err(SlabError::...)` for user-actionable `403`, `409`, `422`, or `429` failures (such as unverified email, conflicts, validation, or rate limits), because the static error-page middleware replaces those JSON responses with generic `public/{status}.html` pages when `Accept: text/html` is present. Render HTML (`htmx::form_error_response`) or flash-redirect (`htmx::flash_redirect` with `Flash::error`) when `htmx::wants_html(&headers)` is `true`, and cover the browser `Accept: text/html` case in tests.

## Reliability, formatting, and tests

- No `.unwrap()` or `.expect(` calls appear outside `#[cfg(test)]` in `slabs/` or `jobs/`.
- Every new or changed slab includes a co-located `#[cfg(test)] mod tests` block with at least one `#[test]` or `#[tokio::test]` using `crate::test_app().await` (enforced by fail-on-zero-tests in `slabs check --changed` / `--slab`).
- Run `slabs manifest --diff origin/main --fail-on-auth-downgrade` (or `--diff HEAD --fail-on-auth-downgrade`) to review added, removed, and changed routes, tables, and jobs and fail automatically on any `[SECURITY]` auth guard downgrade, newly enabled `skip_csrf`, or removed `csrf_token` check.
- Run `slabs fmt --check` (instead of `cargo fmt --check` alone, which skips `slabs/` and `jobs/`).
- Run `slabs doctor` and `slabs check --no-docs --strict-explain` (add `--verbose` to expand all collapsed `[security]` warnings; runs `[security]` including `possible-idor`, `[sql]` schema + `?`/`.bind(...)` count + `[SCHEMA]` drift, SQLite `EXPLAIN QUERY PLAN` gate, Clippy `-D warnings`, and parallel tests).
- When HTML pages, public routes, HTMX/SSE interactions, or `assets/behaviors/*.js` files changed, verify `tests/bombadil/*.ts` covers the new UI/security invariants and run `slabs verify ui`.
- When a change introduces or modifies a multi-step state machine, concurrent write race, or idempotent webhook/job workflow, verify it with a Stateright model and SQLite conformance test using the `verify-workflow` skill.
- When a change removes a workflow test, trace each property and reachability witness to its replacement. For Rung 3, check that both production-backed model exploration and SQLite conformance still run, including on dependency-only upgrades.
- Confirm bundled framework skills are current with `slabs skills sync --check` (run `slabs skills sync` after upgrading `slabs-cli`).
