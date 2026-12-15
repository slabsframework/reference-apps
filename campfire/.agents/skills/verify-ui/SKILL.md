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

This creates `tests/bombadil/app.ts` with default Slabs UI invariants:

- Zero uncaught browser exceptions, unhandled promise rejections, `console.error` logs, or HTTP 4xx/5xx asset errors.
- Zero server panic or 500 error pages.
- Any `<main>` present stays visible and nonempty; every page has a nonempty document title.
- Zero horizontal layout overflow.
- Consistent `data-theme` / `html.dark` theme state.
- Zero raw JSON payloads leaked into visible DOM text.
- Visible open dialogs have a name through `aria-labelledby`, `aria-label`, or `title`.
- Visible controls explicitly marked `aria-invalid="true"` with `aria-errormessage` reference visible, nonempty error elements.

Edit `tests/bombadil/app.ts` to add app-specific invariants (for example: unauthenticated routes must never render admin controls, live SSE containers must format events rather than dumping JSON, and dialogs/popovers must stay navigable).

`slabs skills sync` refreshes guidance, not app-owned test specifications. For an existing app, merge the new checks into its spec deliberately; keep its custom properties. The dialog/error checks are narrow DOM checks, not a complete accessible-name computation or screen-reader audit. They do not require custom error markup for native browser validation, and do not prove keyboard interaction, announcements, contrast, or focus restoration.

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

## 3. Exercise the changed interaction deliberately

Random exploration does not guarantee a keyboard path or a media preference was exercised. For UI changes, run the relevant targeted scenarios below against the ephemeral app. Use actual browser keyboard input: dispatching `new KeyboardEvent(...)` does not invoke native Tab, Enter, or Escape behavior.

`tests/bombadil/ui-checks.js` contains dependency-free ES module helpers for a browser test runner. Import it in a test page or evaluate its functions through the runner; it is test code and should not be shipped in app assets. Call `auditDocument()` after a settled update. The other helpers take selectors and return serializable state, so a runner can assert behavior after its own input actions:

```js
dialogState("#delete-dialog");
// { open, named, focusInside, activeId }
associatedErrorState("#email");
// { invalid, associated, errorText, missingIds }
layoutState();
// { fitsViewport, overflowPx }
motionState([".drawer", ".decorative-transition"]);
// { reducedMotion, offenders }
```

Choose scenario selectors from the rendered application; these examples are not mandatory app IDs.

- **Dialog:** Focus its trigger with Tab, activate with Enter, and assert `open`, `named`, and `focusInside`. Press Tab and Shift+Tab through the boundary and confirm focus stays inside a modal. Press Escape and assert closure and focus on the original trigger. Reopen and use the close button. Repeat after a real HTMX update that replaces the trigger; check the new trigger receives focus and a click opens only once. If a swap removes the entire dialog, assert the documented fallback focus target instead.
- **Form errors:** Submit a value that passes native HTML constraints but fails server validation. After the actual 422 fragment swap, assert the value is retained, `invalid` and `associated` are true, and `errorText` contains the expected server message. Generic help text alone must not satisfy this assertion. Correct and resubmit; verify the stale invalid state and error message disappear. Native validation should still reject an empty required field without an unnecessary request.
- **Responsive navigation and tables:** Check at a narrow viewport and after enlarging text to 200%, including a long navigation label or cell value. Require `layoutState().fitsViewport`; local table scrolling is permitted. Confirm all controls remain operable and visible, with no clipped labels. A root font-size change is a useful automated probe, but does not replace testing actual browser text enlargement when the app uses fixed pixel font sizes.
- **Reduced motion:** Emulate `prefers-reduced-motion: reduce`, operate the changed component, and assert the preference is active and motion is removed for the exact decorative elements the recipe promises to disable. `motionState` checks computed durations only; inspect view-transition pseudo-elements separately when used. Do not ban every transition globally: some apps intentionally retain non-motion feedback.
- **Streaming pages and browser history.** Navigate between full pages enough times to expose leaked connections. Exercise Back and Forward with a persisted `pageshow`. Check one active stream per owner, one delivery per subscription, a refresh of missed changes, and intact drafts. After sign-out, check that history cannot restore private access. The Slabs HTMX extension emits `slabs:sse-restored` after a suspended stream reopens.
- **Live updates:** Observe the stable live-region element before triggering a real SSE or HTMX update. Assert its identity is preserved, its message changes to the expected short summary, and focus stays on the user's control. Exercise the disconnected/retry state. DOM assertions establish announcement markup and mutation timing; manually test a screen reader to verify what is actually spoken.

The framework repository's `evals/ui` harness demonstrates browser-driven checks with real keyboard input and guided/unguided tasks. Run the app's scenario tests in addition to `slabs verify ui`; passing a random exploration run alone does not establish these behaviors.

## 4. Triage an incomplete run or property violation

A normal time limit can pass. A deadline reached while waiting for the browser driver produces `INCOMPLETE`, even if Bombadil exited zero. Slabs also rejects missing, unreadable, or empty traces. An isolated warning followed by successful progress can still pass.

Slabs exits nonzero for incomplete runs and property violations. Inspect the preserved trace when available:

```bash
bombadil trace <trace_path>
bombadil browser inspect <trace_path>
```

For `INCOMPLETE`, check the last action and timestamp. A slow final action can exhaust the remaining budget. Repeat with a longer limit to distinguish that case from a recurring stall. If room or page switches accumulate live SSE connections, check that the old page releases its stream and that restored pages resume live updates.

For a property violation:

1. Read the sequence of clicks, scrolls, and navigations leading to the violated property.
2. Add a co-located regression test in the owning `slabs/<feature>/<action>.rs` file.
3. Fix the root cause and re-run both `slabs check --no-docs` and `slabs verify ui`.
4. Never weaken a property to silence a real UI failure.
