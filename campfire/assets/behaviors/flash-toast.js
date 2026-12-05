// Floating flash toast behavior: manual close button, Escape key,
// auto-dismiss timer with pause-on-hover/focus, and smooth exit.
(() => {
  function dismissToast(toast) {
    if (!toast || toast.dataset.dismissing === "true") return;
    toast.dataset.dismissing = "true";

    const cleanup = () => {
      const container = toast.closest("[data-flash-toaster]");
      toast.remove();
      if (container && container.children.length === 0) {
        container.remove();
      }
    };

    const reducedMotion =
      window.matchMedia &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    if (reducedMotion) {
      cleanup();
      return;
    }

    let done = false;
    const finish = () => {
      if (done) return;
      done = true;
      cleanup();
    };
    toast.addEventListener("transitionend", finish, { once: true });
    window.setTimeout(finish, 260);
  }

  function bindToast(toast) {
    if (!toast || toast.dataset.toastBound === "true") return;
    toast.dataset.toastBound = "true";

    const parsed = Number.parseInt(toast.dataset.dismissMs || "4500", 10);
    let remaining = Number.isFinite(parsed) && parsed > 0 ? parsed : 4500;
    let startedAt = 0;
    let timerId = null;

    const clearTimer = () => {
      if (timerId !== null) {
        window.clearTimeout(timerId);
        timerId = null;
      }
    };

    const startTimer = () => {
      if (toast.dataset.dismissing === "true") return;
      clearTimer();
      startedAt = Date.now();
      timerId = window.setTimeout(() => dismissToast(toast), remaining);
    };

    const pause = () => {
      if (timerId === null) return;
      clearTimer();
      const elapsed = Date.now() - startedAt;
      remaining = Math.max(1200, remaining - elapsed);
      toast.dataset.paused = "true";
    };

    const resume = () => {
      if (toast.matches(":hover") || toast.matches(":focus-within")) return;
      delete toast.dataset.paused;
      startTimer();
    };

    const closeBtn = toast.querySelector("[data-toast-close]");
    if (closeBtn) {
      closeBtn.addEventListener("click", () => {
        clearTimer();
        dismissToast(toast);
      });
    }

    toast.addEventListener("keydown", (event) => {
      if (event.key === "Escape") {
        clearTimer();
        dismissToast(toast);
      }
    });

    toast.addEventListener("mouseenter", pause);
    toast.addEventListener("mouseleave", resume);
    toast.addEventListener("focusin", pause);
    toast.addEventListener("focusout", (event) => {
      if (!toast.contains(event.relatedTarget)) {
        resume();
      }
    });

    startTimer();
  }

  function initToasts(root) {
    const scope = root && root.querySelectorAll ? root : document;
    scope.querySelectorAll("[data-flash-toast]").forEach(bindToast);
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", () => initToasts(document));
  } else {
    initToasts(document);
  }

  document.addEventListener("htmx:afterSwap", (event) => {
    initToasts(event.target || document);
  });
})();
