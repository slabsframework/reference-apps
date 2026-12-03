#!/bin/sh
set -eu

DATA_DIR="/data"
STORAGE_DIR="${SLABS_STORAGE_DIR:-/data/storage}"

# Fly.io, Railway, and Docker volumes often mount /data as root:root (0755).
# Fix ownership once at boot and immediately drop privileges to `slabs` (10001:10001).
if [ "$(id -u)" = "0" ]; then
  mkdir -p "$DATA_DIR" "$STORAGE_DIR"
  chown -R 10001:10001 "$DATA_DIR" "$STORAGE_DIR"
  exec setpriv --reuid=10001 --regid=10001 --clear-groups "$0" "$@"
fi

mkdir -p "$DATA_DIR" "$STORAGE_DIR"

# Honor platform-injected PORT (Render, Railway, etc.) unless SLABS_BIND is explicit.
export SLABS_BIND="${SLABS_BIND:-0.0.0.0:${PORT:-3000}}"

# Propagate PaaS commit SHA into Slabs structured logs and incident reports.
if [ -z "${SLABS_GIT_SHA:-}" ]; then
  if [ -n "${RENDER_GIT_COMMIT:-}" ]; then
    export SLABS_GIT_SHA="$RENDER_GIT_COMMIT"
  elif [ -n "${RAILWAY_GIT_COMMIT_SHA:-}" ]; then
    export SLABS_GIT_SHA="$RAILWAY_GIT_COMMIT_SHA"
  elif [ -n "${FLY_IMAGE_REF:-}" ]; then
    export SLABS_GIT_SHA="$FLY_IMAGE_REF"
  fi
fi

if [ -n "${LITESTREAM_BUCKET:-}" ]; then
  litestream restore -if-db-not-exists -if-replica-exists -config /etc/litestream.yml "/data/writebook.db"
  exec litestream replicate -config /etc/litestream.yml -exec "/usr/local/bin/writebook"
fi

exec /usr/local/bin/writebook
