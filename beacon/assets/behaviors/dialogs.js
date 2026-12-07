// Progressive-enhancement confirmation modal behavior:
// Enhances `<a data-dialog-open="<id>">` links to open native `<dialog>` modals
// via `showModal()`, restoring focus to the trigger when closed.
(() => {
  const dialogTriggers = new WeakMap();

  document.addEventListener("click", (event) => {
    if (!(event.target instanceof Element)) return;
    const trigger = event.target.closest("a[data-dialog-open]");
    if (
      !trigger ||
      event.defaultPrevented ||
      event.button !== 0 ||
      event.metaKey ||
      event.ctrlKey ||
      event.shiftKey ||
      event.altKey
    ) {
      return;
    }

    const dialogId = trigger.getAttribute("data-dialog-open");
    if (!dialogId) return;
    const dialog = document.getElementById(dialogId);
    if (!dialog || typeof dialog.showModal !== "function") return;

    event.preventDefault();
    if (dialog.open) return;
    dialogTriggers.set(dialog, trigger);
    dialog.showModal();
  });

  function returnDialogFocus(dialog) {
    const trigger = dialogTriggers.get(dialog);
    if (!trigger) return;
    dialogTriggers.delete(dialog);
    window.requestAnimationFrame(() => {
      const destination = trigger.isConnected
        ? trigger
        : (trigger.id && document.getElementById(trigger.id)) ||
          document.getElementById("main-content");
      if (destination instanceof HTMLElement) {
        destination.focus();
      }
    });
  }

  document.addEventListener(
    "close",
    (event) => {
      if (event.target instanceof HTMLDialogElement) {
        returnDialogFocus(event.target);
      }
    },
    true,
  );

  document.addEventListener("htmx:beforeCleanupElement", (event) => {
    const element = event.detail && event.detail.elt;
    if (!(element instanceof Element)) return;
    const dialogs = element.matches("dialog[open]")
      ? [element]
      : element.querySelectorAll("dialog[open]");
    for (const dialog of dialogs) {
      dialog.close();
      returnDialogFocus(dialog);
    }
  });
})();
