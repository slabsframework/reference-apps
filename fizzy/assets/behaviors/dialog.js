document.addEventListener("click", (event) => {
  const openTrigger = event.target.closest("[data-open-dialog]");
  if (openTrigger) {
    const dialogId = openTrigger.getAttribute("data-open-dialog");
    if (dialogId) {
      const dialog = document.getElementById(dialogId);
      if (dialog && typeof dialog.showModal === "function" && !dialog.open) {
        dialog.showModal();
      }
    }
    return;
  }

  const closeTrigger = event.target.closest("[data-close-dialog]");
  if (closeTrigger) {
    const dialogId = closeTrigger.getAttribute("data-close-dialog");
    const dialog = dialogId
      ? document.getElementById(dialogId)
      : closeTrigger.closest("dialog");
    if (dialog && typeof dialog.close === "function" && dialog.open) {
      dialog.close();
    }
    return;
  }

  if (event.target instanceof HTMLDialogElement && event.target.open) {
    const rect = event.target.getBoundingClientRect();
    const inside =
      event.clientX >= rect.left &&
      event.clientX <= rect.right &&
      event.clientY >= rect.top &&
      event.clientY <= rect.bottom;
    if (!inside) {
      event.target.close();
    }
  }
});

document.addEventListener("htmx:beforeSwap", (event) => {
  const elt = event.detail && event.detail.elt;
  const status = event.detail && event.detail.xhr && event.detail.xhr.status;
  if (!elt || !status) return;
  const swapAttr = elt.getAttribute && elt.getAttribute("data-swap-errors");
  if (!swapAttr) return;
  const allowed = swapAttr.split(",").map((s) => Number(s.trim()));
  if (allowed.includes(status)) {
    event.detail.shouldSwap = true;
    event.detail.isError = false;
  }
});

if ("serviceWorker" in navigator) {
  window.addEventListener("load", () => {
    navigator.serviceWorker.register("/sw.js").catch(() => {});
  });
}
