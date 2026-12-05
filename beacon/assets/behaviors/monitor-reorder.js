// Progressive-enhancement drag-and-drop reordering for Beacon's monitor list.
// Supports mouse HTML5 drag-and-drop, touch drag via `[data-drag-handle]`,
// and keyboard reordering (ArrowUp, ArrowDown, Home, End) on the grip handle,
// persisting new fractional positions via PATCH /monitors/{id}/position.
(function () {
  let dragState = null;
  let touchState = null;

  function getRows(list) {
    return Array.from(list.querySelectorAll(":scope > [data-monitor-row]"));
  }

  function announce(list, message) {
    const scope = list.parentElement || document;
    const region = scope.querySelector("[data-monitor-reorder-status]");
    if (!region) return;
    region.textContent = "";
    window.requestAnimationFrame(() => {
      region.textContent = message;
    });
  }

  function prefersReducedMotion() {
    return (
      typeof window.matchMedia === "function" &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches
    );
  }

  function clearFlipTransition(row) {
    if (row._flipCleanup) {
      row.removeEventListener("transitionend", row._flipCleanup);
      row._flipCleanup = null;
    }
    row.style.transition = "none";
    row.style.transform = "";
  }

  function moveWithFlip(list, row, beforeNode) {
    if (row.nextElementSibling === beforeNode) return false;

    const animate = !prefersReducedMotion();
    const rows = getRows(list);
    const beforeTops = new Map();

    if (animate) {
      for (const r of rows) {
        beforeTops.set(r, r.getBoundingClientRect().top);
      }
      for (const r of rows) {
        clearFlipTransition(r);
      }
    }

    list.insertBefore(row, beforeNode);

    if (animate) {
      const deltas = [];
      for (const r of rows) {
        if (r === row && r.classList.contains("is-dragging")) {
          r.style.transition = "";
          continue;
        }
        const oldTop = beforeTops.get(r);
        const newTop = r.getBoundingClientRect().top;
        const deltaY = oldTop - newTop;
        if (Math.abs(deltaY) >= 0.5) {
          deltas.push([r, deltaY]);
        } else {
          r.style.transition = "";
        }
      }

      if (deltas.length > 0) {
        for (const [r, deltaY] of deltas) {
          r.style.transform = `translateY(${deltaY}px)`;
        }
        // Commit inverted positions before enabling the return transition.
        void list.offsetHeight;
        for (const [r] of deltas) {
          r.style.transition = "transform 160ms cubic-bezier(0.2, 0, 0, 1)";
          r.style.transform = "";
          const cleanup = (ev) => {
            if (ev.target !== r || ev.propertyName !== "transform") return;
            r.style.transition = "";
            r.removeEventListener("transitionend", cleanup);
            if (r._flipCleanup === cleanup) {
              r._flipCleanup = null;
            }
          };
          r._flipCleanup = cleanup;
          r.addEventListener("transitionend", cleanup);
        }
      }
    }

    return true;
  }

  function findInsertBefore(list, draggedRow, clientY) {
    const rows = getRows(list);
    const listRect = list.getBoundingClientRect();
    for (const sibling of rows) {
      if (sibling === draggedRow) continue;
      // Measure against untransformed layout offsets to prevent flicker mid-FLIP.
      const relTop =
        sibling.offsetParent === list
          ? list.clientTop + sibling.offsetTop
          : sibling.offsetTop - list.offsetTop;
      const midpoint = listRect.top + relTop + sibling.offsetHeight / 2;
      if (clientY < midpoint) {
        return sibling;
      }
    }
    return null;
  }

  function restoreOrder(list, row, initialOrder) {
    const initialIdx = initialOrder.indexOf(row);
    if (initialIdx < 0) return;
    let beforeNode = null;
    for (let i = initialIdx + 1; i < initialOrder.length; i += 1) {
      if (initialOrder[i].parentNode === list) {
        beforeNode = initialOrder[i];
        break;
      }
    }
    moveWithFlip(list, row, beforeNode);
  }

  async function commitReorder(list, row, initialIndex, initialOrder) {
    const rows = getRows(list);
    const newIndex = rows.indexOf(row);
    if (newIndex < 0 || newIndex === initialIndex) return;

    const url = row.getAttribute("data-reorder-url");
    if (!url) return;

    const beforeId =
      newIndex > 0 ? rows[newIndex - 1].getAttribute("data-monitor-id") : null;
    const afterId =
      newIndex < rows.length - 1
        ? rows[newIndex + 1].getAttribute("data-monitor-id")
        : null;

    list.dataset.saving = "true";
    row.classList.add("is-saving");

    try {
      const resp = await fetch(url, {
        method: "PATCH",
        headers: {
          "Content-Type": "application/json",
          Accept: "application/json",
        },
        body: JSON.stringify({ before_id: beforeId, after_id: afterId }),
      });
      if (!resp.ok) {
        restoreOrder(list, row, initialOrder);
        announce(list, "Could not save monitor order. Order restored.");
        return;
      }
      const name = row.getAttribute("data-monitor-name") || "Monitor";
      announce(list, `Moved ${name} to position ${newIndex + 1} of ${rows.length}.`);
    } catch {
      restoreOrder(list, row, initialOrder);
      announce(list, "Network error while saving monitor order. Order restored.");
    } finally {
      delete list.dataset.saving;
      row.classList.remove("is-saving");
    }
  }

  // Native HTML5 drag-and-drop (desktop mouse)
  document.addEventListener("dragstart", (event) => {
    const target = event.target;
    if (!(target instanceof Element)) return;

    const row = target.closest("[data-monitor-row]");
    const list = row ? row.closest("[data-monitor-list]") : null;
    if (!row || !list) return;

    if (
      target !== row &&
      target.closest("a, button, input, select, textarea")
    ) {
      return;
    }

    const initialOrder = getRows(list);
    if (list.dataset.saving === "true" || initialOrder.length <= 1) {
      event.preventDefault();
      return;
    }

    dragState = {
      list,
      row,
      initialIndex: initialOrder.indexOf(row),
      initialOrder,
      dropped: false,
      cancelled: false,
    };

    if (event.dataTransfer) {
      event.dataTransfer.effectAllowed = "move";
      event.dataTransfer.setData(
        "text/plain",
        row.getAttribute("data-monitor-id") || "",
      );
    }

    // Apply placeholder styling after the browser snapshots the drag ghost.
    window.requestAnimationFrame(() => {
      if (dragState && dragState.row === row) {
        row.classList.add("is-dragging");
        list.classList.add("is-reordering");
      }
    });
  });

  document.addEventListener("dragover", (event) => {
    if (!dragState || dragState.cancelled) return;
    event.preventDefault();
    if (event.dataTransfer) {
      event.dataTransfer.dropEffect = "move";
    }
    const beforeNode = findInsertBefore(
      dragState.list,
      dragState.row,
      event.clientY,
    );
    moveWithFlip(dragState.list, dragState.row, beforeNode);
  });

  document.addEventListener("drop", (event) => {
    if (!dragState || dragState.cancelled) return;
    event.preventDefault();
    dragState.dropped = true;
  });

  document.addEventListener("dragend", () => {
    if (!dragState) return;
    const state = dragState;
    dragState = null;

    state.row.classList.remove("is-dragging");
    state.list.classList.remove("is-reordering");

    if (state.cancelled || !state.dropped) {
      restoreOrder(state.list, state.row, state.initialOrder);
      return;
    }

    void commitReorder(
      state.list,
      state.row,
      state.initialIndex,
      state.initialOrder,
    );
  });

  // Keyboard reordering on `[data-drag-handle]` + Escape cancellation
  document.addEventListener("keydown", (event) => {
    if (dragState && event.key === "Escape") {
      dragState.cancelled = true;
      restoreOrder(dragState.list, dragState.row, dragState.initialOrder);
      dragState.row.classList.remove("is-dragging");
      dragState.list.classList.remove("is-reordering");
      return;
    }

    const target = event.target;
    if (!(target instanceof Element)) return;
    const handle = target.closest("[data-drag-handle]");
    if (!handle) return;

    if (
      event.key !== "ArrowUp" &&
      event.key !== "ArrowDown" &&
      event.key !== "Home" &&
      event.key !== "End"
    ) {
      return;
    }

    const row = handle.closest("[data-monitor-row]");
    const list = row ? row.closest("[data-monitor-list]") : null;
    if (!row || !list || list.dataset.saving === "true") return;

    const initialOrder = getRows(list);
    const idx = initialOrder.indexOf(row);
    if (idx < 0 || initialOrder.length <= 1) return;

    let beforeNode;
    if (event.key === "ArrowUp") {
      if (idx === 0) return;
      beforeNode = initialOrder[idx - 1];
    } else if (event.key === "ArrowDown") {
      if (idx === initialOrder.length - 1) return;
      beforeNode = initialOrder[idx + 2] || null;
    } else if (event.key === "Home") {
      if (idx === 0) return;
      beforeNode = initialOrder[0];
    } else {
      if (idx === initialOrder.length - 1) return;
      beforeNode = null;
    }

    event.preventDefault();
    moveWithFlip(list, row, beforeNode);
    handle.focus();
    void commitReorder(list, row, idx, initialOrder);
  });

  // Touch drag support on `[data-drag-handle]`
  document.addEventListener(
    "touchstart",
    (event) => {
      if (event.touches.length !== 1) return;
      const target = event.target;
      if (!(target instanceof Element)) return;
      const handle = target.closest("[data-drag-handle]");
      if (!handle) return;

      const row = handle.closest("[data-monitor-row]");
      const list = row ? row.closest("[data-monitor-list]") : null;
      if (!row || !list || list.dataset.saving === "true") return;

      const initialOrder = getRows(list);
      if (initialOrder.length <= 1) return;

      touchState = {
        list,
        row,
        initialIndex: initialOrder.indexOf(row),
        initialOrder,
      };
      row.classList.add("is-dragging");
      list.classList.add("is-reordering");
    },
    { passive: true },
  );

  document.addEventListener(
    "touchmove",
    (event) => {
      if (!touchState || event.touches.length !== 1) return;
      event.preventDefault();
      const touch = event.touches[0];
      const beforeNode = findInsertBefore(
        touchState.list,
        touchState.row,
        touch.clientY,
      );
      moveWithFlip(touchState.list, touchState.row, beforeNode);
    },
    { passive: false },
  );

  document.addEventListener("touchend", () => {
    if (!touchState) return;
    const state = touchState;
    touchState = null;

    state.row.classList.remove("is-dragging");
    state.list.classList.remove("is-reordering");
    void commitReorder(
      state.list,
      state.row,
      state.initialIndex,
      state.initialOrder,
    );
  });

  document.addEventListener("touchcancel", () => {
    if (!touchState) return;
    const state = touchState;
    touchState = null;

    state.row.classList.remove("is-dragging");
    state.list.classList.remove("is-reordering");
    restoreOrder(state.list, state.row, state.initialOrder);
  });
})();
