// Floating bottom-right bug-report widget behavior:
// Opens an anchored dialog right above the widget button, submits multipart bug
// reports asynchronously, and closes on successful submit, Escape, or the close (X) button.
// While the button floats, it rides just above the footer once the footer scrolls into view.
(() => {
  function dockAboveFooter(widget) {
    const footer = widget.closest("footer");
    if (!footer) return;
    let frame = 0;

    function update() {
      frame = 0;
      if (getComputedStyle(widget).position !== "fixed") {
        widget.style.removeProperty("--bc-bug-footer-overlap");
        return;
      }
      const overlap = Math.max(0, window.innerHeight - footer.getBoundingClientRect().top);
      widget.style.setProperty("--bc-bug-footer-overlap", `${Math.round(overlap)}px`);
    }

    function schedule() {
      if (!frame) frame = requestAnimationFrame(update);
    }

    window.addEventListener("scroll", schedule, { passive: true });
    window.addEventListener("resize", schedule);
    // Content that grows or shrinks (expanded cards, HTMX swaps) moves the footer without scrolling.
    if ("ResizeObserver" in window) new ResizeObserver(schedule).observe(document.body);
    update();
  }

  function initBugWidget(widget) {
    if (!widget || widget.dataset.bugWidgetBound === "true") return;
    widget.dataset.bugWidgetBound = "true";

    const trigger = widget.querySelector("[data-bug-trigger]");
    const dialog = widget.querySelector("[data-bug-dialog]");
    const closeBtn = widget.querySelector("[data-bug-close]");
    const form = widget.querySelector("form[data-bug-report-form]");
    const errorBox = widget.querySelector("[data-bug-error]");
    const titleInput = widget.querySelector("#bug-report-title");
    const descInput = widget.querySelector("#bug-report-description");
    const fileInput = widget.querySelector("#bug-report-attachments");
    const submitBtn = form ? form.querySelector('button[type="submit"]') : null;

    if (!trigger || !dialog) return;

    dockAboveFooter(widget);

    function clearError() {
      if (errorBox) {
        errorBox.textContent = "";
        errorBox.hidden = true;
      }
    }

    function showError(message) {
      if (!errorBox) return;
      errorBox.textContent = message;
      errorBox.hidden = false;
    }

    function isOpen() {
      return !dialog.hidden;
    }

    function openDialog() {
      if (isOpen()) return;
      clearError();
      dialog.hidden = false;
      trigger.setAttribute("aria-expanded", "true");
      const target = titleInput || descInput || closeBtn;
      if (target) {
        target.focus();
      }
    }

    function closeDialog(restoreFocus) {
      if (!isOpen()) return;
      dialog.hidden = true;
      trigger.setAttribute("aria-expanded", "false");
      clearError();
      if (restoreFocus) {
        trigger.focus();
      }
    }

    trigger.addEventListener("click", () => {
      if (isOpen()) {
        closeDialog(false);
      } else {
        openDialog();
      }
    });

    if (closeBtn) {
      closeBtn.addEventListener("click", () => {
        closeDialog(true);
      });
    }

    document.addEventListener("keydown", (event) => {
      if (event.key === "Escape" && isOpen()) {
        event.preventDefault();
        event.stopPropagation();
        closeDialog(true);
      }
    });

    const MAX_FILES = 3;
    const MAX_FILE_BYTES = 5 * 1024 * 1024;
    const MAX_TOTAL_BYTES = 10 * 1024 * 1024;

    if (form) {
      form.addEventListener("submit", async (event) => {
        event.preventDefault();
        clearError();

        if (fileInput && fileInput.files) {
          if (fileInput.files.length > MAX_FILES) {
            showError("Attach at most 3 files.");
            fileInput.focus();
            return;
          }
          let totalBytes = 0;
          for (const file of fileInput.files) {
            if (file.size > MAX_FILE_BYTES) {
              showError("Each attachment must be 5 MiB or smaller.");
              fileInput.focus();
              return;
            }
            totalBytes += file.size;
            if (totalBytes > MAX_TOTAL_BYTES) {
              showError("Total attachments must be 10 MiB or smaller.");
              fileInput.focus();
              return;
            }
          }
        }

        const originalLabel = submitBtn ? submitBtn.textContent : "";
        if (submitBtn) {
          submitBtn.disabled = true;
          submitBtn.textContent = "Submitting...";
        }

        try {
          const resp = await fetch(form.action, {
            method: form.method || "POST",
            headers: {
              Accept: "application/json",
            },
            body: new FormData(form),
            credentials: "same-origin",
          });
          const data = await resp.json().catch(() => ({}));

          if (!resp.ok) {
            const msg =
              (typeof data.message === "string" && data.message.trim()) ||
              (typeof data.error === "string" && data.error.trim()) ||
              "Could not submit bug report. Check the fields and try again.";
            showError(msg);
            return;
          }

          form.reset();
          closeDialog(true);

          const refSuffix =
            typeof data.id === "string" && data.id.trim()
              ? ` (${data.id.trim()})`
              : "";
          document.dispatchEvent(
            new CustomEvent("beacon:toast", {
              detail: {
                kind: "success",
                message: `Bug report submitted${refSuffix}.`,
              },
            }),
          );
        } catch {
          showError("Network error. Check your connection and try again.");
        } finally {
          if (submitBtn) {
            submitBtn.disabled = false;
            submitBtn.textContent = originalLabel;
          }
        }
      });
    }
  }

  function boot() {
    document.querySelectorAll("[data-bug-widget]").forEach(initBugWidget);
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", boot);
  } else {
    boot();
  }
})();
