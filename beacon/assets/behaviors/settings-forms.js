// Progressive-enhancement interactive handlers for Beacon:
// 1. JSON forms on /account (Personal Access Tokens) and /organization (Outgoing Webhooks),
//    appending newly created items live to their tables and displaying one-time secrets with copy.
// 2. Delegated `[data-copy-text]` copy-to-clipboard buttons (e.g. one-time heartbeat secret).
// 3. `a[data-token-edit]` links that fill the shared token edit dialog before dialogs.js opens it.
(function () {
  const TOKEN_ID_PLACEHOLDER = "__TOKEN_ID__";

  function appendWebhookRow(tbodyId, data) {
    const tbody = document.getElementById(tbodyId);
    if (!tbody || !data || !data.id) return;

    const empty = document.getElementById("webhooks-empty");
    if (empty) empty.classList.add("hidden");
    const wrap = document.getElementById("webhooks-table-wrap");
    if (wrap) wrap.classList.remove("hidden");

    const tr = document.createElement("tr");
    tr.id = `webhook-row-${String(data.id)}`;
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
    const statusWrap = document.createElement("span");
    statusWrap.id = `webhook-status-${String(data.id)}`;
    statusWrap.className = "inline-flex flex-col items-start gap-1";
    const badge = document.createElement("span");
    badge.className = "status-pill pill-up";
    badge.textContent = "Active";
    statusWrap.appendChild(badge);
    statusTd.appendChild(statusWrap);
    tr.appendChild(statusTd);

    const actionTd = document.createElement("td");
    actionTd.className = "text-right";
    if (
      typeof data.delete_url === "string" &&
      data.delete_url.startsWith("/") &&
      typeof data.delete_token === "string" &&
      data.delete_token.length > 0
    ) {
      const actionsWrap = document.createElement("div");
      actionsWrap.className = "inline-flex flex-wrap items-center justify-end gap-2";
      const deleteBtn = document.createElement("button");
      deleteBtn.type = "button";
      deleteBtn.className = "btn-destructive btn-sm";
      deleteBtn.setAttribute("hx-delete", data.delete_url);
      deleteBtn.setAttribute(
        "hx-headers",
        JSON.stringify({ "X-CSRF-Token": data.delete_token }),
      );
      deleteBtn.setAttribute(
        "hx-confirm",
        `Delete webhook ${data.name || ""}?`,
      );
      deleteBtn.textContent = "Delete";
      actionsWrap.appendChild(deleteBtn);
      actionTd.appendChild(actionsWrap);
    }
    tr.appendChild(actionTd);

    tbody.prepend(tr);
    if (window.htmx && typeof window.htmx.process === "function") {
      window.htmx.process(tr);
    }
  }

  function appendTokenRow(tbodyId, data) {
    const tbody = document.getElementById(tbodyId);
    if (!tbody || !data || !data.id) return;

    const wrap = document.getElementById("tokens-table-wrap");
    if (wrap) wrap.classList.remove("hidden");

    const tr = document.createElement("tr");
    tr.setAttribute("data-token-id", String(data.id));

    const descTd = document.createElement("td");
    descTd.className = "font-medium break-words";
    descTd.textContent = data.description || "";
    tr.appendChild(descTd);

    const orgTd = document.createElement("td");
    orgTd.className = "break-words";
    orgTd.textContent = data.organization_name || "";
    tr.appendChild(orgTd);

    const permTd = document.createElement("td");
    const badge = document.createElement("span");
    const isWrite = data.permission === "write";
    badge.className = isWrite ? "status-pill pill-pending" : "status-pill pill-up";
    badge.textContent = isWrite ? "Read and write" : "Read-only";
    permTd.appendChild(badge);
    tr.appendChild(permTd);

    const createdTd = document.createElement("td");
    createdTd.className = "text-xs text-muted-foreground";
    createdTd.textContent = "Just now";
    tr.appendChild(createdTd);

    const actionTd = document.createElement("td");
    actionTd.className = "text-right";
    const hrefTemplate = tbody.getAttribute("data-edit-href-template") || "";
    if (hrefTemplate) {
      const edit = document.createElement("a");
      edit.href = hrefTemplate.replace(TOKEN_ID_PLACEHOLDER, encodeURIComponent(String(data.id)));
      edit.className = "btn-outline btn-sm";
      edit.setAttribute("data-dialog-open", "token-edit-dialog");
      edit.setAttribute("data-token-edit", "");
      edit.setAttribute("data-token-id", String(data.id));
      edit.setAttribute("data-token-name", data.description || "");
      edit.setAttribute("data-token-organization", data.organization_name || "");
      edit.setAttribute("aria-label", `Edit token ${data.description || ""}`);
      edit.textContent = "Edit";
      actionTd.appendChild(edit);
    }
    tr.appendChild(actionTd);

    tbody.prepend(tr);
  }

  // Point the shared dialog at the clicked token. dialogs.js opens it in the same
  // click, so the forms and fields are filled before the dialog renders.
  document.addEventListener("click", (event) => {
    if (!(event.target instanceof Element)) return;
    const trigger = event.target.closest("a[data-token-edit]");
    if (!trigger) return;
    const dialog = document.getElementById(trigger.getAttribute("data-dialog-open") || "");
    if (!dialog) return;

    const tokenId = encodeURIComponent(trigger.getAttribute("data-token-id") || "");
    for (const form of dialog.querySelectorAll("form[data-action-template]")) {
      const template = form.getAttribute("data-action-template") || "";
      form.setAttribute("action", template.replace(TOKEN_ID_PLACEHOLDER, tokenId));
    }
    const nameInput = dialog.querySelector("input[data-token-edit-name]");
    if (nameInput) nameInput.value = trigger.getAttribute("data-token-name") || "";
    const organization = dialog.querySelector("[data-token-edit-organization]");
    if (organization) {
      organization.textContent = trigger.getAttribute("data-token-organization") || "";
    }
  });

  document.addEventListener("click", async (event) => {
    const copyBtn = event.target.closest("[data-copy-text]");
    if (!copyBtn) return;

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
  });

  document.addEventListener("submit", async (event) => {
    const form = event.target.closest("form[data-json-form]");
    if (!form) return;
    event.preventDefault();

    const outId = form.getAttribute("data-result-target");
    const out = outId ? document.getElementById(outId) : null;
    const webhookTableId = form.getAttribute("data-webhook-table");
    const tokenTableId = form.getAttribute("data-token-table");
    const tokenLimit = Number.parseInt(form.getAttribute("data-token-limit") || "", 10);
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
      if (tokenTableId && data.id) {
        appendTokenRow(tokenTableId, data);
        const countEl = document.getElementById("token-count");
        const activeCount =
          typeof data.active_token_count === "number"
            ? data.active_token_count
            : (Number.parseInt(countEl ? countEl.textContent || "0" : "0", 10) || 0) + 1;
        if (countEl) countEl.textContent = String(activeCount);
        const limit =
          typeof data.max_tokens === "number" ? data.max_tokens : tokenLimit;
        if (Number.isFinite(limit) && activeCount >= limit) {
          form.hidden = true;
          const notice = document.getElementById("token-limit-notice");
          if (notice) notice.hidden = false;
        }
      }

      if (out) {
        out.textContent = "";
        const box = document.createElement("div");
        box.className = "bc-secret-banner space-y-2 text-sm";

        const title = document.createElement("p");
        title.className = "font-semibold";
        const secret = data.token || data.signing_secret;
        title.textContent = secret
          ? "Created. Copy this secret now. It is shown once."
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
