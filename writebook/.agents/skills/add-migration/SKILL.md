---
name: add-migration
description: Procedure for adding SQLite database schema migrations in a Slabs application and keeping domain-only schema.sql and offline SQLx metadata in sync.
---

# Add a database migration

Follow every step in order so `migrations/`, `schema.sql`, and any `.sqlx/` cache stay consistent and rollbacks remain safe. Run `slabs docs read principles` for why raw SQL and `schema.sql` are the source of truth.

## 1. Check existing migrations

List `migrations/` and read `schema.sql` to see the current domain schema. For exact migration, FTS5, and WAL conventions matching your `Cargo.lock` version, run `slabs docs read sql-and-migrations`. Never modify an already-applied migration file; generate a new UTC-timestamped file with `slabs new migration <name>`.

## 2. Design for expand-and-contract rollbacks

Production deployments may need to roll back to the previous container image in seconds. Avoid breaking the previous binary on the first deploy:

- **Expand first:** add nullable columns, columns with `DEFAULT` values, new tables, and new indexes. Ship code that reads and writes both shapes if renaming or replacing a column.
- **Contract later:** drop obsolete columns, tables, or tight constraints in a follow-up migration after the new binary is stable in production.

## 3. Generate and write the migration SQL

Run:

```bash
slabs new migration <name>
```

This creates `migrations/<YYYYMMDDHHMMSS>_<slug>.sql` using a UTC timestamp so parallel agents never collide on migration numbers.

- Use explicit `NOT NULL`, `PRIMARY KEY`, `FOREIGN KEY (...) REFERENCES ... ON DELETE CASCADE`, and indexes for common `WHERE` and `ORDER BY` columns.
- Never `ALTER TABLE ... ADD COLUMN` with both `REFERENCES` and a non-NULL `DEFAULT`. SQLite 3.46 rejects that on a non-empty table (`Cannot add a REFERENCES column with non-NULL default value`) even though an empty test database accepts it. `slabs check` reports `sqlite-add-column-fk`. Add `NOT NULL DEFAULT` without `REFERENCES`, or add a nullable column and backfill.
- Avoid colliding with the 12 framework system tables (`slabs_sessions`, `slabs_magic_links`, `slabs_access_tokens`, `slabs_jobs`, `slabs_mail_outbox`, `slabs_blobs`, `slabs_cache`, `slabs_webhooks`, `slabs_webhook_deliveries`, `slabs_idempotency_keys`, `slabs_audit_log`, `slabs_incidents`).
- For full-text search tables, use SQLite `CREATE VIRTUAL TABLE ... USING fts5(...)` and update the index inside the same `BEGIN IMMEDIATE` transaction.

## 4. Apply migrations and keep `schema.sql` in sync

`slabs db migrate` applies pending SQLite migrations and automatically refreshes domain-only `schema.sql` (excluding framework `slabs_*` system tables) in local development. Pass `--no-dump` (or set `SLABS_ENV=staging|production`) to skip writing `schema.sql`.

```bash
slabs db migrate --database-url sqlite://dev.db?mode=rwc
```

You can also regenerate domain-only `schema.sql` deterministically offline from `migrations/` without a live database:

```bash
slabs db dump-schema
```

## 5. Refresh compile-time SQLx cache (if used)

If the app uses `sqlx::query!` or `sqlx::query_as!` macros, regenerate `.sqlx/`:

```bash
slabs db prepare
```

## 6. Run the verification suite

Every test boots a fresh in-memory SQLite database from `migrations/`, and `slabs check` automatically catches any `schema.sql` drift (`[SCHEMA]`) and validates static SQL queries against the schema:

```bash
slabs check --no-docs
```
