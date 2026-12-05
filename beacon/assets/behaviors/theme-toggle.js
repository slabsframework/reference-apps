// Single-button theme switcher matching Slabs' homepage UX:
// Cycles System -> opposite of OS -> other -> System with instant DOM apply
// and background POST /prefs signed-cookie persistence (zero FOUC on reload).
(() => {
  const mediaQuery = window.matchMedia("(prefers-color-scheme: dark)");

  function getSystemTheme() {
    return mediaQuery.matches ? "dark" : "light";
  }

  function nextPreference(currentPref) {
    const order =
      getSystemTheme() === "dark"
        ? ["system", "light", "dark"]
        : ["system", "dark", "light"];
    const idx = order.indexOf(currentPref);
    return order[(idx + 1) % order.length];
  }

  function applyTheme(pref, toggle) {
    const html = document.documentElement;
    if (pref === "dark") {
      html.removeAttribute("data-theme");
      html.classList.add("dark");
      html.style.colorScheme = "dark";
    } else if (pref === "light") {
      html.removeAttribute("data-theme");
      html.classList.remove("dark");
      html.style.colorScheme = "light";
    } else {
      html.classList.remove("dark");
      html.setAttribute("data-theme", "system");
      html.style.colorScheme = "light dark";
    }

    if (toggle) {
      const next = nextPreference(pref);
      const labels = {
        system: `Theme: System (click to switch to ${next})`,
        light: `Theme: Light (click to switch to ${next})`,
        dark: `Theme: Dark (click to switch to ${next})`,
      };
      const label = labels[pref] || labels.system;
      toggle.setAttribute("data-theme-pref", pref);
      toggle.setAttribute("value", next);
      toggle.setAttribute("aria-label", label);
      toggle.setAttribute("title", label);
    }
  }

  function init() {
    const toggle = document.getElementById("theme-toggle");
    if (!toggle || toggle.dataset.themeBound === "true") return;
    toggle.dataset.themeBound = "true";

    const initialPref = toggle.getAttribute("data-theme-pref") || "system";
    applyTheme(initialPref, toggle);

    const form = toggle.closest("form");
    const handleSwitch = (event) => {
      event.preventDefault();
      const current = toggle.getAttribute("data-theme-pref") || "system";
      const next = nextPreference(current);
      applyTheme(next, toggle);

      const action = (form && form.getAttribute("action")) || "/prefs";
      fetch(action, {
        method: "POST",
        headers: {
          "Content-Type": "application/x-www-form-urlencoded",
        },
        body: new URLSearchParams({ theme: next }).toString(),
        credentials: "same-origin",
      }).catch(() => {
        // Theme is already applied locally; next navigation will resync.
      });
    };

    if (form) {
      form.addEventListener("submit", handleSwitch);
    } else {
      toggle.addEventListener("click", handleSwitch);
    }
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", init);
  } else {
    init();
  }
})();
