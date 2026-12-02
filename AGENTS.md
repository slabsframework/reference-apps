# AGENTS.md

This workspace holds three full-stack Rust web applications (`campfire`, `fizzy`, and `writebook`) built with [`sogamoso/slabs`](https://github.com/sogamoso/slabs). Follow these rules when adding or updating endpoints, jobs, migrations, or views in any app.

## Core rules

1. **One use case per file.** Put every HTTP endpoint in `<app>/slabs/<feature>/<action>.rs` exporting `pub fn slab() -> SlabDef`, and every background job in `<app>/jobs/<name>.rs` exporting `pub fn job() -> JobDef`. Each slab owns its input and output structs, validation, raw SQL, transaction boundary, side effects, and co-located `#[cfg(test)] mod tests`.
2. **No shared MVC layers.** Do not create `models/`, `controllers/`, `repositories/`, `services/`, or a central `routes.rs`. Do not edit `src/lib.rs` to wire up a new endpoint or job; `build.rs` discovers files under `slabs/` and `jobs/` at compile time.
3. **Prefer small duplication over shared modules.** Repeat small SQL queries and structs across slabs so parallel contributors can add endpoints without merge conflicts. Files starting with `_` and `mod.rs` are skipped by `slabs-build`.

## Database and transactions

1. **Read `<app>/schema.sql` first.** `schema.sql` lists every table, column, and index for the app.
2. **Use parameterized SQL only.** Run queries with `sqlx::query` or `sqlx::query_as`. Escape FTS5 search input with `slabs::db::fts5_query`.
3. **Use the right pool.** Run read-only queries on `ctx.db.reader()`. Open multi-step mutations or writes that enqueue jobs with `let mut tx = ctx.db.begin().await?;` (`BEGIN IMMEDIATE` on the writer pool) and commit at the end.
4. **Commit side effects atomically.** Queue background jobs inside `tx` with `ctx.jobs.enqueue_in_tx(&mut tx, ...)` and webhooks with `ctx.webhooks.dispatch_in_tx(&mut tx, ...)`.

## HTTP, auth, and frontend

1. **Use Axum 0.8 route syntax.** Write path parameters as `{id}` and wildcards as `{*path}`.
2. **Guard handlers on line 1.** Call `ctx.auth.require_session(&jar).await?`, `ctx.auth.require_admin(&jar).await?`, `ctx.auth.require_auth(&jar, &headers).await?`, or `ctx.auth.require_write_auth(&jar, &headers).await?` at the top of `handle`.
3. **Render HTML with Maud.** Use `maud!` and `html::document(title, &ctx.assets.stylesheet_urls(), &ctx.assets.behavior_urls(), body)`. Render user-authored Markdown with `html::render_markdown(&text)`.

## Verification commands

Because `slabs/` and `jobs/` are loaded via `include!` from `$OUT_DIR/discovered_slabs.rs`, `cargo fmt` does not format them automatically. Run both formatters before committing:

```bash
mise exec -- cargo fmt --all
mise exec -- rustfmt --edition 2021 campfire/slabs/*/*.rs campfire/jobs/*.rs fizzy/slabs/*/*.rs fizzy/jobs/*.rs writebook/slabs/*/*.rs writebook/jobs/*.rs

mise exec -- cargo fmt --all -- --check
mise exec -- rustfmt --edition 2021 --check campfire/slabs/*/*.rs campfire/jobs/*.rs fizzy/slabs/*/*.rs fizzy/jobs/*.rs writebook/slabs/*/*.rs writebook/jobs/*.rs
mise exec -- cargo clippy --workspace --all-targets -- -D warnings
mise exec -- cargo nextest run --workspace
```
