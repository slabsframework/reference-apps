# Disclosure popover menus

Use a native `<details>` and `<summary>` disclosure for a small header menu (such as an
account switcher, workspace selector, or sign-out menu) that contains ordinary links and
forms. Keep it nonmodal so keyboard users can Tab through items and continue into the page.
Do not add `role="menu"`, `role="menuitem"`, or a focus trap to ordinary links and submit
buttons; reserve ARIA menu roles for desktop-style command menus that implement full
arrow-key roving focus.

## Maud shell

```rust
use slabs::prelude::*;

fn account_menu(
    ctx: &AppCtx,
    session: &Session,
    current_org: &str,
    orgs: &[(&str, &str)],
    current_path: &str,
) -> Markup {
    maud! {
        details class="account-menu" data-disclosure-menu {
            summary class="btn-outline btn-sm" data-disclosure-trigger {
                span { (current_org) }
            }
            div class="account-popover" data-disclosure-panel {
                p class="account-heading" { "Switch organization" }
                @for (org_id, name) in orgs {
                    form method="post" action="/organizations/switch" {
                        input type="hidden" name="organization_id" value=(org_id);
                        input type="hidden" name="next" value=(current_path);
                        button type="submit" class="account-item" { (name) }
                    }
                }
                div class="account-sep" role="separator" {}
                form method="post" action="/logout" {
                    input type="hidden" name="csrf_token" value=(html::csrf_token(&ctx.auth, &session.id));
                    button type="submit" class="account-item" { "Log out" }
                }
            }
        }
    }
}
```

Every action uses a real link or `<form method="post">` so the menu works before JavaScript
loads. Pass `next=(current_path)` and validate it on the server with `safe_return_path` so
switching workspaces returns the user to their current page without creating an open redirect.

## External behavior: `assets/behaviors/disclosure-menu.js`

```js
(() => {
  const closeMenu = (menu, returnFocus) => {
    if (!menu.open) return;
    menu.open = false;
    if (returnFocus) {
      const trigger = menu.querySelector("[data-disclosure-trigger]");
      if (trigger instanceof HTMLElement) trigger.focus();
    }
  };

  document.addEventListener("click", (event) => {
    const target = event.target;
    if (!(target instanceof Node)) return;
    document.querySelectorAll("details[data-disclosure-menu][open]").forEach((menu) => {
      if (!menu.contains(target)) closeMenu(menu, false);
    });
  });

  document.addEventListener("keydown", (event) => {
    if (event.key !== "Escape") return;
    document.querySelectorAll("details[data-disclosure-menu][open]").forEach((menu) => {
      const focusedInside =
        document.activeElement instanceof Node && menu.contains(document.activeElement);
      closeMenu(menu, focusedInside);
    });
  });

  document.addEventListener(
    "toggle",
    (event) => {
      const menu = event.target;
      if (!(menu instanceof HTMLDetailsElement) || !menu.matches("details[data-disclosure-menu]")) {
        return;
      }
      if (!menu.open) return;
      document.querySelectorAll("details[data-disclosure-menu][open]").forEach((other) => {
        if (other !== menu) closeMenu(other, false);
      });
      const panel = menu.querySelector("[data-disclosure-panel]");
      if (!(panel instanceof HTMLElement)) return;
      panel.style.left = "";
      panel.style.right = "";
      if (panel.getBoundingClientRect().left < 8) {
        panel.style.left = "0";
        panel.style.right = "auto";
      }
    },
    true,
  );
})();
```

Event delegation on `document` handles menus replaced by HTMX without per-fragment
initialization. Pressing `Escape` while focus is inside the menu closes it and returns focus
to the `<summary>` trigger. Clamping `left` when `rect.left < 8` prevents right-aligned
header popovers from clipping off the left edge on narrow viewports.

## Authored CSS

```css
.account-menu { position: relative; display: inline-flex; }
.account-menu > summary { list-style: none; cursor: pointer; }
.account-menu > summary::-webkit-details-marker { display: none; }
.account-popover {
  position: absolute;
  top: calc(100% + 0.4rem);
  right: 0;
  z-index: 40;
  min-width: 14rem;
  max-width: min(18rem, calc(100vw - 1.5rem));
}
.account-item { display: flex; align-items: center; width: 100%; text-align: left; }
@media (prefers-reduced-motion: no-preference) {
  .account-item { transition: background-color 120ms ease, color 120ms ease; }
}
```

Keep transitions under `prefers-reduced-motion: no-preference`. Do not rely on CSS Anchor
Positioning without a Baseline fallback.

## Verify

- Enter and Space on the `<summary>` trigger toggle the menu; Tab reaches every link and
  submit button inside and exits into page content afterward.
- Pressing `Escape` while focus is inside the menu closes it and returns focus to `<summary>`.
- Clicking outside closes the open menu without trapping clicks.
- At a 320 CSS-pixel viewport and 200% text size, the open popover stays inside the viewport
  with zero horizontal page overflow.
- With JavaScript disabled, `<details>` still opens on click and every form submission works.

Sources: [WAI disclosure pattern](https://www.w3.org/WAI/ARIA/apg/patterns/disclosure/),
[MDN `<details>` element](https://developer.mozilla.org/en-US/docs/Web/HTML/Element/details).
