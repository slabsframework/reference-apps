# AGENTS.md

Fizzy is a standalone Slabs application (Kanban tracker with passwordless magic links, Bearer API tokens, board filters, signed webhooks, user bug reports, and an entropy schedule). Follow these rules when adding or changing endpoints, jobs, migrations, or templates.

## Core rules

1. Put every HTTP endpoint in `slabs/<feature>/<action>.rs` exporting `pub fn slab() -> SlabDef` and every background job in `jobs/<name>.rs` exporting `pub fn job() -> JobDef` (and optional `pub fn schedule() -> ScheduleDef`).
2. Do not create `models/`, `controllers/`, `repositories/`, `services/`, or a central `routes.rs`. Do not edit `src/lib.rs` to wire routes, jobs, or schedules. `build.rs` discovers them at compile time.
3. Duplicate small read queries and DTOs freely across slabs. Do not duplicate security invariants, rate limits, or multi-step write state machines across sibling API and HTML slabs; handle both formats in one slab or extract shared logic into `slabs/<feature>/_helpers.rs` (or a top-level `slabs/_*.rs` helper such as `slabs/_card_state.rs` when shared across features and jobs).
4. Read `schema.sql` before writing SQL. Create new migrations with `slabs new migration <name>` (UTC timestamp prefix) and refresh `schema.sql` with `slabs db migrate` or `slabs db dump-schema`.
5. Run read queries on `ctx.db.reader()`. Open multi-step mutations or writes that enqueue jobs with `let mut tx = ctx.db.begin().await?;` (`BEGIN IMMEDIATE`) and commit at the end.
6. Put auth, ownership, and rate-limit guards on line 1 of `handle`, or mark intentionally unauthenticated routes with `.public()` on `SlabDef` (`slabs check` fails on any route missing both). Use Axum 0.8 `{id}` and `{*path}` route syntax.
7. Render HTML with `maud!` and `html::Page` (via `slabs/_layout.rs`, or `html::document(...)` shorthand). Render untrusted Markdown with `html::render_markdown(&text)`. Keep compiled `assets/styles/app.css` gitignored.
8. Add co-located `#[cfg(test)] mod tests` at the bottom of every slab using `crate::test_app().await`.

## Offline version-matched docs

Run `slabs docs list` or `slabs docs read <topic>` (or `slabs docs path`) to read the exact Markdown guides bundled in the `slabs-framework` version pinned by `Cargo.lock`.

## Skills

Eight procedural Slabs skills live in `.agents/skills/` (with `.claude/skills` symlinked to `../.agents/skills`): `add-slab`, `add-migration`, `build-ui`, `review-slab`, `deploy-app`, `fix-incident`, `verify-ui`, and `verify-workflow`. Refresh framework skills after upgrades with `slabs skills sync`.

## Verification commands

```bash
slabs doctor
slabs fmt
slabs check --no-docs --strict-explain
slabs verify ui --env DEMO_MODE=true
```
