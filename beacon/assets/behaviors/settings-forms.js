// Progressive-enhancement JSON form handler for Beacon's admin API forms
// (Personal Access Tokens and Outgoing Webhooks) so one-time secrets render
// safely in an accessible live region right after creation.
document.addEventListener("submit", async (event) => {
  const form = event.target.closest("form[data-json-form]");
  if (!form) return;
  event.preventDefault();

  const outId = form.getAttribute("data-result-target");
  const out = outId ? document.getElementById(outId) : null;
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
    if (out) {
      out.textContent = "";
      const box = document.createElement("div");
      box.className = "rounded-lg border border-border bg-muted/60 p-3.5 space-y-2 text-sm";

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
          "flex-1 min-w-0 rounded bg-background border border-border px-2.5 py-1.5 text-xs font-mono break-all select-all";
        code.setAttribute("translate", "no");
        code.textContent = secret;
        row.appendChild(code);

        const copyBtn = document.createElement("button");
        copyBtn.type = "button";
        copyBtn.className = "btn-outline btn-sm";
        copyBtn.textContent = "Copy secret";
        copyBtn.addEventListener("click", async () => {
          try {
            await navigator.clipboard.writeText(secret);
            copyBtn.textContent = "Copied";
          } catch {
            copyBtn.textContent = "Select & copy";
          }
        });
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
