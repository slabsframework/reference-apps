# Contributing to Slabs Reference Apps

Each application in this repository is a standalone Slabs project inside its own directory (`beacon/`, `campfire/`, `fizzy/`, `writebook/`). Keep the repository root minimal and place every dependency, migration, skill, and deploy file inside the app that owns it. GitHub Actions mirrors each app directory to its standalone read-only repository under `slabsframework` after CI passes on `main`.

## What makes a good reference app

Open an issue to propose a new reference application before writing code. A strong candidate meets these criteria:

1. **Clear open-source licensing.** Original Slabs applications should be licensed under the MIT License. When rebuilding an existing application, the original must be published under an open-source or source-available license that permits building and publishing a reference implementation, and the app directory must include its own `LICENSE` or `LICENSE.md` file honoring those terms alongside an unofficial attribution notice. Do not clone proprietary software.
2. **Covers new parts of Slabs.** The app must exercise capabilities or architecture patterns of the Slabs framework that existing reference applications do not already cover (for example, S3 object storage, multi-step transactional outbox workflows, or new database adapters). Avoid adding an app that duplicates the same subset of features as `beacon/`, `campfire/`, `fizzy/`, or `writebook/`.
3. **Real-world production scope.** Prefer either recognizable production applications that other frameworks hold up as reference apps (such as the Ruby on Rails reference applications at [rubyonrails.org/docs/reference-apps](https://rubyonrails.org/docs/reference-apps)) or original real-world apps like `beacon/` that expose operational edge cases toy CRUD demos miss.

## Engineering rules for every app

1. **Keep apps self-contained.** Do not add a root `Cargo.toml` workspace or shared crate across apps. Every app must build, test, and containerize cleanly when copied out of this repository on its own.
2. **Follow the Slabs principles.** Put every HTTP endpoint in `slabs/<feature>/<action>.rs` and every background job in `jobs/<name>.rs`. Do not add `models/`, `controllers/`, `repositories/`, `services/`, or a central `routes.rs`.
3. **Track the latest Slabs release and adopt new features.** Keep all apps on the most recent published `slabs-framework` and `slabs-build` release, and update existing app code to use applicable new framework capabilities and guardrails (UTC-timestamped migrations via `slabs new migration <name>`, auto-discovered schedules `pub fn schedule() -> ScheduleDef`, `ctx.db.reader()` for reads, `ctx.db.begin().await?` for multi-step writes, streaming blobs and `.max_body_bytes(...)` for file routes, and `Db::explain_query_plan` in read-query tests).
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
