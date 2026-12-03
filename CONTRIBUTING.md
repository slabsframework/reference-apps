# Contributing to Slabs example apps

Each example application in this repository is a standalone Slabs project inside its own directory (`campfire/`, `fizzy/`, `writebook/`). Keep the repository root minimal and put every dependency, migration, skill, and deploy file inside the app that owns it.

## Rules for every example app

1. **Keep apps self-contained.** Do not add a root `Cargo.toml` workspace or shared crate across apps. Every app must build, test, and containerize cleanly when copied out of this repository on its own.
2. **Follow the Slabs principles.** Put every HTTP endpoint in `slabs/<feature>/<action>.rs` and every background job in `jobs/<name>.rs`. Do not add `models/`, `controllers/`, `repositories/`, `services/`, or a central `routes.rs`.
3. **Use current framework capabilities.** Use UTC-timestamped migrations (`slabs new migration <name>`), auto-discovered schedules (`pub fn schedule() -> ScheduleDef`), `ctx.db.reader()` for reads, `ctx.db.begin().await?` for multi-step writes, streaming blobs and `.max_body_bytes(...)` for file routes, and `Db::explain_query_plan` in read-query tests.
4. **Keep `schema.sql` in sync and `assets/styles/app.css` gitignored.** Refresh `schema.sql` with `slabs db migrate` or `slabs db dump-schema` after adding a migration. Never commit compiled Tailwind CSS.
5. **Test every slab in isolation.** Every slab must carry co-located `#[cfg(test)] mod tests` using `crate::test_app().await`.

## Verification before opening a pull request

Run the full check inside each modified app directory:

```bash
cd campfire
slabs doctor
slabs fmt --check
slabs check --no-docs --strict-explain
```

All checks must pass with 0 errors, 0 warnings, 0 schema drift, and 0 full-table `SCAN`s.

## Pull request guidelines

- Keep pull requests focused on one app or one cross-cutting framework upgrade.
- Update the app's `README.md` if you add routes, environment variables, or deploy targets.
- Write plain, concrete prose without filler.
