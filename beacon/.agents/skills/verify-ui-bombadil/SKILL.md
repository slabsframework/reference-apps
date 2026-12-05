---
name: verify-ui-bombadil
description: Run Bombadil UI property-based testing against an ephemeral Beacon instance to verify real browser UX, theme, navigation, live probe terminal, and unauthenticated security invariants with zero Node.js runtime. Use after UI, layout, JS behavior, or public-route changes.
---

# Verify Beacon UI with Bombadil

Run autonomous property-based browser exploration against a freshly migrated, seeded, isolated `slabs dev --ephemeral` Beacon server using the standalone `bombadil` binary (zero Node.js runtime, zero `node_modules`).

- **Spec:** `tests/bombadil/beacon.ts`
- **Runner:** `scripts/verify-bombadil.sh`
- **Bombadil version verified:** `0.8.1` (`antithesishq/bombadil`)
- **Sync commit (`git HEAD`):** `none (standalone workspace — not a git repository; record HEAD SHA here once initialized)`

## 1. One-command run

From the Beacon root (`/Users/sogamoso/Work/sogamoso/beacon`):

```bash
./scripts/verify-bombadil.sh
```

Useful environment overrides:

```bash
# Longer exploration budget (default: 25s)
BOMBADIL_TIME_LIMIT=60s ./scripts/verify-bombadil.sh

# Persist the binary trace even on a passing run
BOMBADIL_TRACE=/tmp/beacon-bombadil.trace ./scripts/verify-bombadil.sh

# Point at an explicit slabs binary if not on PATH or ../slabs/target/debug/slabs
SLABS_BIN=/path/to/slabs ./scripts/verify-bombadil.sh
```

The script automatically:
1. Picks a free loopback port on `127.0.0.1`
2. Boots Beacon via `slabs dev --ephemeral --bind 127.0.0.1:<port>` (migrated + seeded temp SQLite DB)
3. Polls `GET /health/ready` until `200 OK`
4. Runs `bombadil browser test --headless --exit-on-violation --time-limit <T> <origin> tests/bombadil/beacon.ts`
5. Tears down the ephemeral server process group and temp DB on exit (preserving the trace file whenever Bombadil exits non-zero)

### Prerequisite (macOS arm64)

Requires Google Chrome (`/Applications/Google Chrome.app`) and the standalone `bombadil` binary (`PATH` or `~/.local/bin/bombadil`):

```bash
mkdir -p ~/.local/bin
curl -fsSL -o ~/.local/bin/bombadil \
  https://github.com/antithesishq/bombadil/releases/download/v0.8.1/bombadil-aarch64-darwin
chmod +x ~/.local/bin/bombadil
~/.local/bin/bombadil --version
```

## 2. Covered routes and invariants

### Routes explored (unauthenticated)

- `/` — Public status page (hero status banner, `[data-live-badge]`, monitored services, `Detailed`/`Compact` view density toggle, `#probe-terminal` `Pause`/`Clear` controls, `Light`/`Dark`/`System` theme toggle)
- `/incidents` — Incident history and FTS5 search (`#incident-search` + `Search`)
- `/login` — Operator access shell (`#login-form`)

External monitor redirect links (`/go/*`) and auth/signup/subscribe submit buttons are intentionally excluded from clicks so exploration stays within the Beacon origin, stays unauthenticated, and does not trigger expected `422` validation errors on fuzz strings.

### Verified properties (`tests/bombadil/beacon.ts`)

| Property | Source | Invariant |
| --- | --- | --- |
| `noUncaughtExceptions` | Bombadil default | Zero uncaught browser JS exceptions |
| `noUnhandledPromiseRejections` | Bombadil default | Zero unhandled Promise rejections |
| `noConsoleErrors` | Bombadil default | Zero `console.error` calls |
| `noHttpErrorCodes` | Bombadil default | Zero HTTP 4xx/5xx responses across pages and assets |
| `noServerErrorPages` | Custom LTL | Rendered page is never empty and never displays HTTP 500, Rust panic, or internal error text |
| `noRawJsonLeaked` | Custom LTL | Hero `[data-live-badge]` stays `"Live"` with zero `{`/`}`/`":` tokens, and visible `document.body.innerText` never leaks raw status/SSE JSON fields (while allowing `<script id="beacon-status-data">`) |
| `publicPagesPreserveCoreShell` | Custom LTL | `/`, `/incidents`, and `/login` always keep visible `header nav[aria-label="Primary"]` (`Status`, `Incidents`, `Sign in`), visible `main#main-content`, `#probe-terminal` + `[data-live-badge]` on `/`, `#incident-search` on `/incidents`, and `#login-form` on `/login` |
| `validThemeAndLayout` | Custom LTL | `Light`/`Dark`/`System` toggle always has exactly one `aria-pressed="true"` button matching `<html data-theme>` / `<html class="dark">` (`system` -> `data-theme="system"` & no `.dark`; `dark` -> no `data-theme` & `.dark`; `light` -> neither) with unbroken layout (`scrollWidth <= innerWidth + 2`) and non-empty main content |
| `noAdminSettingsWhenUnauthenticated` | Custom LTL | Unauthenticated exploration never renders `/settings` links, admin branding/logo/webhook/token/bug-report forms, or `/logout` |

## 3. Interpreting exit codes and Bombadil traces

### Exit codes

- `0` — Run completed the full time limit with zero property violations.
- `2` — **Property violation detected.** Bombadil stops immediately (`--exit-on-violation`), prints the violated property name, the exact predicate, and the failing `pageSnapshot` counterexample, and preserves the binary trace file.
- `1` — CLI, browser launch, spec compilation, or server startup error.

### Inspecting a failing trace

On failure, `verify-bombadil.sh` prints the preserved `<trace>` path:

```bash
# 1. Print all explored states, URLs, actions, and violations in the terminal
bombadil trace <trace>

# 2. Inspect a narrow slice around the failing state (e.g. states 10..20) as JSON
bombadil trace --state 10..20 --json <trace>

# 3. Dump per-state PNG screenshots to a directory
bombadil trace --screenshots /tmp/beacon-screens <trace>

# 4. Open Bombadil's interactive timeline + before/after screenshot viewer
bombadil browser inspect <trace>
```

### Reproducing or shrinking a counterexample

Boot an ephemeral Beacon instance (`slabs dev --ephemeral --bind 127.0.0.1:4100`), then replay or minimize the failing trace:

```bash
# Replay exact action sequence from trace
bombadil browser test --headless --reproduce <trace> http://127.0.0.1:4100 tests/bombadil/beacon.ts

# Shrink a long failing trace to a minimal reproducer (experimental)
bombadil browser shrink --headless --trace <trace> --output-path /tmp/shrunk.trace http://127.0.0.1:4100 tests/bombadil/beacon.ts
```

## 4. Keeping the spec aligned

Whenever you add or change public routes, navigation links, theme attributes, or `#probe-terminal` selectors in `slabs/_layout.rs` or `slabs/status/show_status.rs`, update `tests/bombadil/beacon.ts` and re-run both:

```bash
./scripts/verify-bombadil.sh
slabs check --no-docs --strict-explain
```
