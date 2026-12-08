# Confirmation dialogs

Use a modal only when the task requires an interruption. For an ordinary navigation
menu, use the navigation recipe. Native `showModal()` supplies modality and focus
containment; do not add a second focus trap or place `tabindex` on the dialog itself.

## Render a usable fallback and an enhanced confirmation

This complete rendering helper belongs in the owning feature. The example uses a
numeric domain ID; use your existing typed route helpers for other identifiers.

```rust
use slabs::prelude::*;

fn delete_confirmation(id: i64, name: &str, csrf_token: &str) -> Markup {
    let dialog_id = format!("delete-{id}");
    let title_id = format!("delete-title-{id}");
    let trigger_id = format!("delete-trigger-{id}");
    maud! {
        a id=(trigger_id) href=(format!("/items/{id}/delete-confirm"))
          data-dialog-open=(dialog_id) { "Delete " (name) }
        dialog id=(dialog_id) aria-labelledby=(title_id) class="confirm-dialog" {
            h2 id=(title_id) { "Delete " (name) "?" }
            p { "This action cannot be undone." }
            form method="dialog" {
                button type="submit" class="btn-outline" autofocus { "Cancel" }
            }
            form method="post" action=(format!("/items/{id}/delete")) {
                input type="hidden" name="csrf_token" value=(csrf_token);
                button type="submit" class="btn-destructive" { "Delete item" }
            }
        }
    }
}
```

Implement the GET confirmation page with the same warning and POST form. GET must
never delete anything. The POST slab performs authentication, ownership checks, and
transactional deletion, then redirects. Mint `csrf_token` for both forms with
`html::action_token(&ctx.auth, &session.id, &Method::POST, &format!("/items/{id}/delete"))`,
and call `html::verify_action_token` right after the session guard in the POST slab. A dialog
is not an authorization boundary.

Keep open dialogs outside list fragments that refresh frequently. Provide a stable
`main id="main-content" tabindex="-1"` as a focus destination if the triggering row
is removed. Do not submit a destructive form via `method="dialog"`: that only closes
it and never sends the server request.

## External behavior: `assets/behaviors/dialogs.js`

```js
const dialogTriggers = new WeakMap();

document.addEventListener("click", (event) => {
  if (!(event.target instanceof Element)) return;
  const trigger = event.target.closest("a[data-dialog-open]");
  if (!trigger || event.defaultPrevented || event.button !== 0 ||
      event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
  const dialog = document.getElementById(trigger.dataset.dialogOpen);
  if (!dialog || typeof dialog.showModal !== "function") return;
  event.preventDefault();
  if (dialog.open) return;
  dialogTriggers.set(dialog, trigger);
  dialog.showModal();
});

function returnDialogFocus(dialog) {
  const trigger = dialogTriggers.get(dialog);
  if (!trigger) return;
  dialogTriggers.delete(dialog);
  requestAnimationFrame(() => {
    const destination = trigger.isConnected ? trigger :
      document.getElementById(trigger.id) || document.getElementById("main-content");
    if (destination instanceof HTMLElement) destination.focus();
  });
}

// close does not bubble. Capturing also covers dialogs inserted by HTMX.
document.addEventListener("close", (event) => returnDialogFocus(event.target), true);

// Close before removal so modality cannot outlive the owning fragment.
document.addEventListener("htmx:beforeCleanupElement", (event) => {
  const element = event.detail.elt;
  if (!(element instanceof Element)) return;
  const dialogs = element.matches("dialog[open]") ? [element] :
    element.querySelectorAll("dialog[open]");
  for (const dialog of dialogs) {
    dialog.close();
    // close is queued; removal can detach the node before that event reaches document.
    returnDialogFocus(dialog);
  }
});
```

Escape uses the native cancel/close behavior. This example deliberately has no
backdrop-click dismissal, so clicking outside cannot accidentally dismiss a pending
confirmation. A full navigation after success requires no custom cleanup.

## Authored CSS

```css
.confirm-dialog:not([open]) { display: none; }
.confirm-dialog {
  max-inline-size: min(32rem, calc(100% - 2rem));
  max-block-size: calc(100dvh - 2rem);
  margin: auto;
  overflow: auto;
  overscroll-behavior: contain;
  padding: 1.5rem;
}
.confirm-dialog::backdrop { background: rgb(0 0 0 / 0.5); }
.confirm-dialog :focus-visible { outline: 2px solid currentColor; outline-offset: 3px; }

/* If card sections trim first/last child margins, exclude <dialog> so top-layer
   auto-margin centering is never overridden into an edge-pinned box: */
.card > section > :first-child:not(dialog) { margin-top: 0; }
.card > section > :last-child:not(dialog) { margin-bottom: 0; }

/* On narrow phones, attach the dialog to the bottom edge as a full-width sheet so
   stacked confirmation buttons stay within thumb reach. */
@media (max-width: 640px) {
  .confirm-dialog {
    width: 100%;
    max-inline-size: 100%;
    max-block-size: calc(100dvh - 1rem);
    margin: auto 0 0;
    border-block-end: 0;
    border-radius: 1rem 1rem 0 0;
  }
}

/* Gate entrance animations on prefers-reduced-motion: no-preference. */
@media (prefers-reduced-motion: no-preference) {
  .confirm-dialog { animation: dialog-in 160ms cubic-bezier(0.22, 1, 0.36, 1) both; }
}
@keyframes dialog-in {
  from { opacity: 0; transform: translateY(0.5rem); }
  to { opacity: 1; transform: translateY(0); }
}
```

Unsupported dialog APIs leave the confirmation link intact; JavaScript-disabled users
receive the full page.

## Verify

- Tab to the trigger and press Enter: the named dialog opens and Cancel receives focus.
- Tab and Shift+Tab stay within the modal; Escape and Cancel close it and restore focus.
- Remove or replace the trigger while open, then close: focus reaches its replacement
  or the stable main region, with no exception.
- Repeat after several HTMX replacements: one activation opens one dialog, without
  duplicated handlers. Check removal of an open dialog as well.
- Follow the link with JavaScript disabled; cancel and submit both work. Assert that
  GET never changes data and an unauthorized POST is rejected.

Sources: [MDN dialog](https://developer.mozilla.org/en-US/docs/Web/HTML/Reference/Elements/dialog),
[Modern Web Guidance](https://github.com/GoogleChrome/modern-web-guidance).
These are original Slabs examples, not a copy of an upstream component.
