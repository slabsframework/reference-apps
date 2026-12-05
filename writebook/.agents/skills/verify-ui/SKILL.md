---
name: verify-ui
description: Autonomous browser UI property-based testing with Bombadil against an ephemeral Slabs app. Use after UI, HTMX, SSE, layout, or client-behavior changes.
---

# Verify UI with Bombadil

Run autonomous browser exploration with [Bombadil](https://github.com/antithesishq/bombadil) against an isolated ephemeral instance of your Slabs app. No Node.js runtime is required; Bombadil ships as a standalone Rust binary.

## 1. Scaffold or customize your specification

`slabs new app` scaffolds `tests/bombadil/app.ts` automatically. For existing apps that do not yet have a spec under `tests/bombadil/`, scaffold one with:

```bash
slabs verify init
```

This creates `tests/bombadil/app.ts` with universal Slabs UI invariants:

- Zero uncaught browser exceptions, unhandled promise rejections, `console.error` logs, or HTTP 4xx/5xx asset errors.
- Zero server panic or 500 error pages.
- Visible `<main>` content and non-empty document title on every page.
- Zero horizontal layout overflow.
- Consistent `data-theme` / `html.dark` theme state.
- Zero raw JSON payloads leaked into visible DOM text.

Edit `tests/bombadil/app.ts` to add app-specific invariants (for example: unauthenticated routes must never render admin controls, live SSE containers must format events rather than dumping JSON, and dialogs/popovers must stay navigable).

## 2. Run autonomous UI verification

```bash
slabs verify ui
```

`slabs verify ui` automatically:

1. Compiles Tailwind CSS if `assets/input.css` is newer than `assets/styles/app.css` (or missing).
2. Boots an isolated ephemeral instance of your app (temporary SQLite database, migrations, optional `seeds.sql`, and free loopback port).
3. Waits for `GET /health/ready` to return HTTP 200.
4. Runs headless Bombadil against `tests/bombadil/*.ts` for `--time-limit` (default `25s`).
5. Cleans up the ephemeral process and temporary directory on exit.

Useful flags:

```bash
# Longer exploration window
slabs verify ui --time-limit 45s

# Target a specific specification file
slabs verify ui --spec tests/bombadil/beacon.ts

# Pass extra environment variables to the ephemeral app (repeatable)
slabs verify ui --env DEMO_MODE=true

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
