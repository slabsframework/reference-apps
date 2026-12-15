---
name: verify-workflow
description: Formal Stateright model checking and real-SQLite conformance testing for stateful Slabs workflows. Use when authoring or changing multi-step state machines, concurrent writes, optimistic locks, idempotent webhooks, retries, or checkout/booking/approval transitions.
---

# Verify a stateful Slabs workflow

Use this workflow to catch concurrency races, duplicate side effects, and illegal state transitions in application slabs and jobs without leaving Rust or maintaining a separate spec language. Run `slabs docs read workflow-verification` for the complete worked example.

## 1. Pick the right rung on the verification ladder

Use the cheapest tool that covers the failure class:

| Rung | Tool | Use when |
| --- | --- | --- |
| 1 | Rust types + `slabs check` (`[sql]`, `--explain`) + SQLite `CHECK`/`UNIQUE` | Single-row CRUD, schema validity, bind counts, index coverage, auth guards. |
| 2 | `proptest` (dev-dependency) | Pure value invariants: pricing/rounding math, parsers, slug/cursor round-trips, permission predicates. |
| 3 | **Stateright + SQLite conformance** (this skill) | Multi-step state machines, concurrent writers, optimistic locking (`version`), idempotent webhooks, retries, transactional outbox jobs. |
| 4 | Kani (optional) | Safety-critical pure Rust algorithms (ledger arithmetic, custom bit/crypto logic, overflow/panic freedom). |

**Done when:** You have confirmed the workflow involves state transitions, concurrent actors, retries, or outbox side effects (Rung 3). If Rung 1 or 2 covers it, stop here and write a normal co-located slab test or `proptest`.

### Replacing an existing model

Classify the failure mode before removing any tests. A webhook replay or two competing writers can require Rung 3 even when each request uses a single transaction.

- Map each old safety property and reachability witness to a named replacement or explain why the requirement changed. Check the bounds and failure paths, including retries and rollback.
- For Rung 3, replace a disconnected model in the same change with bounded Stateright exploration calling production logic and a live SQLite conformance test. Keep existing race tests. Report any uncovered property even if the remaining tests pass.
- Only downgrade to ordinary slab tests when the workflow fits Rung 1. Record why a competing write, replay, or retry cannot violate the invariant.

## 2. Extract a pure transition core

Separate pure transition rules from SQLite and HTTP I/O so both production handlers and the formal model execute the exact same function (zero spec drift):

- Define compact value types (`State`/`Snapshot`, `Command`, `SideEffect`, `Transition`, `TransitionError`) deriving `Clone, Copy, Debug, Eq, Hash, PartialEq`.
- Write a pure function `pub fn apply(current: Snapshot, cmd: Command) -> Result<Transition, TransitionError>` with no `AppCtx`, no SQL, no clock calls, and no `.unwrap()`/`.expect()`.
- **Placement (follow Slabs isolation rules):**
  - Single-slab workflow: keep `apply` in `slabs/<feature>/<action>.rs`.
  - Same-feature multi-slab or slab + job workflow: place `apply` in `slabs/<feature>/_state.rs` (imported via `super::_state::*` from sibling slabs and `crate::discovered_slabs::<feature>::_state::*` from `jobs/*.rs`).
  - Cross-folder workflow (such as API slabs in `slabs/cards/*` plus HTML form twins in `slabs/web/*_form.rs`, or workflows spanning `slabs/incidents/*`, `slabs/monitors/*`, and `slabs/webhooks/*`): place `apply` in a top-level helper `slabs/_<name>_state.rs` (imported via `crate::discovered_slabs::_<name>_state::*` from every slab and job without tripping `cross-slab-import`). Keep `models/` and `services/` absent.
- Keep each HTTP slab and job handler as a thin shell:
  1. Run line-1 auth, ownership, and rate-limit guards.
  2. Open `let mut tx = ctx.db.begin().await?;` (`BEGIN IMMEDIATE`).
  3. Claim any idempotency key (`INSERT OR IGNORE` or `ctx.webhooks.claim_idempotency_in_tx(&mut tx, ...)`).
  4. Read current state inside `tx`, check optimistic `version`, call `apply(current, cmd)?`.
  5. Persist with a guarded write (`UPDATE ... SET status = ?, version = ? WHERE id = ? AND version = ?`), returning `SlabError::conflict(...)` if `rows_affected() == 0`.
  6. Enqueue side effects inside the same transaction (`ctx.jobs.enqueue_in_tx(&mut tx, ...)`, `ctx.webhooks.dispatch_in_tx(&mut tx, ...)`, `ctx.audit.record_in_tx(&mut tx, ...)`).
  7. Commit with `tx.commit().await?;`.

**Done when:** Every write handler and background job participating in the workflow calls `apply` rather than duplicating transition branches.

## 3. Model concurrency and interleavings with Stateright

Add `stateright` as a dev-dependency only (zero production binary overhead):

```bash
cargo add --dev stateright
```

Write the Stateright `Model` in co-located `#[cfg(test)] mod tests` (for a single slab or `_state.rs`) or in `tests/<feature>_workflow.rs` (for multi-slab/job workflows):

1. **Call production `apply(...)` inside `Model::next_state`** so transition rules cannot drift from production code. An import alone proves nothing. Check that the model executes the production decision and that a deliberately broken decision produces a counterexample.
2. **Model the real interleavings:**
   - Two concurrent actors holding potentially stale snapshots (`ReadSnapshot { actor }`).
   - Optimistic version checks (`expected_version != db.version` -> conflict).
   - Duplicate webhook or client retries with the same idempotency key.
   - Open uncommitted transactions that may either commit or roll back before another actor runs.
   - Discrete logical clock ticks if timeouts, holds, or lease expiries govern transitions.
3. **Assert properties:**
   - `Property::always(...)` — **safety invariants** (at most one charge/fulfillment job, cancelled entities never fulfill, terminal states stay monotonic, uncommitted writes stay invisible, version advances monotonically).
   - `Property::sometimes(...)` — **reachability witnesses** for every normal, terminal, conflict, retry, and rollback branch (proves safety properties are not vacuously true).
   - `Property::eventually(...)` — **liveness** under weak fairness **only when** the workflow has leases, retries, timeouts, or multi-step external waits that could deadlock or stall. Skip a separate liveness model for 2-state or single-transaction CRUD transitions where `always` + `sometimes` + SQLite conformance already cover the risk.
4. **Budget the state space for fast `cargo test` runs (<1–2s):**
   - Bound to 1–2 domain entities, 2 concurrent actors, 1–2 distinct idempotency keys, and small integer types (`u8`).
   - Apply symmetry breaking (for example, emit slot `i` only after slot `i - 1` is active) and avoid storing strings or timestamps in `Model::State`.
   - Assert `checker.unique_state_count() > <non_trivial_floor>` so a misconfigured `actions()` cannot silently explore 1 state.

**Done when:** `checker.assert_properties()` passes for safety, reachability, and any applicable liveness check in under ~2 seconds, calling production `apply(...)` directly.

## 4. Pair with a real-SQLite conformance test

A Stateright model proves your transition logic and concurrency protocol; a conformance test proves your actual SQLite queries and constraints implement that protocol.

Add a `#[tokio::test]` using `crate::test_app().await` (or `Db::connect("sqlite::memory:")` + `Clock::fixed`):

1. **Trace equivalence:** Replay representative action sequences (happy path, invalid transitions, stale-version conflict, duplicate idempotency key, transaction rollback) against both the pure model step and the real SQLite execution function, asserting identical outcomes (`Ok` / `Conflict` / `IdempotentNoop` / `InvalidTransition`) and identical persisted `(status, version, outbox_job_count)` after every step.
2. **Stale-writer race:** Have Actor A and Actor B read the same `version`; commit A's transition; execute B's stale command and assert `409 Conflict` with zero mutation and zero extra enqueued jobs.
3. **Database backstop:** Verify `CHECK` and `UNIQUE` constraints in `migrations/` reject invalid statuses or duplicate idempotency keys even if a query bypasses `apply`.

**Done when:** Both Stateright and live SQLite conformance tests pass under `slabs fmt --check` and `slabs check --no-docs`.

## 5. Triage failures: real bug vs. model drift

When a Stateright property or conformance test fails:

1. Read the printed counterexample `Path[...]` step by step.
2. Translate that exact action sequence into a live SQLite test (`Clock::fixed` + `Db::begin()`).
   - **Live SQLite reproduces the violation:** Real production bug. Fix `apply(...)` or the SQL guard (`WHERE version = ?`, `INSERT OR IGNORE`, `BEGIN IMMEDIATE`), keep the property intact, and keep the SQLite reproducer as a regression test.
   - **Live SQLite rejects the bad transition via a stronger SQL guard:** Model drift. Tighten the model's SQL guard simulation to match the actual query, and verify with a temporary mutation that the property still turns red on a broken guard.
3. Keep safety properties intact; if business requirements intentionally change, document the updated invariant before editing the property.
