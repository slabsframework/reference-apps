// Live incident war-room WebSocket client for authenticated Beacon operators.
// Connects to /ws/incidents/{id}, renders live responder presence pills, and
// lets responders exchange real-time notes without page reloads.
(function () {
  const MAX_NOTES = 50;

  function initWarRoom(root) {
    const wsPath = root.getAttribute("data-ws-url");
    if (!wsPath) return;

    const statusPill = root.querySelector("[data-warroom-status]");
    const statusDot = root.querySelector("[data-warroom-dot]");
    const statusLabel = root.querySelector("[data-warroom-status-label]");
    const respondersBox = root.querySelector("[data-warroom-responders]");
    const notesBox = root.querySelector("[data-warroom-notes]");
    const form = root.querySelector("[data-warroom-form]");
    const input = root.querySelector("[data-warroom-input]");
    const sendBtn = root.querySelector("[data-warroom-send]");

    let socket = null;
    let reconnectTimer = null;
    let closedByPage = false;

    function setConnectionState(state, label) {
      if (statusLabel) statusLabel.textContent = label;
      if (statusPill) {
        statusPill.className =
          state === "connected"
            ? "status-pill pill-up"
            : state === "reconnecting"
              ? "status-pill pill-degraded"
              : "status-pill pill-pending";
      }
      if (statusDot) {
        statusDot.className =
          state === "connected"
            ? "beacon-dot beacon-dot-up"
            : state === "reconnecting"
              ? "beacon-dot beacon-dot-degraded"
              : "beacon-dot beacon-dot-pending";
      }
      if (sendBtn) sendBtn.disabled = state !== "connected";
    }

    function renderResponders(entries) {
      if (!respondersBox) return;
      respondersBox.textContent = "";
      if (!Array.isArray(entries) || entries.length === 0) {
        const empty = document.createElement("p");
        empty.className = "text-muted-foreground";
        empty.textContent = "No responders currently connected.";
        respondersBox.appendChild(empty);
        return;
      }

      const seen = new Map();
      for (const entry of entries) {
        const key = String(entry.key || "");
        const display =
          entry.meta && typeof entry.meta.name === "string" && entry.meta.name.trim()
            ? entry.meta.name.trim()
            : key || "Responder";
        if (!seen.has(key || display)) {
          seen.set(key || display, display);
        }
      }

      const ul = document.createElement("ul");
      ul.className = "flex flex-wrap gap-2";
      for (const display of seen.values()) {
        const li = document.createElement("li");
        li.className = "status-pill pill-up";

        const dot = document.createElement("span");
        dot.className = "beacon-dot beacon-dot-up";
        dot.setAttribute("aria-hidden", "true");
        li.appendChild(dot);

        const span = document.createElement("span");
        span.textContent = display;
        li.appendChild(span);

        ul.appendChild(li);
      }
      respondersBox.appendChild(ul);
    }

    function appendNote(author, note) {
      if (!notesBox || !note) return;
      const item = document.createElement("div");
      item.className = "bc-warroom-note";

      const textWrap = document.createElement("div");
      textWrap.className = "min-w-0 flex-1 break-words";

      const strong = document.createElement("strong");
      strong.className = "font-semibold text-foreground mr-1.5";
      strong.textContent = author || "Responder";
      textWrap.appendChild(strong);

      const body = document.createElement("span");
      body.className = "text-foreground/90";
      body.textContent = note;
      textWrap.appendChild(body);
      item.appendChild(textWrap);

      const ts = document.createElement("time");
      ts.className = "font-mono text-[0.7rem] text-muted-foreground shrink-0";
      ts.textContent = new Date().toLocaleTimeString([], {
        hour: "2-digit",
        minute: "2-digit",
        second: "2-digit",
      });
      item.appendChild(ts);

      notesBox.appendChild(item);
      while (notesBox.children.length > MAX_NOTES) {
        notesBox.removeChild(notesBox.firstElementChild);
      }
      notesBox.scrollTop = notesBox.scrollHeight;
    }

    function connect() {
      if (closedByPage) return;
      const proto = window.location.protocol === "https:" ? "wss:" : "ws:";
      const url = `${proto}//${window.location.host}${wsPath}`;
      try {
        socket = new WebSocket(url);
      } catch {
        setConnectionState("disconnected", "Offline");
        return;
      }

      socket.addEventListener("open", () => {
        setConnectionState("connected", "Connected");
      });

      socket.addEventListener("message", (event) => {
        let payload;
        try {
          payload = JSON.parse(event.data);
        } catch {
          return;
        }
        if (!payload || typeof payload !== "object") return;
        if (payload.event === "presence" && payload.data) {
          renderResponders(payload.data.entries);
        } else if (payload.event === "responder_note" && payload.data) {
          appendNote(payload.data.author, payload.data.note);
        }
      });

      socket.addEventListener("close", () => {
        if (closedByPage) return;
        setConnectionState("reconnecting", "Reconnecting…");
        reconnectTimer = window.setTimeout(connect, 3000);
      });

      socket.addEventListener("error", () => {
        if (socket && socket.readyState === WebSocket.OPEN) {
          socket.close();
        }
      });
    }

    if (form && input) {
      form.addEventListener("submit", (event) => {
        event.preventDefault();
        const text = input.value.trim();
        if (!text || !socket || socket.readyState !== WebSocket.OPEN) return;
        socket.send(text);
        input.value = "";
        input.focus();
      });
    }

    window.addEventListener("beforeunload", () => {
      closedByPage = true;
      if (reconnectTimer) window.clearTimeout(reconnectTimer);
      if (socket) socket.close();
    });

    connect();
  }

  function boot() {
    document.querySelectorAll("[data-incident-warroom]").forEach(initWarRoom);
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", boot);
  } else {
    boot();
  }
})();
