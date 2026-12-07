# Responsive disclosure navigation

For a small site menu, keep ordinary links in a named `nav` and disclose them on small
screens. This is nonmodal: users can Tab onward into page content. Do not add `role="menu"`,
arrow-key navigation, or a focus trap to ordinary site links. Use the dialog recipe if
the actual requirement is an interrupting modal drawer.

## Maud shell

```rust
use slabs::prelude::*;

fn navigation() -> Markup {
    maud! {
        header data-navigation {
            a href="/" { "Workspace" }
            button type="button" hidden data-nav-toggle
                   aria-controls="primary-links" aria-expanded="false" { "Menu" }
            nav id="primary-links" aria-label="Primary" data-nav-panel {
                a href="/projects" { "Projects" }
                a href="/activity" { "Activity" }
                a href="/settings" { "Settings" }
            }
        }
    }
}
```

Set `aria-current="page"` on the current link when rendering. Use unique panel IDs if
there is more than one navigation region. Without JavaScript all links stay visible;
the inert toggle is hidden rather than appearing as a broken button.

## External behavior: `assets/behaviors/navigation.js`

```js
const wideNavigation = window.matchMedia("(min-width: 48rem)");

function updateNavigation(nav, expanded = false) {
  const button = nav.querySelector("[data-nav-toggle]");
  const panel = nav.querySelector("[data-nav-panel]");
  if (!button || !panel) return;
  const visible = wideNavigation.matches || expanded;
  button.hidden = wideNavigation.matches;
  // Never hide the focused link without giving focus a usable destination.
  if (!visible && panel.contains(document.activeElement)) button.focus();
  button.setAttribute("aria-expanded", String(visible));
  panel.hidden = !visible;
}

function initializeNavigation() {
  for (const nav of document.querySelectorAll("[data-navigation]")) {
    if (nav.dataset.navigationReady) continue;
    nav.dataset.navigationReady = "true";
    updateNavigation(nav);
  }
}

initializeNavigation();
document.addEventListener("htmx:load", initializeNavigation);
wideNavigation.addEventListener("change", () => {
  for (const nav of document.querySelectorAll("[data-navigation]")) {
    // Reveal the toggle before potentially returning focus to it.
    const button = nav.querySelector("[data-nav-toggle]");
    if (button) button.hidden = wideNavigation.matches;
    updateNavigation(nav);
  }
});

document.addEventListener("click", (event) => {
  if (!(event.target instanceof Element)) return;
  const button = event.target.closest("[data-nav-toggle]");
  const nav = button?.closest("[data-navigation]");
  if (nav) updateNavigation(nav, button.getAttribute("aria-expanded") !== "true");
});

document.addEventListener("keydown", (event) => {
  if (event.key !== "Escape" || wideNavigation.matches ||
      !(event.target instanceof Element)) return;
  const nav = event.target.closest("[data-navigation]");
  if (!nav) return;
  const button = nav.querySelector("[data-nav-toggle]");
  if (button?.getAttribute("aria-expanded") !== "true") return;
  updateNavigation(nav, false);
  button.focus();
  event.preventDefault();
});
```

Load this once in the persistent shell, not inside every fragment. If using HTMX morphing
for the navigation itself, remove stale `data-navigation-ready` state in server output
and verify the resulting visibility; replacing the shell with `outerHTML` creates a
fresh node that initializes through `htmx:load`. Ordinary link navigation works unchanged.

## Authored CSS

```css
[data-navigation] { display: flex; flex-wrap: wrap; align-items: center; gap: 1rem; }
[data-nav-panel] { display: flex; flex-wrap: wrap; gap: 1rem; flex-basis: 100%; }
[data-nav-panel][hidden], [data-nav-toggle][hidden] { display: none; }
[data-navigation] :focus-visible { outline: 2px solid currentColor; outline-offset: 3px; }
@media (min-width: 48rem) { [data-nav-panel] { flex-basis: auto; } }
```

There is no motion to disable and no dependency on anchor positioning or invoker commands.
If adding transitions, enable them only under `prefers-reduced-motion: no-preference`.

## Verify

- At a narrow viewport, Enter/Space on Menu toggles the links and `aria-expanded` agrees
  with visibility. Tab reaches each link and then page content; Escape closes and focuses Menu.
- Resize from wide to narrow while a link has focus: focus remains visible. Resize to
  wide: all links are visible and the redundant toggle disappears.
- Without JavaScript, every link is visible and follows its real destination.
- Repeat after HTMX replacement and browser history navigation. Check 200% text size
  and a 320 CSS-pixel viewport without horizontal page overflow.

Sources: [WAI disclosure navigation example](https://www.w3.org/WAI/ARIA/apg/patterns/disclosure/examples/disclosure-navigation/),
[Modern Web Guidance navigation drawer](https://github.com/GoogleChrome/modern-web-guidance/blob/main/skills/modern-web-guidance/guides/ui-components/navigation-drawer.md).
This original Slabs recipe chooses a simpler nonmodal disclosure instead of adapting
the upstream swipe drawer implementation.
