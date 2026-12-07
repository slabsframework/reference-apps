// Progressive-enhancement dynamic invitation rows on /organization.
// Reveals the next email and role row as each row is filled, up to the
// remaining organization member slots rendered by the server.
(function () {
  function syncInviteForm(form) {
    const rows = Array.from(form.querySelectorAll("[data-invite-row]"));
    if (rows.length === 0) return;

    let lastFilled = -1;
    rows.forEach((row, index) => {
      const input = row.querySelector("[data-invite-email]");
      if (input && input.value.trim() !== "") {
        lastFilled = index;
      }
    });

    const visibleCount = Math.min(rows.length, Math.max(1, lastFilled + 2));
    rows.forEach((row, index) => {
      row.hidden = index >= visibleCount;
      const input = row.querySelector("[data-invite-email]");
      if (input) {
        input.required = index === 0 && lastFilled === -1;
      }
    });
  }

  function initAll() {
    document.querySelectorAll("form[data-invite-rows]").forEach(syncInviteForm);
  }

  document.addEventListener("input", (event) => {
    const input = event.target.closest("[data-invite-email]");
    if (!input) return;
    const form = input.closest("form[data-invite-rows]");
    if (form) syncInviteForm(form);
  });

  document.addEventListener("change", (event) => {
    const input = event.target.closest("[data-invite-email]");
    if (!input) return;
    const form = input.closest("form[data-invite-rows]");
    if (form) syncInviteForm(form);
  });

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", initAll);
  } else {
    initAll();
  }
})();
