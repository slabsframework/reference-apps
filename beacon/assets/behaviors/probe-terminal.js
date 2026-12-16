// Live Probe Stream terminal for Beacon's status page.
// Connects to /stream/status via EventSource and tails formatted probe,
// heartbeat, and incident events directly above the animated waiting prompt.
(() => {
  const MAX_LINES = 60;

  function pad2(n) {
    return String(n).padStart(2, "0");
  }

  function formatLocalClock(iso) {
    const d = iso ? new Date(iso) : new Date();
    if (Number.isNaN(d.getTime())) {
      const now = new Date();
      return `${pad2(now.getHours())}:${pad2(now.getMinutes())}:${pad2(now.getSeconds())}`;
    }
    return `${pad2(d.getHours())}:${pad2(d.getMinutes())}:${pad2(d.getSeconds())}`;
  }

  function buildMonitorDirectory() {
    const map = new Map();
    const el = document.getElementById("beacon-status-data");
    if (!el || !el.textContent) return map;
    try {
      const parsed = JSON.parse(el.textContent);
      if (Array.isArray(parsed.monitors)) {
        for (const m of parsed.monitors) {
          if (m && m.id && m.name) {
            map.set(m.id, m.name);
          }
        }
      }
    } catch {
      // Ignore malformed seed JSON.
    }
    return map;
  }

  function statusTone(status) {
    switch (status) {
      case "up":
      case "resolved":
        return "up";
      case "degraded":
      case "investigating":
      case "identified":
      case "monitoring":
        return "degraded";
      case "down":
        return "down";
      default:
        return "pending";
    }
  }

  function statusLabel(status) {
    switch (status) {
      case "up":
        return "UP";
      case "degraded":
        return "DEGRADED";
      case "down":
        return "DOWN";
      case "investigating":
        return "INVESTIGATING";
      case "identified":
        return "IDENTIFIED";
      case "monitoring":
        return "MONITORING";
      case "resolved":
        return "RESOLVED";
      default:
        return String(status || "OK").toUpperCase();
    }
  }

  function codeClass(code) {
    if (typeof code !== "number") return "probe-code probe-code-muted";
    if (code >= 200 && code < 300) return "probe-code probe-code-ok";
    if (code >= 300 && code < 500) return "probe-code probe-code-warn";
    return "probe-code probe-code-err";
  }

  function latencyClass(ms) {
    if (typeof ms !== "number") return "probe-latency";
    if (ms >= 800) return "probe-latency probe-latency-slow";
    if (ms >= 300) return "probe-latency probe-latency-warn";
    return "probe-latency probe-latency-fast";
  }

  function buildEventLine(payload, monitors) {
    const row = document.createElement("div");
    const rawStatus = typeof payload.status === "string" ? payload.status : "up";
    const tone = statusTone(rawStatus);
    row.className = `probe-line probe-line-fresh probe-line-${tone}`;

    const ts = document.createElement("time");
    ts.className = "probe-ts";
    const iso = payload.checked_at || payload.updated_at || new Date().toISOString();
    ts.dateTime = iso;
    ts.title = iso;
    ts.textContent = formatLocalClock(iso);
    row.appendChild(ts);

    const isIncident = payload.kind === "incident" || Boolean(payload.incident_id);
    const isHeartbeat = payload.kind === "heartbeat";

    const tag = document.createElement("span");
    if (isIncident) {
      tag.className = "probe-tag probe-tag-incident";
      tag.textContent = "INCIDENT";
    } else if (isHeartbeat) {
      tag.className = "probe-tag probe-tag-heartbeat";
      tag.textContent = "PING";
    } else {
      tag.className = "probe-tag probe-tag-probe";
      tag.textContent = "PROBE";
    }
    row.appendChild(tag);

    const name = document.createElement("span");
    name.className = "probe-name";
    if (isIncident) {
      name.textContent =
        payload.title ||
        (payload.severity ? `${payload.severity} incident update` : "Status incident update");
    } else {
      const resolvedName =
        payload.monitor_name ||
        (payload.monitor_id && monitors.get(payload.monitor_id)) ||
        payload.monitor_id ||
        "Service check";
      name.textContent = resolvedName;
    }
    row.appendChild(name);

    const detail = document.createElement("span");
    if (isIncident) {
      detail.className = "probe-code probe-code-warn";
      detail.textContent = payload.severity
        ? String(payload.severity).toUpperCase()
        : "UPDATE";
    } else if (isHeartbeat) {
      detail.className = "probe-code probe-code-ok";
      detail.textContent = "HEARTBEAT";
    } else if (typeof payload.status_code === "number") {
      detail.className = codeClass(payload.status_code);
      const codePrefix = payload.probe_type === "smtp" ? "SMTP" : "HTTP";
      detail.textContent = `${codePrefix} ${payload.status_code}`;
    } else {
      detail.className = "probe-code probe-code-err";
      detail.textContent = "NO RESP";
    }
    row.appendChild(detail);

    const latency = document.createElement("span");
    if (!isIncident && typeof payload.latency_ms === "number") {
      latency.className = latencyClass(payload.latency_ms);
      latency.textContent = `${payload.latency_ms} ms`;
    } else {
      latency.className = "probe-latency";
      latency.textContent = "N/A";
    }
    row.appendChild(latency);

    const badge = document.createElement("span");
    badge.className = `probe-status probe-status-${tone}`;
    badge.textContent = statusLabel(rawStatus);
    row.appendChild(badge);

    return row;
  }

  function initTerminal(root) {
    if (!root || root.dataset.terminalBound === "true") return;
    root.dataset.terminalBound = "true";

    const sseUrl = root.dataset.sseUrl;
    const body = root.querySelector("[data-terminal-body]");
    const waitingRow = root.querySelector("[data-terminal-waiting]");
    const waitingText = root.querySelector("[data-waiting-text]");
    const waitingElapsed = root.querySelector("[data-waiting-elapsed]");
    const connBadge = root.querySelector("[data-terminal-conn]");
    const connLabel = root.querySelector("[data-terminal-conn-label]");
    const pauseBtn = root.querySelector("[data-terminal-pause]");
    const clearBtn = root.querySelector("[data-terminal-clear]");
    const liveBadge = document.querySelector("[data-live-badge]");

    if (!sseUrl || !body || !waitingRow) return;

    const monitors = buildMonitorDirectory();
    let paused = false;
    let queued = [];
    let lastEventAt = Date.now();
    let receivedCount = 0;

    // Convert seeded SSR timestamps to visitor's local clock for consistency.
    body.querySelectorAll("time.probe-ts[datetime]").forEach((t) => {
      const dt = t.getAttribute("datetime");
      if (dt) {
        t.textContent = formatLocalClock(dt);
      }
    });

    const isNearBottom = () =>
      body.scrollHeight - body.scrollTop - body.clientHeight < 48;

    const scrollToBottom = () => {
      body.scrollTop = body.scrollHeight;
    };

    const setConnState = (state, text) => {
      if (connBadge) connBadge.dataset.state = state;
      if (connLabel) connLabel.textContent = text;
    };

    const pulseWaiting = () => {
      waitingRow.dataset.received = "true";
      window.setTimeout(() => {
        delete waitingRow.dataset.received;
      }, 650);

      if (liveBadge) {
        liveBadge.dataset.ping = "true";
        window.setTimeout(() => {
          delete liveBadge.dataset.ping;
        }, 650);
      }
    };

    const updatePauseButton = () => {
      if (!pauseBtn) return;
      if (paused) {
        pauseBtn.textContent =
          queued.length > 0 ? `Resume (${queued.length})` : "Resume";
        pauseBtn.setAttribute("aria-pressed", "true");
      } else {
        pauseBtn.textContent = "Pause";
        pauseBtn.setAttribute("aria-pressed", "false");
      }
    };

    const appendPayload = (payload) => {
      const shouldScroll = isNearBottom();
      const line = buildEventLine(payload, monitors);
      body.appendChild(line);

      const lines = body.querySelectorAll(".probe-line");
      if (lines.length > MAX_LINES) {
        const overflow = lines.length - MAX_LINES;
        for (let i = 0; i < overflow; i += 1) {
          lines[i].remove();
        }
      }

      receivedCount += 1;
      lastEventAt = Date.now();
      if (waitingText) {
        waitingText.textContent = "Listening for next probe";
      }
      if (waitingElapsed) {
        waitingElapsed.textContent = "just now";
      }
      pulseWaiting();

      if (shouldScroll) {
        scrollToBottom();
      }
    };

    if (pauseBtn) {
      pauseBtn.addEventListener("click", () => {
        paused = !paused;
        if (!paused && queued.length > 0) {
          const toFlush = queued;
          queued = [];
          for (const item of toFlush) {
            appendPayload(item);
          }
          setConnState("connected", "Connected");
        } else if (paused) {
          setConnState("paused", "Paused");
        } else {
          setConnState("connected", "Connected");
        }
        updatePauseButton();
      });
    }

    if (clearBtn) {
      clearBtn.addEventListener("click", () => {
        body.querySelectorAll(".probe-line").forEach((el) => el.remove());
        queued = [];
        updatePauseButton();
      });
    }

    // Gently tick elapsed time since last probe so the terminal feels alive.
    let ticker = null;
    const startTicker = () => {
      if (ticker !== null) return;
      ticker = window.setInterval(() => {
        if (!waitingElapsed) return;
        const secs = Math.floor((Date.now() - lastEventAt) / 1000);
        if (receivedCount === 0) {
          waitingElapsed.textContent = `${secs}s`;
        } else if (secs < 2) {
          waitingElapsed.textContent = "just now";
        } else if (secs < 60) {
          waitingElapsed.textContent = `${secs}s ago`;
        } else {
          const mins = Math.floor(secs / 60);
          waitingElapsed.textContent = `${mins}m ago`;
        }
      }, 1000);
    };
    const stopTicker = () => {
      if (ticker !== null) {
        window.clearInterval(ticker);
        ticker = null;
      }
    };

    // Connect SSE stream cleanly.
    if (typeof window.EventSource !== "function") {
      setConnState("error", "Unsupported");
      return;
    }

    let source = null;
    const connect = () => {
      if (source && source.readyState !== EventSource.CLOSED) return;
      const current = new EventSource(sseUrl);
      source = current;

      current.addEventListener("open", () => {
        if (source !== current) return;
        if (!paused) {
          setConnState("connected", "Connected");
        }
      });

      current.addEventListener("status_update", (event) => {
        if (source !== current || !event.data) return;
        let payload;
        try {
          payload = JSON.parse(event.data);
        } catch {
          return;
        }

        if (paused) {
          queued.push(payload);
          if (queued.length > MAX_LINES) {
            queued.shift();
          }
          updatePauseButton();
          return;
        }

        appendPayload(payload);
      });

      current.addEventListener("error", () => {
        if (source !== current) return;
        if (current.readyState === EventSource.CLOSED) {
          setConnState("error", "Disconnected");
        } else if (!paused) {
          setConnState("reconnecting", "Reconnecting…");
        }
      });
    };

    startTicker();
    connect();

    window.addEventListener("pagehide", () => {
      stopTicker();
      if (source) {
        source.close();
        source = null;
      }
    });

    window.addEventListener("pageshow", (event) => {
      if (!event.persisted) return;
      startTicker();
      connect();
    });

    scrollToBottom();
  }

  function boot() {
    document.querySelectorAll("[data-probe-terminal]").forEach(initTerminal);
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", boot);
  } else {
    boot();
  }
})();
