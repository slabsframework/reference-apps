// Progressive-enhancement click-to-fill handler for past-incident suggestions.
(() => {
  document.addEventListener("click", (ev) => {
    const btn = ev.target && ev.target.closest
      ? ev.target.closest("button[data-fill-target][data-fill-value]")
      : null;
    if (!btn) return;

    const targetId = btn.getAttribute("data-fill-target");
    const value = btn.getAttribute("data-fill-value");
    if (!targetId || value === null) return;

    const field = document.getElementById(targetId);
    if (!field || !("value" in field)) return;

    field.value = value;
    field.focus();
  });
})();
