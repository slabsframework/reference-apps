---
name: verify-ui-bombadil
description: Run Bombadil UI property-based testing against an ephemeral Writebook instance to verify real browser UX, theme, bookshelf covers, Grid+List TOC switching, reading room sidebar/breadcrumbs, and guest security invariants with zero Node.js runtime. Use after UI, layout, JS behavior, or book/leaf changes.
---

# Verify Writebook UI with Bombadil

Run autonomous property-based browser exploration against a freshly migrated, demo-seeded, isolated Writebook server using the standalone `bombadil` binary (zero Node.js runtime, zero `node_modules`).

- **Spec:** `tests/bombadil/writebook.ts`
- **Runner:** `scripts/verify-bombadil.sh`
- **Bombadil version verified:** `0.8.1` (`antithesishq/bombadil`)

## 1. One-command run

From `writebook/`:

```bash
./scripts/verify-bombadil.sh
```

Useful environment overrides:

```bash
# Longer exploration budget (default: 25s)
BOMBADIL_TIME_LIMIT=60s ./scripts/verify-bombadil.sh

# Persist the binary trace even on a passing run
BOMBADIL_TRACE=/tmp/writebook-bombadil.trace ./scripts/verify-bombadil.sh

# Point at an explicit slabs binary if not on PATH
SLABS_BIN=/path/to/slabs ./scripts/verify-bombadil.sh
```

## 2. Covered routes and invariants

### Routes explored (`DEMO_MODE=true`)

- `/` — Public bookshelf (`.wb-library` grid with vibrant OKLCH book covers, library search `<dialog>`)
- `/b/{book_id}/{slug}` — 2-column book overview with sticky cover sidebar, Grid/List TOC view toggle (`#toc-grid` / `#toc-list`), book search `<dialog>`, and chapter links
- `/b/{book_id}/{slug}/{leaf_id}/{leaf_slug}` — Reading room with collapsible left TOC `#sidebar`, breadcrumbs, section/page rendering, and Next/Previous chapter navigation

### Verified properties (`tests/bombadil/writebook.ts`)

| Property | Source | Invariant |
| --- | --- | --- |
| `noUncaughtExceptions` | Bombadil default | Zero uncaught browser JS exceptions |
| `noUnhandledPromiseRejections` | Bombadil default | Zero unhandled Promise rejections |
| `noConsoleErrors` | Bombadil default | Zero `console.error` calls |
| `noHttpErrorCodes` | Bombadil default | Zero HTTP 4xx/5xx responses across pages and assets |
| `noServerErrorPages` | Custom LTL | Rendered page is never empty and never displays HTTP 500, Rust panic, or internal error text |
| `noRawJsonLeaked` | Custom LTL | Visible page text never leaks raw API JSON or internal fields |
| `coreShellAndThemeIntact` | Custom LTL | Valid theme state, zero horizontal overflow (`scrollWidth <= innerWidth + 2`), and intact bookshelf (`.wb-library`), overview (`#book-toc`, Grid/List toggle), and reading room (`#header`, `#sidebar`) |
| `noAdminSecretsLeaked` | Custom LTL | Guests and read-only demo readers never see `DEMO-LOCKED` join codes or editor creation dialogs (`#new-page-dialog`, `#new-section-dialog`, `#new-picture-dialog`) |
