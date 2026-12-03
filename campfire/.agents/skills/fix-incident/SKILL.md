---
name: fix-incident
description: Closed-loop procedure for triaging, reproducing, and fixing production runtime errors and performance bottlenecks reported in slabs_incidents and /_slabs/metrics.
---

# Fix an incident

Follow every step in order to turn a production error or slow route into a verified pull request with a co-located regression test. Do not guess across the whole codebase; use the incident metadata to jump straight to the owning slab or job file. Run `slabs docs read principles` for why each endpoint is a self-contained Transaction Script.

## 1. Pull active incidents and slowest routes

Run `slabs docs read incidents-and-performance` if you need the version-matched incident endpoint and metrics schema for your `Cargo.lock`. Set `SLABS_URL` and `SLABS_METRICS_TOKEN` (or pass `--url` and `--token`), then pull both active incidents (`open` and `reopened`) and live per-route latency percentiles:

```bash
slabs incidents list --json
slabs incidents perf --json
```

`slabs incidents list` defaults to `--status active` (returning `open` and `reopened` incidents). Pass `--status open|reopened|resolved|all` when inspecting specific states. Prioritize active runtime errors (`http_5xx`, `panic`, `job_dead`, `user_bug_report`) by occurrence count, then inspect `slow_request`, `slow_job`, and the slowest `p95` routes in the performance report.

## 2. Inspect the single incident

Fetch the full record for the target incident:

```bash
slabs incidents show <id>
```

Record these fields before opening any source file:

- `source_file`: the exact slab or job file that owns the behavior (for example `slabs/rooms/send_message.rs` or `jobs/send_email.rs`).
- `route_pattern`: the matched Axum route pattern, if applicable.
- `git_sha`: the deployed commit where the incident occurred.
- `fingerprint`: the deduplication key to reference in your commit message and pull request.
- `context_json`, `detail`, `repro_hint`, and `repro_test`: request parameters, status, latency, backtrace excerpt, curl hint, and a ready-to-paste failing test skeleton.

## 3. Read only that single source file and `schema.sql`

Because each Slabs endpoint or background job is a self-contained Transaction Script, read only:

1. The `source_file` reported by the incident.
2. Domain-only `schema.sql` in the application directory.

Avoid scanning unrelated slabs or introducing shared helper abstractions to fix a localized bug.

## 4. Diagnose the root cause

Match the incident kind to its failure class:

- **Runtime errors (`http_5xx`, `panic`, `job_dead`, `user_bug_report`):**
  - Check slice indexing, integer conversions, and `Option`/`Result` handling for panic paths or missing `?` conversions to `SlabError`.
  - Check SQLite constraint violations (`UNIQUE`, `FOREIGN KEY`, `NOT NULL`, `CHECK`) against `schema.sql`.
  - For `job_dead` records, check invalid JSON payloads, payload deserialization, idempotency, and unhandled upstream or SMTP/HTTP errors.
  - For `user_bug_report` records submitted via your app's bug-report slab, inspect the reporter metadata, sanitized `referer_path`, and scoped attachments in `context_json`.
  - Correlate structured `tracing` logs by filtering on `slab_file` and `X-Request-Id`.
- **Performance bottlenecks (`slow_request`, `slow_job`, high `p95` latency):**
  - Run `slabs check --slab <feature>/<action> --explain` or `Db::explain_query_plan` inside a test to spot SQLite `SCAN` full table scans that need a covering or composite index.
  - Check for N+1 queries executed inside loops and replace them with a single parameterized `JOIN` or `WHERE ... IN (...)` query.
  - Check for unbounded `SELECT` queries and switch them to keyset pagination (`CursorPage`).
  - Verify CPU-heavy work (password hashing, image decoding, archive generation) runs inside `tokio::task::spawn_blocking`.

## 5. Add a failing co-located test first

Open the `#[cfg(test)] mod tests` block at the bottom of the same `source_file` and paste the `repro_test` skeleton from `slabs incidents show <id>` (using `crate::test_app().await`):

- For runtime errors, reproduce the failing request, payload, or job input and assert the expected status code and state.
- For performance bottlenecks, run `explain_query_plan` on the slow query and assert it uses an index (`USING INDEX`) rather than scanning the full table (`SCAN`).

Run the targeted slab check and confirm it fails before editing production code:

```bash
slabs check --slab <feature>/<action> --explain
```

## 6. Implement the fix, verify, open a PR, and resolve

1. Apply the minimal fix inside `source_file`. If the fix adds a database index, follow `add-migration`: generate a UTC-timestamped file with `slabs new migration <name>` and apply it with `slabs db migrate` (which automatically refreshes domain-only `schema.sql`, or run `slabs db dump-schema` offline).
2. Run targeted verification first, then the full suite:
   ```bash
   slabs check --slab <feature>/<action> --explain
   slabs check --no-docs --explain
   ```
3. Open a pull request that cites both the incident ID (`inc_...`) and `fingerprint` in the description.
4. After deploying the fix to production, mark the incident resolved with the deployed commit SHA:
   ```bash
   slabs incidents resolve <id> --sha <git_sha>
   ```
