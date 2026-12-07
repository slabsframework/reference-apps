// Password confirmation and change-password dialog cleanup.
//
// `<input data-password-confirm="<id>">` must equal the input with that id. A
// mismatch sets a custom validity message, so the browser blocks the submit and
// shows the message before any request leaves the page. The server repeats the
// check, so the form still works without this script.
//
// Closing a dialog that holds `form[data-password-form]` clears the typed
// passwords, the delete-tokens checkbox, and any server errors, so reopening
// it starts clean.
(() => {
  const MISMATCH = "The new passwords do not match.";

  function syncConfirmation(confirm) {
    const source = document.getElementById(confirm.getAttribute("data-password-confirm") || "");
    if (!(source instanceof HTMLInputElement)) return;
    const matches = confirm.value === "" || confirm.value === source.value;
    confirm.setCustomValidity(matches ? "" : MISMATCH);
  }

  document.addEventListener("input", (event) => {
    const target = event.target;
    if (!(target instanceof HTMLInputElement)) return;
    if (target.hasAttribute("data-password-confirm")) {
      syncConfirmation(target);
      return;
    }
    if (!target.id) return;
    document
      .querySelectorAll(`input[data-password-confirm="${CSS.escape(target.id)}"]`)
      .forEach(syncConfirmation);
  });

  function resetPasswordForm(form) {
    // A 422 response re-renders a ticked checkbox with `checked`, which
    // `reset()` would restore. Reopening should start unticked.
    form.querySelectorAll('input[type="checkbox"]').forEach((box) => {
      box.removeAttribute("checked");
    });
    form.reset();
    form.querySelectorAll("[data-password-error]").forEach((el) => el.remove());
    const inputs = form.querySelectorAll('input[type="password"]');
    inputs.forEach((input) => {
      input.setCustomValidity("");
      input.removeAttribute("aria-invalid");
      input.removeAttribute("autofocus");
      const describedBy = (input.getAttribute("aria-describedby") || "")
        .split(/\s+/)
        .filter((id) => id && document.getElementById(id));
      if (describedBy.length > 0) {
        input.setAttribute("aria-describedby", describedBy.join(" "));
      } else {
        input.removeAttribute("aria-describedby");
      }
    });
    if (inputs[0]) inputs[0].setAttribute("autofocus", "");
  }

  // `close` does not bubble; capture it on the document.
  document.addEventListener(
    "close",
    (event) => {
      const dialog = event.target;
      if (!(dialog instanceof HTMLDialogElement)) return;
      dialog.querySelectorAll("form[data-password-form]").forEach(resetPasswordForm);
    },
    true,
  );
})();
