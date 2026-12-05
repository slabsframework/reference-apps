---
name: verify-ui-bombadil
description: Run Bombadil UI property-based testing against an ephemeral Campfire instance to verify real browser UX, theme, room navigation, FTS5 search, popovers, and non-admin security invariants with zero Node.js runtime. Use after UI, layout, JS behavior, or room-route changes.
---

# Verify Campfire UI with Bombadil

Run autonomous property-based browser exploration against a freshly migrated, demo-seeded, isolated Campfire server using the standalone `bombadil` binary (zero Node.js runtime, zero `node_modules`).

- **Spec:** `tests/bombadil/campfire.ts`
- **Runner:** `scripts/verify-bombadil.sh`
- **Bombadil version verified:** `0.8.1` (`antithesishq/bombadil`)

## 1. One-command run

From `campfire/`:

```bash
./scripts/verify-bombadil.sh
```

Useful environment overrides:

```bash
# Longer exploration budget (default: 25s)
BOMBADIL_TIME_LIMIT=60s ./scripts/verify-bombadil.sh

# Persist the binary trace even on a passing run
BOMBADIL_TRACE=/tmp/campfire-bombadil.trace ./scripts/verify-bombadil.sh

# Point at an explicit slabs binary if not on PATH
SLABS_BIN=/path/to/slabs ./scripts/verify-bombadil.sh
```

## 2. Covered routes and invariants

### Routes explored (`DEMO_MODE=true`)

- `/` — Sign-in and one-click demo visitor entry (`POST /web/demo-sign-in`)
- `/rooms/{room_id}` — Framed ONCE Campfire chat room, room switching pills (`General`, `Shipping`, `Design`), FTS5 sidebar search (`GET /web/search`), room info & attach native popovers, and sign-out (`POST /web/sign-out`)

### Verified properties (`tests/bombadil/campfire.ts`)

| Property | Source | Invariant |
| --- | --- | --- |
| `noUncaughtExceptions` | Bombadil default | Zero uncaught browser JS exceptions |
| `noUnhandledPromiseRejections` | Bombadil default | Zero unhandled Promise rejections |
| `noConsoleErrors` | Bombadil default | Zero `console.error` calls |
| `noHttpErrorCodes` | Bombadil default | Zero HTTP 4xx/5xx responses across pages and assets |
| `noServerErrorPages` | Custom LTL | Rendered page is never empty and never displays HTTP 500, Rust panic, or internal error text |
| `noRawJsonLeaked` | Custom LTL | Visible page text never leaks raw API JSON or `password_hash` / `join_code` fields |
| `coreShellAndThemeIntact` | Custom LTL | Valid theme state, zero horizontal overflow (`scrollWidth <= innerWidth + 2`), and intact home/room shell (`#nav`, `.cf-room-current`, `#feed`, `#sidebar`, `.cf-composer`, `.cf-room-pill`) |
| `noAdminSecretsLeaked` | Custom LTL | Unauthenticated and non-admin demo visitors never see `DEMO-LOCKED` join codes or `#campfire-info-popover` |
