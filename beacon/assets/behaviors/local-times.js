// Date pickers in a form marked data-local-times show and accept the
// visitor's own time zone. The server renders UTC defaults; this rewrites
// them in local time and sends UTC copies on submit. Without JavaScript,
// the pickers read as UTC, which the hint under them says.
(() => {
  const pad = (n) => String(n).padStart(2, "0");
  const toPickerValue = (d) =>
    `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
  const fromPickerValue = (value) => {
    const d = new Date(value);
    return Number.isNaN(d.getTime()) ? null : d;
  };

  function setup(form) {
    if (form.dataset.localTimesReady) return;
    form.dataset.localTimesReady = "1";

    const pickers = form.querySelectorAll('input[type="datetime-local"][data-utc-target]');
    for (const picker of pickers) {
      const d = fromPickerValue(picker.dataset.utcDefault || "");
      if (d) picker.value = toPickerValue(d);
    }

    const zone = Intl.DateTimeFormat().resolvedOptions().timeZone;
    const hint = form.querySelector("[data-time-zone-label]");
    if (hint && zone) {
      hint.textContent = `Times are in ${zone.replace(/_/g, " ")}. Pick a start of now or earlier to begin the maintenance right away.`;
    }

    // Moving the start keeps the window the same length.
    const [start, end] = pickers;
    if (start && end) {
      let previous = fromPickerValue(start.value);
      start.addEventListener("change", () => {
        const next = fromPickerValue(start.value);
        const endAt = fromPickerValue(end.value);
        if (previous && next && endAt) {
          end.value = toPickerValue(new Date(endAt.getTime() + (next - previous)));
        }
        previous = next;
        end.min = start.value;
      });
      end.min = start.value;
    }

    // A page left open goes stale: reopening the dialog restarts untouched pickers at now.
    let edited = false;
    for (const picker of pickers) picker.addEventListener("input", () => { edited = true; });
    const dialog = form.closest("dialog");
    if (dialog && start && end) {
      dialog.addEventListener("toggle", (event) => {
        if (event.newState !== "open" || edited) return;
        const startAt = fromPickerValue(start.value);
        const endAt = fromPickerValue(end.value);
        const length = startAt && endAt ? endAt - startAt : 30 * 60 * 1000;
        const now = new Date();
        now.setSeconds(0, 0);
        start.value = toPickerValue(now);
        end.value = toPickerValue(new Date(now.getTime() + length));
        end.min = start.value;
      });
    }

    form.addEventListener("submit", () => {
      for (const picker of pickers) {
        const hidden = form.querySelector(`input[name="${picker.dataset.utcTarget}"]`);
        const d = fromPickerValue(picker.value);
        if (hidden) hidden.value = d ? d.toISOString() : "";
      }
    });
  }

  const run = () => document.querySelectorAll("form[data-local-times]").forEach(setup);
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", run, { once: true });
  } else {
    run();
  }
  document.addEventListener("htmx:afterSettle", run);
})();
