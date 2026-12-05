---
name: verify-model
description: Exhaustive backend state-machine and concurrency model checking with Stateright (`tests/formal_*.rs`). Use when adding or auditing multi-step write state machines, optimistic locking, background job races, transactional idempotency, or fractional list ordering.
---

# Verify Backend State Machines with Stateright

Use [Stateright](https://docs.rs/stateright) to exhaustively check domain state machines and concurrency interleavings in pure Rust (`tests/formal_*.rs`). Models run inside normal `slabs check` / `cargo nextest run` and via `slabs verify model` with zero external runtimes.

## 1. When to write a formal model

Add a `tests/formal_<domain>.rs` model whenever a feature coordinates state across concurrent requests, background jobs, or external retries:

- **Optimistic offline locking**: `WHERE id = ? AND version = ?` or `expected_fingerprint` conflict checks on shared records.
- **`BEGIN IMMEDIATE` TOCTOU boundaries**: any flow that performs work outside a transaction (HTTP probe, Argon2id hash, pre-check query) before mutating inside `ctx.db.begin().await?`.
- **Idempotent transitions & webhooks**: `INSERT OR IGNORE` + `rows_affected() > 0` guards, `claim_idempotency_in_tx`, replay windows, and duplicate-event suppression.
- **Fractional list positioning**: `slabs::prelude::position::between` neighbor validation and concurrent drag-and-drop reorders.
- **Job leasing & SLA timers**: delayed escalations, entropy sweeps, retries, and crash recovery.

## 2. Set up the model test

1. Add Stateright under `[dev-dependencies]` in `Cargo.toml`:

```toml
[dev-dependencies]
stateright = "0.31"
```

2. Create `tests/formal_<domain>.rs` mirroring your real SQL transaction boundaries:
   - Keep every pre-transaction read or I/O step as a **separate action** from the `BEGIN IMMEDIATE` commit action so Stateright explores every interleaving in between.
   - Invoke pure production helpers directly inside the model (for example `slabs::prelude::position::between`) so the proof covers real math and edge cases.
   - Bound the state space cleanly (`max_steps` / finite entities) so exhaustive BFS finishes in milliseconds while exploring hundreds to thousands of unique states.

3. Follow the **dual-test pattern** in every `tests/formal_<domain>.rs`:
   - **Positive exhaustive proof**: run `model.checker().spawn_bfs().join()`, call `checker.assert_properties()` with `Property::always` safety invariants and `Property::sometimes` reachability witnesses, and assert `checker.unique_state_count() >= N` so the model never silently collapses to a trivial graph.
   - **Negative counterexample test**: toggle off the critical guard (for example, check before `BEGIN IMMEDIATE`, omit `rows_affected() > 0`, or skip adjacency validation) and assert `checker.discovery("<invariant_name>").is_some()` to prove your model actually catches the bug.

4. Keep strict Slabs Clippy lints happy in `tests/formal_*.rs`:
   - `Property::always` / `Property::sometimes` expect function pointers (`|model, state| ...`); never capture `self` in the closure.
   - Avoid `.unwrap()`, `.expect()`, and `slice[idx]` inside `impl Model` and helper functions (only `#[test]` functions are exempted by `clippy.toml`).

## 3. Run and triage

```bash
# Run all discovered tests/formal_*.rs models
slabs verify model

# Run a single formal model target
slabs verify model --model formal_incident_lifecycle
```

When Stateright finds a counterexample:

1. Read the minimal action trace returned by `checker.discovery(...)` to see the exact interleaving that broke the invariant.
2. Reproduce the failure in a co-located SQLite test inside the owning `slabs/<feature>/<action>.rs` or `jobs/<name>.rs`.
3. Fix the root cause (typically moving a check inside `BEGIN IMMEDIATE`, adding a `version`/`fingerprint` or `rows_affected() > 0` guard, or validating neighbor adjacency).
4. Re-run `slabs verify model` and `slabs check --no-docs`. Never weaken an invariant to silence a real concurrency bug.
