# AGENTS.md: beacon (Slabs App)

- One use case is one self-contained slab in `slabs/<feature>/<action>.rs` (auto-discovered at compile time).
- Background jobs live in `jobs/<name>.rs`.
- Read `schema.sql` before writing raw parameterized SQL inside explicit transactions (`ctx.db.begin().await?`).
- Read version-matched offline framework documentation for your `Cargo.lock` with `slabs docs list` and `slabs docs read <topic>` (or `slabs docs path`).
- Bundled agent skills live in `.agents/skills/` (`add-slab`, `add-migration`, `review-slab`, `deploy-app`, `fix-incident`), with `.claude/skills` linked to `.agents/skills` for Claude Code.
- Run `slabs doctor`, `slabs fmt --check`, and `slabs check --no-docs` before finishing changes.
