// Uploads a photo as soon as one is picked, so changing it takes one step.
// Without JavaScript, the form's Upload button stays visible and does the same.
(() => {
  const hideFallbacks = () => {
    document
      .querySelectorAll("form:has([data-autosubmit-file]) [data-autosubmit-fallback]")
      .forEach((button) => {
        button.hidden = true;
      });
  };

  document.addEventListener("change", (event) => {
    const input = event.target;
    if (!(input instanceof HTMLInputElement) || !input.matches("[data-autosubmit-file]")) return;
    if (input.files && input.files.length > 0 && input.form) input.form.requestSubmit();
  });

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", hideFallbacks, { once: true });
  } else {
    hideFallbacks();
  }
})();
