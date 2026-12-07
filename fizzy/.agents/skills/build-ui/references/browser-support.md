# Browser support and progressive enhancement

Compatibility review: **2026-12-06**. This date records a review, not a promise that
browser support data remains current. Preserve an application's stricter explicit policy.

## Default policy

Essential interactions use Baseline Widely Available capabilities. Newer capabilities
may enhance them when unsupported browsers retain the same essential task: read content,
navigate, submit a form, dismiss a surface, and recover from errors. Feature-detect
capabilities, not browser names. Baseline does not replace testing the supported browsers,
assistive technologies, embedded webviews, or the application's CSP.

A suitable generated `AGENTS.md` policy is:

> Browser support: use Baseline Widely Available features for essential interactions.
> Gate newer features with capability detection and retain a usable fallback. Prefer
> a simpler interaction over adding a polyfill dependency. Respect reduced motion,
> keyboard operation, text enlargement, and the application's explicit browser targets.

## Choose the fallback deliberately

- **Decorative CSS:** supply the readable, usable layout first, then apply new behavior
  in `@supports`. An unsupported animation can become an instant state change.
- **Essential JavaScript API:** check for the method before intercepting the ordinary
  link or form. For example, a confirmation link opens a full confirmation page when
  `showModal` is absent. A visual feature must never be the only way to submit or exit.
- **Interactive state:** fallback and enhanced paths must reach the same authorized
  server operation. Never move validation, ownership checks, or destructive actions
  into client-only code.
- **Motion:** use `@media (prefers-reduced-motion: no-preference)` to opt into movement.
  Disable page/view-transition animations in the reduced-motion branch where present.
- **Expensive enhancements:** add speculative navigation, client AI, scroll effects,
  or large polyfills only for a measured product need. Speculative GETs must be safe
  and must not accidentally trigger logout, exports, or costly private requests.

Do not infer support for a family of features from one supported member: `<dialog>`
does not imply support for `closedby`, invoker commands, or animated top-layer exit.
The dialog recipe intentionally uses `showModal()`, a close form, and ordinary links.
The navigation and table recipes need no cutting-edge CSS.

## Refresh and verify

Before adding a capability outside these recipes, check its current MDN compatibility
and Baseline entry. Record the source, review date, fallback, and supported target in
the affected recipe. Update recipes through the normal Slabs release/skills-sync process;
do not download and execute a moving `@latest` package during application builds.

Test the fallback by disabling JavaScript or the enhancement, not just by resizing the
latest browser. Exercise the application's supported Firefox and WebKit/Safari versions
as well as Chromium for essential flows. Keep a manual screen-reader check for the
actual interaction: accessible names in the DOM alone do not prove useful announcements.

Sources: [Baseline](https://web.dev/baseline),
[Modern Web Guidance support policy](https://github.com/GoogleChrome/modern-web-guidance/blob/main/skills/modern-web-guidance/SKILL.md),
[MDN feature detection](https://developer.mozilla.org/en-US/docs/Learn_web_development/Extensions/Testing/Feature_detection).
