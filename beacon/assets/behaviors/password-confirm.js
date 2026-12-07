// Password confirmation.
//
// `<input data-password-confirm="<id>">` must equal the input with that id. A
// mismatch sets a custom validity message, so the browser blocks the submit and
// shows the message before any request leaves the page. The server repeats the
// check, so the form still works without this script.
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
})();
