// Progressive-enhancement copy button behavior for invite links and ping commands.
(() => {
  document.addEventListener("click", async (event) => {
    if (!(event.target instanceof Element)) return;
    const btn = event.target.closest("button[data-copy-text], button[data-copy-target]");
    if (!btn) return;

    let text = btn.getAttribute("data-copy-text") || "";
    const targetId = btn.getAttribute("data-copy-target");
    if (!text && targetId) {
      const target = document.getElementById(targetId);
      if (target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement) {
        text = target.value;
      } else if (target) {
        text = (target.textContent || "").trim();
      }
    }
    if (!text) return;

    try {
      if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
        await navigator.clipboard.writeText(text);
      } else {
        const tmp = document.createElement("textarea");
        tmp.value = text;
        tmp.setAttribute("readonly", "");
        tmp.style.position = "fixed";
        tmp.style.opacity = "0";
        document.body.appendChild(tmp);
        tmp.select();
        document.execCommand("copy");
        tmp.remove();
      }

      const original = btn.dataset.copyOriginal || btn.textContent || "Copy";
      btn.dataset.copyOriginal = original;
      btn.textContent = btn.dataset.copiedLabel || "Copied";
      btn.dataset.copied = "true";
      window.clearTimeout(Number(btn.dataset.copyTimer || 0));
      const timer = window.setTimeout(() => {
        btn.textContent = btn.dataset.copyOriginal || original;
        delete btn.dataset.copied;
      }, 2000);
      btn.dataset.copyTimer = String(timer);
    } catch {
      // Leave the button text unchanged if clipboard access is blocked.
    }
  });
})();
