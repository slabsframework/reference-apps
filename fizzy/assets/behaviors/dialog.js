document.addEventListener("click", (event) => {
  const trigger = event.target.closest("[data-open-dialog]");
  if (!trigger) return;
  const dialogId = trigger.getAttribute("data-open-dialog");
  if (!dialogId) return;
  const dialog = document.getElementById(dialogId);
  if (dialog && typeof dialog.showModal === "function" && !dialog.open) {
    dialog.showModal();
  }
});
