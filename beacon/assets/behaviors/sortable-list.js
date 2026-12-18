// Reorder a [data-sortable-list] by dragging an item's [data-sortable-handle], or by focusing the
// handle and pressing Up or Down. Each move posts the item's new predecessor to its
// data-sortable-url. Saves run one at a time, in order. A failed save reloads the page so it
// shows the order the server kept.
(() => {
  const ITEM = "[data-sortable-item]";
  const EDGE = 64;
  let drag = null;
  let saving = Promise.resolve();

  const items = (list) => [...list.children].filter((el) => el.matches(ITEM));

  const announce = (list, item) => {
    const status = document.getElementById(list.dataset.sortableStatus || "");
    if (!status) return;
    const all = items(list);
    status.textContent = `Moved ${item.dataset.sortableName} to position ${all.indexOf(item) + 1} of ${all.length}.`;
  };

  const save = (list, item) => {
    const prev = item.previousElementSibling;
    const afterId = prev && prev.matches(ITEM) ? prev.dataset.sortableId : "";
    announce(list, item);
    saving = saving.then(async () => {
      try {
        const res = await fetch(item.dataset.sortableUrl, {
          method: "POST",
          headers: { "Content-Type": "application/x-www-form-urlencoded", "HX-Request": "true" },
          body: new URLSearchParams({ after_id: afterId }),
        });
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
      } catch {
        window.location.reload();
      }
    });
  };

  const finish = (cancelled) => {
    if (!drag) return;
    const { list, item, startNext } = drag;
    item.classList.remove("is-sorting");
    list.classList.remove("is-sorting");
    drag = null;
    if (cancelled) {
      list.insertBefore(item, startNext);
    } else if (item.nextElementSibling !== startNext) {
      save(list, item);
    }
  };

  document.addEventListener("pointerdown", (event) => {
    if (event.button !== 0 || !(event.target instanceof Element)) return;
    const handle = event.target.closest("[data-sortable-handle]");
    const item = handle && handle.closest(ITEM);
    const list = item && item.parentElement;
    if (!list || !list.matches("[data-sortable-list]")) return;
    event.preventDefault();
    handle.setPointerCapture(event.pointerId);
    drag = { list, item, startNext: item.nextElementSibling };
    item.classList.add("is-sorting");
    list.classList.add("is-sorting");
  });

  document.addEventListener("pointermove", (event) => {
    if (!drag) return;
    const { list, item } = drag;
    const y = event.clientY;
    const before = items(list).find((el) => {
      if (el === item) return false;
      const box = el.getBoundingClientRect();
      return y < box.top + box.height / 2;
    });
    if (before) {
      if (item.nextElementSibling !== before) list.insertBefore(item, before);
    } else {
      const last = items(list).at(-1);
      if (last !== item) last.after(item);
    }
    if (y < EDGE) window.scrollBy(0, -12);
    else if (y > window.innerHeight - EDGE) window.scrollBy(0, 12);
  });

  document.addEventListener("pointerup", () => finish(false));
  document.addEventListener("pointercancel", () => finish(true));

  document.addEventListener("keydown", (event) => {
    if (drag && event.key === "Escape") {
      finish(true);
      return;
    }
    if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
    if (!(event.target instanceof Element)) return;
    const handle = event.target.closest("[data-sortable-handle]");
    const item = handle && handle.closest(ITEM);
    const list = item && item.parentElement;
    if (!list || !list.matches("[data-sortable-list]")) return;
    event.preventDefault();
    if (event.key === "ArrowUp") {
      const prev = item.previousElementSibling;
      if (!prev || !prev.matches(ITEM)) return;
      prev.before(item);
    } else {
      const next = item.nextElementSibling;
      if (!next || !next.matches(ITEM)) return;
      next.after(item);
    }
    handle.focus();
    save(list, item);
  });
})();
