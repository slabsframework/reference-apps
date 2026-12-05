// Progressive-enhancement interactive handlers for Beacon:
// 1. JSON forms on /settings (Personal Access Tokens & Outgoing Webhooks), appending
//    newly created webhooks live to the table and displaying one-time secrets with copy.
// 2. Delegated `[data-copy-text]` copy-to-clipboard buttons (e.g. one-time heartbeat secret).
// 3. Delegated `[data-reorder-btn]` monitor reorder controls calling PATCH /monitors/{id}/position.
(function () {
  function appendWebhookRow(tbodyId, data) {
    const tbody = document.getElementById(tbodyId);
    if (!tbody || !data || !data.id) return;

    const empty = document.getElementById("webhooks-empty");
    if (empty) empty.classList.add("hidden");
    const wrap = document.getElementById("webhooks-table-wrap");
    if (wrap) wrap.classList.remove("hidden");

    const tr = document.createElement("tr");
    tr.setAttribute("data-webhook-id", String(data.id));

    const nameTd = document.createElement("td");
    nameTd.className = "font-medium";
    nameTd.textContent = data.name || "";
    tr.appendChild(nameTd);

    const urlTd = document.createElement("td");
    const urlCode = document.createElement("code");
    urlCode.className = "text-xs font-mono break-all";
    urlCode.textContent = data.url || "";
    urlTd.appendChild(urlCode);
    tr.appendChild(urlTd);

    const actionsTd = document.createElement("td");
    const actionsCode = document.createElement("code");
    actionsCode.className = "text-xs font-mono break-all";
    actionsCode.textContent = JSON.stringify(data.subscribed_actions || []);
    actionsTd.appendChild(actionsCode);
    tr.appendChild(actionsTd);

    const statusTd = document.createElement("td");
    const badge = document.createElement("span");
    badge.className = "status-pill pill-up";
    badge.textContent = "Active";
    statusTd.appendChild(badge);
    tr.appendChild(statusTd);

    tbody.prepend(tr);
  }

  function updateReorderButtons(list) {
    const rows = Array.from(list.querySelectorAll("[data-monitor-row]"));
    rows.forEach((row, idx) => {
      const up = row.querySelector('[data-reorder-btn="up"]');
      const down = row.querySelector('[data-reorder-btn="down"]');
      if (up) up.disabled = idx === 0;
      if (down) down.disabled = idx === rows.length - 1;
    });
  }

  document.addEventListener("click", async (event) => {
    const copyBtn = event.target.closest("[data-copy-text]");
    if (copyBtn) {
      const text = copyBtn.getAttribute("data-copy-text") || "";
      const original = copyBtn.textContent || "Copy";
      try {
        await navigator.clipboard.writeText(text);
        copyBtn.textContent = "Copied";
        window.setTimeout(() => {
          copyBtn.textContent = original;
        }, 2000);
      } catch {
        copyBtn.textContent = "Select & copy";
      }
      return;
    }

    const reorderBtn = event.target.closest("[data-reorder-btn]");
    if (!reorderBtn || reorderBtn.disabled) return;

    const row = reorderBtn.closest("[data-monitor-row]");
    const list = row ? row.closest("[data-monitor-list]") : null;
    if (!row || !list) return;

    const dir = reorderBtn.getAttribute("data-reorder-btn");
    const rows = Array.from(list.querySelectorAll("[data-monitor-row]"));
    const idx = rows.indexOf(row);
    if (idx < 0) return;

    let beforeId = null;
    let afterId = null;
    if (dir === "up" && idx > 0) {
      beforeId = idx >= 2 ? rows[idx - 2].getAttribute("data-monitor-id") : null;
      afterId = rows[idx - 1].getAttribute("data-monitor-id");
    } else if (dir === "down" && idx < rows.length - 1) {
      beforeId = rows[idx + 1].getAttribute("data-monitor-id");
      afterId =
        idx + 2 < rows.length
          ? rows[idx + 2].getAttribute("data-monitor-id")
          : null;
    } else {
      return;
    }

    const url = row.getAttribute("data-reorder-url");
    if (!url) return;

    const buttons = list.querySelectorAll("[data-reorder-btn]");
    buttons.forEach((b) => {
      b.disabled = true;
    });

    try {
      const resp = await fetch(url, {
        method: "PATCH",
        headers: {
          "Content-Type": "application/json",
          Accept: "application/json",
        },
        body: JSON.stringify({ before_id: beforeId, after_id: afterId }),
      });
      if (resp.ok) {
        if (dir === "up") {
          list.insertBefore(row, rows[idx - 1]);
        } else {
          list.insertBefore(rows[idx + 1], row);
        }
      }
    } finally {
      updateReorderButtons(list);
    }
  });

  document.addEventListener("submit", async (event) => {
    const form = event.target.closest("form[data-json-form]");
    if (!form) return;
    event.preventDefault();

    const outId = form.getAttribute("data-result-target");
    const out = outId ? document.getElementById(outId) : null;
    const webhookTableId = form.getAttribute("data-webhook-table");
    const submitBtn = form.querySelector('button[type="submit"]');
    const originalLabel = submitBtn ? submitBtn.textContent : "";

    const formData = new FormData(form);
    const payload = {};
    for (const [key, value] of formData.entries()) {
      if (key === "subscribed_actions") {
        payload[key] = String(value)
          .split(",")
          .map((s) => s.trim())
          .filter(Boolean);
      } else {
        payload[key] = String(value).trim();
      }
    }

    if (submitBtn) {
      submitBtn.disabled = true;
      submitBtn.textContent = "Saving…";
    }

    try {
      const resp = await fetch(form.action, {
        method: form.method || "POST",
        headers: {
          "Content-Type": "application/json",
          Accept: "application/json",
        },
        body: JSON.stringify(payload),
      });
      const data = await resp.json().catch(() => ({}));

      if (!resp.ok) {
        if (out) {
          out.textContent = "";
          const box = document.createElement("div");
          box.className = "alert";
          box.setAttribute("data-variant", "destructive");
          box.setAttribute("role", "alert");
          box.textContent =
            data.message || "Unable to save. Check the fields and try again.";
          out.appendChild(box);
        }
        return;
      }

      form.reset();
      if (webhookTableId && data.id) {
        appendWebhookRow(webhookTableId, data);
      }

      if (out) {
        out.textContent = "";
        const box = document.createElement("div");
        box.className = "bc-secret-banner space-y-2 text-sm";

        const title = document.createElement("p");
        title.className = "font-semibold";
        const secret = data.token || data.signing_secret;
        title.textContent = secret
          ? "Created — copy this secret now (shown once):"
          : "Saved.";
        box.appendChild(title);

        if (secret) {
          const row = document.createElement("div");
          row.className = "flex flex-wrap items-center gap-2";

          const code = document.createElement("code");
          code.className =
            "flex-1 min-w-0 rounded-md bg-background border border-border px-2.5 py-1.5 text-xs font-mono break-all select-all";
          code.setAttribute("translate", "no");
          code.textContent = secret;
          row.appendChild(code);

          const copyBtn = document.createElement("button");
          copyBtn.type = "button";
          copyBtn.className = "btn-outline btn-sm";
          copyBtn.setAttribute("data-copy-text", secret);
          copyBtn.textContent = "Copy secret";
          row.appendChild(copyBtn);
          box.appendChild(row);
        }

        out.appendChild(box);
      }
    } catch {
      if (out) {
        out.textContent = "Network error. Check your connection and try again.";
      }
    } finally {
      if (submitBtn) {
        submitBtn.disabled = false;
        submitBtn.textContent = originalLabel;
      }
    }
  });
})();
