// Progressive-enhancement local timezone formatter for <time data-local-time>.
// Keeps the server-rendered UTC string in `title` and as the no-JS fallback.
(() => {
  if (typeof Intl === "undefined" || !Intl.DateTimeFormat) return;

  const fullFormatter = new Intl.DateTimeFormat(undefined, {
    month: "short",
    day: "numeric",
    year: "numeric",
    hour: "numeric",
    minute: "2-digit",
    timeZoneName: "short",
  });

  const shortFormatter = new Intl.DateTimeFormat(undefined, {
    month: "short",
    day: "numeric",
    hour: "numeric",
    minute: "2-digit",
  });

  function formatAll(root) {
    const scope = root && root.querySelectorAll ? root : document;
    const nodes = scope.querySelectorAll("time[datetime][data-local-time]");
    for (const el of nodes) {
      const raw = el.getAttribute("datetime");
      if (!raw) continue;
      const date = new Date(raw);
      if (Number.isNaN(date.getTime())) continue;
      const mode = el.getAttribute("data-local-time");
      el.textContent =
        mode === "short" ? shortFormatter.format(date) : fullFormatter.format(date);
    }
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", () => formatAll(document), {
      once: true,
    });
  } else {
    formatAll(document);
  }

  document.addEventListener("htmx:afterSwap", (ev) => {
    formatAll(ev.target || document);
  });
})();
