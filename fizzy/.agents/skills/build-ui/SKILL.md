---
name: build-ui
description: Build or update Slabs HTML, CSS, and browser interactions using Maud, native elements, and HTMX. Use for forms, dialogs, navigation, tables, or live updates; not backend-only changes.
---

# Build Slabs UI

Read the matching recipe before implementing the interaction. Keep rendering, validation,
authorization, and persistence in the owning slab. Recipes are application-owned examples,
not a new component framework or permission to redesign unrelated pages.

## Choose a recipe

- [Browser support](references/browser-support.md): establish the support policy and decide whether an enhancement needs a fallback.
- [Dialogs](references/dialogs.md): confirmation flows, modal focus, Escape, and replacement triggers.
- [Forms](references/forms.md): server validation, associated errors, full-page and HTMX responses.
- [Menus](references/menus.md): header disclosure popover menus with Escape focus return and viewport clamping.
- [Navigation](references/navigation.md): responsive disclosure navigation with usable links before JavaScript loads.
- [Tables](references/tables.md): semantic data tables, narrow screens, keyboard scrolling, and server sorting.
- [Live updates](references/live-updates.md): HTML SSE payloads, bounded announcements, reconnect recovery, and focus stability.

Read only the references needed for the task. When adding an endpoint, also follow the
app's `add-slab` procedure. When a topic is absent, consult current MDN or Modern Web
Guidance for that capability and apply the browser policy; do not invent a local recipe.

## Integrate with Slabs

- Render Maud inside the slab or a feature-local `_helpers.rs`; shared page chrome can
  live in `slabs/_layout.rs`. Use stable, unique IDs across partial replacements.
- Put authored behavior in `assets/behaviors/*.js` and load it with
  `.scripts(&ctx.assets.behavior_urls())`. Load styles with
  `.stylesheets(&ctx.assets.stylesheet_urls())`. For Tailwind apps, put authored CSS
  in `assets/input.css`; for plain apps, use `assets/styles/app.css`.
- Use external modules and `addEventListener`, not inline scripts, `onclick`, `hx-on`,
  or evaluated expressions. Test the app's actual CSP. Do not weaken CSP to make an
  example work.
- `Page::new` includes the usual libraries. Disable unused features with its
  `.with_*` switches, or use `Page::bare` and opt in. HTMX needs `.with_htmx(true)`;
  SSE also needs `.with_sse(true)`. Neither requires Alpine for these recipes.
- Keep normal `href`, `action`, and `method` behavior wherever the task permits.
  HTMX fragments omit the document wrapper; normal navigation receives a full page.
  Check authorization on every request, including event streams and refresh endpoints.
- Load a behavior module once in the page shell. Delegate events from a stable ancestor,
  make initialization idempotent, and release timers/observers when their nodes leave.
  Do not include module script tags in each swapped fragment.

## Verify the user-visible result

Run `slabs fmt --check`, the affected slab tests, and `slabs verify ui` with targeted
scenarios from the recipe. Check keyboard use, error recovery, a narrow viewport,
text enlargement, and the unenhanced path. Test reduced motion when adding motion.
A clean static scan or Chromium run alone does not prove accessibility or cross-browser
support; state which interactions and browsers were actually exercised.

These original Slabs recipes are informed by [Modern Web Guidance](https://github.com/GoogleChrome/modern-web-guidance)
and its task-specific, compatibility-aware approach. They do not require its Node CLI.
Compatibility review: 2026-12-06. See the support reference for refresh rules and sources.
