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

  const SVG_NS = "http://www.w3.org/2000/svg";

  function buildIconSvg(kind, className) {
    const svg = document.createElementNS(SVG_NS, "svg");
    svg.setAttribute("viewBox", "0 0 24 24");
    svg.setAttribute("fill", "none");
    svg.setAttribute("stroke", "currentColor");
    svg.setAttribute("stroke-width", "1.9");
    svg.setAttribute("stroke-linecap", "round");
    svg.setAttribute("stroke-linejoin", "round");
    svg.setAttribute("class", className);
    svg.setAttribute("aria-hidden", "true");

    const addEl = (tag, attrs) => {
      const el = document.createElementNS(SVG_NS, tag);
      Object.entries(attrs).forEach(([k, v]) => el.setAttribute(k, v));
      svg.appendChild(el);
    };

    if (kind === "close") {
      addEl("path", { d: "M18 6 6 18" });
      addEl("path", { d: "m6 6 12 12" });
    } else if (kind === "error") {
      addEl("circle", { cx: "12", cy: "12", r: "9.5" });
      addEl("path", { d: "m15 9-6 6" });
      addEl("path", { d: "m9 9 6 6" });
    } else if (kind === "warning") {
      addEl("path", {
        d: "m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3Z",
      });
      addEl("path", { d: "M12 9v4" });
      addEl("path", { d: "M12 17h.01" });
    } else if (kind === "info") {
      addEl("circle", { cx: "12", cy: "12", r: "9.5" });
      addEl("path", { d: "M12 16v-4" });
      addEl("path", { d: "M12 8h.01" });
    } else {
      addEl("circle", { cx: "12", cy: "12", r: "9.5" });
      addEl("path", { d: "m8.5 12.2 2.4 2.4 4.8-5" });
    }

    return svg;
  }

  function showToast(detail) {
    if (!detail || typeof detail.message !== "string" || !detail.message.trim()) {
      return;
    }

    const kind =
      detail.kind === "error" || detail.kind === "warning" || detail.kind === "info"
        ? detail.kind
        : "success";
    const dismissMs =
      kind === "error" ? "6500" : kind === "warning" ? "6000" : "4500";

    let toaster = document.querySelector("[data-flash-toaster]");
    if (!toaster) {
      toaster = document.createElement("div");
      toaster.className = "flash-toaster";
      toaster.setAttribute("data-flash-toaster", "");
      (document.querySelector(".beacon-canvas") || document.body).appendChild(toaster);
    }

    const toast = document.createElement("div");
    toast.className = `flash-toast flash-toast-${kind}`;
    toast.setAttribute("role", kind === "error" ? "alert" : "status");
    toast.setAttribute("aria-live", kind === "error" ? "assertive" : "polite");
    toast.setAttribute("aria-atomic", "true");
    toast.setAttribute("data-flash-toast", "");
    toast.setAttribute("data-flash-kind", kind);
    toast.setAttribute("data-dismiss-ms", dismissMs);

    const iconWrap = document.createElement("span");
    iconWrap.className = "flash-toast-icon";
    iconWrap.setAttribute("aria-hidden", "true");
    iconWrap.appendChild(buildIconSvg(kind, "h-4 w-4"));
    toast.appendChild(iconWrap);

    const msg = document.createElement("p");
    msg.className = "flash-toast-message";
    msg.textContent = detail.message.trim();
    toast.appendChild(msg);

    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.className = "flash-toast-close";
    closeBtn.setAttribute("aria-label", "Dismiss notification");
    closeBtn.setAttribute("data-toast-close", "");
    closeBtn.appendChild(buildIconSvg("close", "h-3.5 w-3.5"));
    toast.appendChild(closeBtn);

    const progress = document.createElement("span");
    progress.className = "flash-toast-progress";
    progress.setAttribute("aria-hidden", "true");
    toast.appendChild(progress);

    toaster.appendChild(toast);
    bindToast(toast);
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

  document.addEventListener("beacon:toast", (event) => {
    showToast(event.detail);
  });
})();
