# Contributing to Slabs Reference Apps

Each application in this repository is a standalone Slabs project inside its own directory (`campfire/`, `fizzy/`, `writebook/`). Keep the repository root minimal and place every dependency, migration, skill, and deploy file inside the app that owns it.

## What makes a good reference app

Open an issue to propose a new reference application before writing code. A strong candidate meets these criteria:

1. **Open-source license parity.** The original application must be published under an open-source or source-available license that permits building and publishing a reference implementation, and each app directory must include its own `LICENSE` or `LICENSE.md` file honoring those terms alongside an unofficial attribution notice. Do not clone proprietary software.
2. **Covers new parts of Slabs.** The app must exercise capabilities or architecture patterns of the Slabs framework that existing reference applications do not already cover (for example, S3 object storage with image resizing, inbound signed webhooks, multi-step transactional outbox workflows, or public Markdown content negotiation). Avoid adding a second app that duplicates the same subset of features as `campfire/`, `fizzy/`, or `writebook/`.
3. **Recognizable real-world reference.** Prefer well-known production web applications that other frameworks hold up as reference apps, such as the Ruby on Rails reference applications listed at [rubyonrails.org/docs/reference-apps](https://rubyonrails.org/docs/reference-apps) (Campfire, Fizzy, Writebook). Real applications expose edge cases that toy CRUD demos miss.

## Engineering rules for every app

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
