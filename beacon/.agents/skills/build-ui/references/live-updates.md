# Live HTML updates with HTMX and SSE

Use SSE for notifications of server-owned state. Render an initial snapshot in the GET
page so the content remains useful without a stream. Keep the stream connection and
status region outside the fragment being replaced. Never replace a focused editor just
because another user changed a list.

## Maud rendering helper

This example refreshes a read-only list when the server publishes a `projects-changed`
event. It deliberately refetches an authoritative snapshot instead of appending events,
so reconnects and duplicate notifications cannot duplicate rows.

```rust
use slabs::prelude::*;

fn live_projects(snapshot: Markup) -> Markup {
    maud! {
        section id="projects-live" hx-ext="sse" sse-connect="/projects/events"
                data-live-projects {
            h2 { "Recent projects" }
            p id="projects-status" role="status" aria-live="polite" aria-atomic="true" {}
            a href="/projects" hx-get="/projects/list" hx-target="#projects-list"
              hx-swap="innerHTML" { "Refresh projects" }
            div id="projects-list" hx-get="/projects/list"
                hx-trigger="sse:projects-changed, projects-reconnected"
                hx-swap="innerHTML" hx-sync="this:queue last" {
                (snapshot)
            }
        }
    }
}
```

Use `.with_htmx(true).with_sse(true)` when starting from `Page::bare`. Keep the SSE
extension on the section and the list inside it. `/projects/list` returns the list
fragment for HTMX and a full page for normal navigation. The event-stream slab checks
session and tenant permissions before subscribing to a tenant-scoped topic. Check the
same permissions again in the snapshot slab.

The writer may publish a small invalidation event with `ctx.realtime.publish_text(...)`
after commit. Do not publish uncommitted state. Where delivery must survive a crash,
queue the notification inside the domain transaction and publish from the job. SSE is
not a durable event ledger; refresh snapshots after reconnect and provide a manual link.
If instead using `sse-swap` to deliver markup directly, publish escaped Maud HTML with
`publish_html`, not JSON or untrusted raw strings.

## External behavior: `assets/behaviors/live-projects.js`

```js
let announcementTimer;
function statusFor(section, message) {
  const status = section.querySelector('[role="status"]');
  if (status) status.textContent = message;
}

// The extension emits this on the connection element, including reconnects.
document.addEventListener("htmx:sseOpen", (event) => {
  const section = event.target.closest?.("[data-live-projects]");
  const list = section?.querySelector("#projects-list");
  if (!list) return;
  statusFor(section, "Live updates connected.");
  list.dispatchEvent(new CustomEvent("projects-reconnected", { bubbles: true }));
});

document.addEventListener("htmx:sseError", (event) => {
  const section = event.target.closest?.("[data-live-projects]");
  if (section) statusFor(section, "Live updates interrupted. You can still refresh projects.");
});

// A background refresh must not remove a focused link or an in-progress edit.
// The explicit refresh link is outside the list, so it remains usable.
document.addEventListener("htmx:beforeRequest", (event) => {
  const list = event.detail.elt;
  if (!(list instanceof Element) || list.id !== "projects-list") return;
  if (list.contains(document.activeElement)) {
    event.preventDefault();
    const section = list.closest("[data-live-projects]");
    if (section) statusFor(section, "Updates available. Use Refresh projects when ready.");
  }
});

document.addEventListener("htmx:afterRequest", (event) => {
  const target = event.detail.target;
  if (!(target instanceof Element) || target.id !== "projects-list" ||
      !event.detail.failed) return;
  const section = target.closest("[data-live-projects]");
  if (section) statusFor(section, "Could not refresh projects. Try Refresh projects again.");
});

document.addEventListener("htmx:afterSwap", (event) => {
  const list = event.detail.target;
  if (!(list instanceof Element) || list.id !== "projects-list") return;
  const section = list.closest("[data-live-projects]");
  if (!section) return;
  clearTimeout(announcementTimer);
  // Coalesce bursts; announce the result, not the entire updated list.
  announcementTimer = setTimeout(() => {
    if (section.isConnected) statusFor(section, "Projects updated.");
  }, 500);
});

document.addEventListener("htmx:beforeCleanupElement", (event) => {
  const element = event.detail.elt;
  if (element instanceof Element && element.matches("[data-live-projects]")) {
    clearTimeout(announcementTimer);
  }
});
```

This singleton example supports one projects region per page. For multiple streams,
use unique IDs and per-region timer state. Leave connection ownership with the HTMX SSE
extension; do not create a second `EventSource` for the same component.

The request guard defers background refresh while focus is inside the list. Also
keep unsaved edits outside this read-only region: focus leaving an editor does not
mean its changes have been saved. If the product requires editable live rows, track
that editing state explicitly and defer refresh until saving/canceling finishes.
Do not steal focus or scroll the page on every event.

## Back and Forward navigation

The bundled Slabs HTMX SSE extension closes streams on `pagehide` and rebinds subscriptions
when a cached page is restored. Keep this lifecycle in the extension. The example above
already refreshes on every `htmx:sseOpen`, including history restores.

For a snapshot needed only after a history restore, listen for `slabs:sse-restored` on
the `sse-connect` element. The event bubbles once the stream has reopened. Scope refreshes
to that owner, for example with `hx-trigger="slabs:sse-restored from:#projects-live"`.
Use one refresh path per region. Preserve filters and drafts, and authorize the new
stream and snapshot requests independently. Native `EventSource` instances outside
the extension still need application cleanup.

## Flash toast notifications

When enhancing `html::flash_banner(flash)` into a floating auto-dismissing toast:

- Render the banner inside a landmark container (`data-flash-toaster`, `role="status"`,
  `aria-live="polite"`) with a plain close `<button type="button" data-toast-close>` so
  the message stays readable and dismissible without JavaScript.
- In `assets/behaviors/flash-toast.js`, pause the auto-dismiss timer on `mouseenter` and
  `focusin`, resume on `mouseleave`/`focusout` (clamping remaining time to at least 1.2s),
  dismiss on `Escape` when focused, and skip exit transitions when
  `matchMedia("(prefers-reduced-motion: reduce)").matches` is true.
- Bind toasts idempotently (`dataset.toastBound = "true"`) on initial load and on
  `htmx:afterSwap` so OOB flash banners receive the same behavior without duplicate timers.

## Verify

- Initial HTML contains useful content without JavaScript; Refresh follows a real URL.
- Publish several events and reconnect: the snapshot has no missing/duplicate rows and
  the persistent status announces a bounded summary. No raw JSON enters visible content.
- Navigate away and return through HTMX: only one connection remains per live region,
  removed components do not announce updates, and no stale timers change the new page.
- Navigate between several full pages, then use Back and Forward. Confirm each live
  region has one stream, catches up on missed changes, and renders the next update once.
  Sign out and use Back to check that private data stays inaccessible.
- Disconnect the network: existing content remains readable and a recovery message is
  visible. Restore the network: an authoritative snapshot is fetched.
- Test cross-tenant subscriptions and snapshot requests. Unauthorized clients must not
  see either event payloads or private rows.

Sources: [HTMX SSE extension](https://htmx.org/extensions/sse/),
[MDN live regions](https://developer.mozilla.org/en-US/docs/Web/Accessibility/ARIA/Guides/Live_regions),
[Modern Web Guidance](https://github.com/GoogleChrome/modern-web-guidance).
