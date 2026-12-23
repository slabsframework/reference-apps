// Native <dialog> modals opened by `commandfor` buttons. The browser handles
// focus, Escape, and making the page behind inert, so only one is ever open.
// This adds backdrop clicks and a fallback for browsers without Invoker Commands.
(() => {
  const supportsCommands = "command" in HTMLButtonElement.prototype;

  document.addEventListener("click", (event) => {
    const dialog = event.target;
    if (dialog instanceof HTMLDialogElement && dialog.matches("[data-dismiss-on-backdrop]")) {
      dialog.close();
      return;
    }

    if (supportsCommands) return;
    const button = event.target.closest?.("button[commandfor]");
    const target = button && document.getElementById(button.getAttribute("commandfor"));
    if (!(target instanceof HTMLDialogElement)) return;
    const command = button.getAttribute("command");
    if (command === "show-modal") target.showModal();
    else if (command === "close") target.close();
  });
})();
