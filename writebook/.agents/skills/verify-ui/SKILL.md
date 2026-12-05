---
name: verify-ui
description: Autonomous browser UI property-based testing with Bombadil against an ephemeral Slabs app. Use after UI, HTMX, SSE, layout, or client-behavior changes.
---

# Verify UI with Bombadil

Run autonomous browser exploration with [Bombadil](https://github.com/antithesishq/bombadil) against an isolated ephemeral instance of your Slabs app. No Node.js runtime is required; Bombadil ships as a standalone Rust binary.

## 1. Scaffold a specification (once per app)

If your app does not yet have a spec under `tests/bombadil/`, scaffold one:

```bash
slabs verify init
```

This creates `tests/bombadil/app.ts` with universal Slabs UI invariants:

- Zero uncaught browser exceptions, unhandled promise rejections, `console.error` logs, or HTTP 4xx/5xx asset errors.
- Zero server panic or 500 error pages.
- Visible `<main>` content and non-empty document title on every page.
- Zero horizontal layout overflow.
- Zero raw JSON payloads leaked into visible DOM text.

Edit `tests/bombadil/app.ts` to add app-specific invariants (for example: unauthenticated routes must never render admin controls, theme toggles must stay consistent with `html.dark` / `data-theme`, and live SSE containers must format events rather than dumping JSON).

## 2. Run autonomous UI verification

```bash
slabs verify ui
```

`slabs verify ui` automatically:

1. Boots an isolated ephemeral instance of your app (temporary SQLite database, migrations, optional `seeds.sql`, and free loopback port).
2. Waits for `GET /health/ready` to return HTTP 200.
3. Runs headless Bombadil against `tests/bombadil/*.ts` for `--time-limit` (default `25s`).
4. Cleans up the ephemeral process and temporary directory on exit.

Useful flags:

```bash
# Longer exploration window
slabs verify ui --time-limit 45s

# Target a specific specification file
slabs verify ui --spec tests/bombadil/beacon.ts

# Test an already-running local dev server instead of booting an ephemeral sandbox
slabs verify ui --url http://127.0.0.1:3000

# Save the trace file even on success
slabs verify ui --trace /tmp/ui.trace
```

## 3. Triage a violation

When Bombadil finds a violation, `slabs verify ui` exits non-zero and preserves the `.trace` file:

```bash
bombadil trace <trace_path>
bombadil browser inspect <trace_path>
```

1. Read the sequence of clicks, scrolls, and navigations leading to the violated property.
2. Add a co-located regression test in the owning `slabs/<feature>/<action>.rs` file.
3. Fix the root cause and re-run both `slabs check --no-docs` and `slabs verify ui`.
4. Never weaken a property to silence a real UI failure.
