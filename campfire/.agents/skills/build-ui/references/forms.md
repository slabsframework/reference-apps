# Accessible server-validated forms

Use native input types, labels, autocomplete, and server validation. Browser constraint
validation is an early convenience; the POST slab must reject invalid data independently.
Keep submitted values on errors. Do not hide errors behind color alone.

## Render the same form for full pages and HTMX

```rust
use slabs::prelude::*;
use std::collections::BTreeMap;

fn profile_form(email: &str, errors: &BTreeMap<String, Vec<String>>) -> Markup {
    let invalid = errors.get("email").is_some_and(|messages| !messages.is_empty());
    let described_by = if invalid { "email-hint email-errors" } else { "email-hint" };
    maud! {
        form id="profile-form" method="post" action="/profile"
             hx-post="/profile" hx-target="this" hx-swap="outerHTML"
             data-validated-form {
            @if !errors.is_empty() {
                div class="alert" tabindex="-1" data-error-summary {
                    h2 { "Check the form" }
                    ul {
                        @for (field, messages) in errors {
                            @for message in messages {
                                li {
                                    @if field == "email" {
                                        a href="#email" { (message) }
                                    } @else {
                                        (message)
                                    }
                                }
                            }
                        }
                    }
                }
            }
            label for="email" { "Email address" }
            p id="email-hint" { "We use this address for account notifications." }
            input id="email" name="email" type="email" required
                  autocomplete="email" value=(email) class="input"
                  aria-invalid=[invalid.then_some("true")]
                  aria-describedby=(described_by);
            @if invalid {
                div id="email-errors" { (html::field_error(errors, "email")) }
            }
            button type="submit" class="btn" { "Save profile" }
        }
    }
}
```

On invalid input, construct `partial = profile_form(&input.email, validation.errors())`
and `full_page` by placing a copy of that form inside the normal page layout. Return
`html::htmx::form_error_response(&headers, partial, full_page)`; it selects the correct
representation and HTTP 422. `Page::new` and `Page::bare().with_htmx(true)` configure
422 swapping. Do not return only a fragment to a standard browser submission.

On success, return `html::htmx::flash_redirect(&ctx.auth, &headers, jar, path, &flash)`
or an updated fragment. It sends `303 See Other` to browser requests and `200 OK` with
`HX-Redirect` to HTMX requests. Do not return a `303` to HTMX: the browser follows it
inside the request and HTMX swaps the destination page into the form. When an insert
fragment is returned over HTTP and also broadcast over SSE, emit `htmx::oob_upsert`
(delete + insert) so the browser does not render duplicate DOM nodes. Guard form reset
handlers with `if (event.detail.successful) this.reset()` so failed submits keep user
drafts.

Because HTMX 2 does not swap `401`, `403`, or `429` error responses by default, return
`422` for validation failures or handle those codes explicitly on auth forms via a
`htmx:beforeSwap` listener if you want inline error markup swapped.

Render non-field errors such as a concurrent-edit conflict in the summary too. Every
listed error must have a visible explanation and, where applicable, a link to its
field. Keep field IDs unique when forms coexist.

For plain HTML form submissions where the browser sends `Accept: text/html`, returning
a bare `Err(SlabError::...)` (`403`, `409`, `422`, or `429`) causes the static error-page
middleware to replace the error message with `public/{status}.html`. When
`htmx::wants_html(&headers)` is `true`, render an HTML error response or return
`htmx::flash_redirect(&ctx.auth, &headers, jar, path, &Flash::error(message))` so users
see why the submission failed, and test that path with an `Accept: text/html` header.

## External behavior: `assets/behaviors/forms.js`

Focus the returned summary after an unsuccessful submission. Do not move focus on
background refreshes or on each keystroke.

```js
function focusFormError(root) {
  if (!(root instanceof Element)) return;
  const form = root.matches("[data-validated-form]") ? root :
    root.querySelector("[data-validated-form]");
  const summary = form?.querySelector("[data-error-summary]");
  if (summary instanceof HTMLElement) summary.focus();
}

// Also works for full-page validation responses; harmless on the initial empty form.
for (const form of document.querySelectorAll("[data-validated-form]")) focusFormError(form);

document.addEventListener("htmx:afterSettle", (event) => {
  if (event.detail.xhr?.status !== 422) return;
  focusFormError(event.detail.elt);
});
```

For this recipe, native invalid-input messages handle client constraint failures;
server-returned `aria-invalid` and associated text handle server failures. Do not
simulate client validation by setting `aria-invalid` on every pristine required input.
If adding blur-time validation, synchronize the visible message and ARIA state and
clear obsolete server errors only when the relevant input changes.

## Authored CSS

Wrap custom component selectors in `@layer components { ... }` when using Tailwind CSS v4
so they do not override Tailwind `@layer utilities` classes.

```css
[data-validated-form] { display: grid; gap: 0.75rem; max-inline-size: 32rem; }
[data-validated-form] input { min-inline-size: 0; max-inline-size: 100%; }
[data-validated-form] [aria-invalid="true"] { border: 2px solid var(--destructive, #b00020); }
[data-validated-form] :focus-visible { outline: 2px solid currentColor; outline-offset: 3px; }
```

Optional `:user-invalid` styling must not become the only error feedback. The simple
server-state styling above works without selector support or JavaScript. Native
validation remains enabled; do not add `novalidate` without replacing its feedback.

## Verify

- Labels and hints resolve to the correct inputs; password/email autocomplete reflects
  the real purpose. No error is announced before interaction on a clean form.
- A server-rejected value survives the 422 response. The summary receives focus and its
  link reaches the invalid field; its `aria-describedby` resolves to visible error text.
- Correct and resubmit: stale errors disappear and success is understandable.
- Repeat with JavaScript disabled and with HTMX: both paths show a complete usable form.
- Exercise server-only errors with a value that passes native input validation. Check
  with a screen reader for duplicate or missing announcements from the inline alerts.

Sources: [MDN form validation](https://developer.mozilla.org/en-US/docs/Learn_web_development/Extensions/Forms/Form_validation),
[HTMX events](https://htmx.org/events/),
[Modern Web Guidance](https://github.com/GoogleChrome/modern-web-guidance).
