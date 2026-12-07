// Close the header account/organization disclosure on outside click or Escape,
// restore focus to the trigger on Escape, and keep the popover inside the viewport.
(() => {
  const closeMenu = (menu, returnFocus) => {
    if (!menu.open) return;
    menu.open = false;
    if (returnFocus) {
      const trigger = menu.querySelector("[data-account-menu-trigger]");
      if (trigger instanceof HTMLElement) trigger.focus();
    }
  };

  document.addEventListener("click", (event) => {
    const target = event.target;
    if (!(target instanceof Node)) return;
    document.querySelectorAll("details[data-account-menu][open]").forEach((el) => {
      if (!el.contains(target)) closeMenu(el, false);
    });
  });

  document.addEventListener("keydown", (event) => {
    if (event.key !== "Escape") return;
    document.querySelectorAll("details[data-account-menu][open]").forEach((el) => {
      const focusedInside =
        document.activeElement instanceof Node && el.contains(document.activeElement);
      closeMenu(el, focusedInside);
    });
  });

  document.addEventListener(
    "toggle",
    (event) => {
      const menu = event.target;
      if (!(menu instanceof HTMLDetailsElement) || !menu.matches("details[data-account-menu]")) {
        return;
      }
      if (!menu.open) return;
      document.querySelectorAll("details[data-account-menu][open]").forEach((other) => {
        if (other !== menu) closeMenu(other, false);
      });
      const panel = menu.querySelector("[data-account-menu-panel]");
      if (!(panel instanceof HTMLElement)) return;
      panel.style.left = "";
      panel.style.right = "";
      const rect = panel.getBoundingClientRect();
      if (rect.left < 8) {
        panel.style.left = "0";
        panel.style.right = "auto";
      }
    },
    true,
  );
})();
