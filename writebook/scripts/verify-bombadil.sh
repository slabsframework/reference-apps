#!/usr/bin/env bash
# Run Bombadil UI property-based testing against an isolated ephemeral Writebook instance.
#
# Usage:
#   ./scripts/verify-bombadil.sh
#   BOMBADIL_TIME_LIMIT=45s ./scripts/verify-bombadil.sh
#   BOMBADIL_TRACE=/tmp/writebook.trace ./scripts/verify-bombadil.sh

set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SPEC_FILE="${BOMBADIL_SPEC:-$ROOT_DIR/tests/bombadil/writebook.ts}"
TIME_LIMIT="${BOMBADIL_TIME_LIMIT:-25s}"

# Locate standalone bombadil binary (zero Node.js runtime required).
if command -v bombadil >/dev/null 2>&1; then
  BOMBADIL_BIN="$(command -v bombadil)"
elif [[ -x "$HOME/.local/bin/bombadil" ]]; then
  BOMBADIL_BIN="$HOME/.local/bin/bombadil"
else
  echo "error: bombadil binary not found on PATH or at \$HOME/.local/bin/bombadil" >&2
  echo "install (macOS arm64):" >&2
  echo "  mkdir -p ~/.local/bin && curl -fsSL -o ~/.local/bin/bombadil https://github.com/antithesishq/bombadil/releases/download/v0.8.1/bombadil-aarch64-darwin && chmod +x ~/.local/bin/bombadil" >&2
  exit 1
fi

# Locate slabs CLI for `slabs dev --ephemeral` (falls back to cargo run with an isolated SQLite DB).
SLABS_CMD=""
if [[ -n "${SLABS_BIN:-}" && -x "$SLABS_BIN" ]]; then
  SLABS_CMD="$SLABS_BIN"
elif command -v slabs >/dev/null 2>&1; then
  SLABS_CMD="$(command -v slabs)"
elif [[ -x "$ROOT_DIR/../slabs/target/debug/slabs" ]]; then
  SLABS_CMD="$ROOT_DIR/../slabs/target/debug/slabs"
elif [[ -x "$ROOT_DIR/../slabs/target/release/slabs" ]]; then
  SLABS_CMD="$ROOT_DIR/../slabs/target/release/slabs"
fi

if [[ ! -f "$SPEC_FILE" ]]; then
  echo "error: Bombadil specification not found at $SPEC_FILE" >&2
  exit 1
fi

# Pick a free local loopback port.
PORT="$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1]); s.close()')"
ORIGIN="http://127.0.0.1:${PORT}"

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/writebook-bombadil.XXXXXX")"
SERVER_LOG="$TMP_DIR/writebook-server.log"
KEEP_TRACE=0
if [[ -n "${BOMBADIL_TRACE:-}" ]]; then
  TRACE_PATH="$BOMBADIL_TRACE"
  KEEP_TRACE=1
else
  TRACE_PATH="$TMP_DIR/writebook.trace"
fi

SERVER_PID=""
cleanup() {
  if [[ -n "$SERVER_PID" ]]; then
    kill -TERM -- "-$SERVER_PID" 2>/dev/null || kill -TERM "$SERVER_PID" 2>/dev/null || true
    for _ in $(seq 1 20); do
      if ! kill -0 "$SERVER_PID" 2>/dev/null; then
        break
      fi
      sleep 0.1
    done
    kill -KILL -- "-$SERVER_PID" 2>/dev/null || kill -KILL "$SERVER_PID" 2>/dev/null || true
    wait "$SERVER_PID" 2>/dev/null || true
  fi
  if [[ "$KEEP_TRACE" -eq 0 ]]; then
    rm -rf "$TMP_DIR"
  else
    rm -f "$SERVER_LOG"
  fi
}
trap cleanup EXIT INT TERM

# Chrome's first launch on a fresh CI runner can take longer than the whole
# Bombadil time limit, which then ends after 0 states. Launch it once while the
# app boots so that cold start happens off the clock and adds no wall time.
WARMUP_PID=""
CHROME_BIN="${CHROME_BIN:-$(command -v google-chrome || command -v google-chrome-stable || command -v chromium || command -v chromium-browser || true)}"
if [[ -n "$CHROME_BIN" ]]; then
  "$CHROME_BIN" --headless=new --disable-gpu --no-first-run --no-default-browser-check \
    --user-data-dir="$TMP_DIR/chrome-warmup" --dump-dom about:blank >/dev/null 2>&1 &
  WARMUP_PID=$!
fi

echo "[bombadil] starting ephemeral Writebook (DEMO_MODE=true) on ${ORIGIN}..."
if [[ -n "$SLABS_CMD" ]]; then
  (
    cd "$ROOT_DIR"
    export DEMO_MODE=true
    if command -v setsid >/dev/null 2>&1; then
      exec setsid "$SLABS_CMD" dev --ephemeral --bind "127.0.0.1:${PORT}"
    else
      exec python3 -c 'import os, sys; os.setsid(); os.execvp(sys.argv[1], sys.argv[1:])' \
        "$SLABS_CMD" dev --ephemeral --bind "127.0.0.1:${PORT}"
    fi
  ) >"$SERVER_LOG" 2>&1 &
  SERVER_PID=$!
else
  if command -v tailwindcss >/dev/null 2>&1; then
    mkdir -p "$ROOT_DIR/assets/styles"
    tailwindcss -i "$ROOT_DIR/assets/input.css" -o "$ROOT_DIR/assets/styles/app.css" --minify >/dev/null 2>&1 || true
  fi
  mkdir -p "$TMP_DIR/storage"
  (
    cd "$ROOT_DIR"
    export DEMO_MODE=true
    export SLABS_ENV=development
    export SLABS_BIND="127.0.0.1:${PORT}"
    export DATABASE_URL="sqlite://${TMP_DIR}/writebook.db?mode=rwc"
    export SLABS_STORAGE_DIR="${TMP_DIR}/storage"
    if command -v setsid >/dev/null 2>&1; then
      exec setsid cargo run --quiet
    else
      exec python3 -c 'import os, sys; os.setsid(); os.execvp(sys.argv[1], sys.argv[1:])' \
        cargo run --quiet
    fi
  ) >"$SERVER_LOG" 2>&1 &
  SERVER_PID=$!
fi

# Wait for /health/ready (up to 90s to allow first-time compile if needed).
READY=0
for _ in $(seq 1 360); do
  if curl -fsS "${ORIGIN}/health/ready" >/dev/null 2>&1; then
    READY=1
    break
  fi
  if ! kill -0 "$SERVER_PID" 2>/dev/null; then
    echo "error: ephemeral Writebook exited before becoming ready" >&2
    cat "$SERVER_LOG" >&2
    exit 1
  fi
  sleep 0.25
done

if [[ "$READY" -ne 1 ]]; then
  echo "error: timed out waiting for ${ORIGIN}/health/ready" >&2
  cat "$SERVER_LOG" >&2
  exit 1
fi

if [[ -n "$WARMUP_PID" ]]; then
  WARMUP_START=$SECONDS
  # Bounded, so a hung warm-up cannot stall CI; Bombadil launches its own Chrome either way.
  for _ in $(seq 1 120); do
    kill -0 "$WARMUP_PID" 2>/dev/null || break
    sleep 0.25
  done
  kill "$WARMUP_PID" 2>/dev/null || true
  wait "$WARMUP_PID" 2>/dev/null || true
  echo "[bombadil] Chrome warm-up finished ($((SECONDS - WARMUP_START))s spent waiting after app boot)"
fi

echo "[bombadil] running $("$BOMBADIL_BIN" --version) against ${ORIGIN} (time-limit=${TIME_LIMIT}, spec=${SPEC_FILE#$ROOT_DIR/})"
set +e
"$BOMBADIL_BIN" browser test \
  --headless \
  --exit-on-violation \
  --time-limit "$TIME_LIMIT" \
  --output-path "$TRACE_PATH" \
  --output-path-overwrite \
  "$ORIGIN" \
  "$SPEC_FILE"
STATUS=$?
set -e

# Bombadil 0.8.1 also exits zero when the deadline interrupts a pending driver
# action. Check the structured trace just as Slabs does, including in CLI-less CI.
if [[ "$STATUS" -eq 0 ]]; then
  if [[ ! -f "$TRACE_PATH" ]]; then
    echo "[bombadil] INCOMPLETE — no trace was written" >&2
    exit 1
  fi
  if ! "$BOMBADIL_BIN" trace --json "$TRACE_PATH" | python3 -c '
import json, sys

states = 0
for line in sys.stdin:
    try:
        record = json.loads(line)
    except ValueError:
        sys.exit("Invalid Bombadil trace JSON")
    if isinstance(record, dict) and "error" in record:
        error = record["error"]
        kind = error.get("kind") if isinstance(error, dict) else "unknown"
        reason = "deadline reached while waiting for browser driver" if kind == "time_limit" else kind
        sys.exit(f"Unfinished step after {states} states ({reason})")
    if not isinstance(record, dict) or type(record.get("index")) is not int or record["index"] < 0:
        sys.exit("Unknown Bombadil trace record")
    states += 1
if not states:
    sys.exit("No browser states verified")
print(f"[bombadil] explored {states} browser states")
'; then
    echo "[bombadil] INCOMPLETE — browser trace verification failed" >&2
    STATUS=1
  fi
fi

if [[ "$STATUS" -ne 0 ]]; then
  echo "[bombadil] FAILED (exit=${STATUS})" >&2
  if [[ -f "$TRACE_PATH" ]]; then
    KEEP_TRACE=1
    echo "[bombadil] Trace preserved at ${TRACE_PATH}" >&2
    echo "  $BOMBADIL_BIN trace ${TRACE_PATH}" >&2
    echo "  $BOMBADIL_BIN browser inspect ${TRACE_PATH}" >&2
  fi
  exit "$STATUS"
fi

echo "[bombadil] PASS — zero property violations."
