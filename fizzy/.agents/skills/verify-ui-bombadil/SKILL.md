---
name: verify-ui-bombadil
description: Run Bombadil UI property-based testing against an ephemeral Fizzy instance to verify real browser UX, theme, 3-zone Kanban board, collapsible columns, card detail dialog, live filters, and security invariants with zero Node.js runtime. Use after UI, layout, JS behavior, or board/card changes.
---

# Verify Fizzy UI with Bombadil

Run autonomous property-based browser exploration against a freshly migrated, demo-seeded, isolated Fizzy server using the standalone `bombadil` binary (zero Node.js runtime, zero `node_modules`).

- **Spec:** `tests/bombadil/fizzy.ts`
- **Runner:** `scripts/verify-bombadil.sh`
- **Bombadil version verified:** `0.8.1` (`antithesishq/bombadil`)

## 1. One-command run

From `fizzy/`:

```bash
./scripts/verify-bombadil.sh
```

Useful environment overrides:

```bash
# Longer exploration budget (default: 25s)
BOMBADIL_TIME_LIMIT=60s ./scripts/verify-bombadil.sh

# Persist the binary trace even on a passing run
BOMBADIL_TRACE=/tmp/fizzy-bombadil.trace ./scripts/verify-bombadil.sh

# Point at an explicit slabs binary if not on PATH
SLABS_BIN=/path/to/slabs ./scripts/verify-bombadil.sh
```

## 2. Covered routes and invariants

### Routes explored (`DEMO_MODE=true`)

- `/` — Passwordless magic-link sign-in shell and one-click demo visitor sign-in (`POST /web/demo-sign-in`)
- `/boards/{board_id}` — 3-zone Fizzy Kanban board (`Not Now`, `Maybe?`, colored workflow columns, `Done`), collapsible column pills, HTMX card detail `<dialog id="card-dialog">` (`GET /web/cards/{id}`), live filter toolbar (`GET /web/boards/{id}/cards`), keyboard shortcuts popover, and sign-out (`POST /web/sign-out`)

### Verified properties (`tests/bombadil/fizzy.ts`)

| Property | Source | Invariant |
| --- | --- | --- |
| `noUncaughtExceptions` | Bombadil default | Zero uncaught browser JS exceptions |
| `noUnhandledPromiseRejections` | Bombadil default | Zero unhandled Promise rejections |
| `noConsoleErrors` | Bombadil default | Zero `console.error` calls |
| `noHttpErrorCodes` | Bombadil default | Zero HTTP 4xx/5xx responses across pages and assets |
| `noServerErrorPages` | Custom LTL | Rendered page is never empty and never displays HTTP 500, Rust panic, or internal error text |
| `noRawJsonLeaked` | Custom LTL | Visible page text never leaks raw API JSON or internal error objects |
| `coreShellAndThemeIntact` | Custom LTL | Valid theme state, zero page-level horizontal overflow (`scrollWidth <= innerWidth + 2`), and intact sign-in or board shell (`#board-filter-form`, `#card-dialog`, `#fizzy-shortcuts-popover`) |
| `noAdminSecretsLeaked` | Custom LTL | Unauthenticated and demo visitors never see `DEMO-LOCKED` workspace join codes |
