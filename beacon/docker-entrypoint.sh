#!/bin/sh
set -eu

DATA_DIR="/data"
STORAGE_DIR="${SLABS_STORAGE_DIR:-/data/storage}"

# Fresh persistent volumes on Fly.io, Railway, and Docker hosts mount as root:root.
# Fix ownership once at boot and immediately drop privileges to `slabs` (10001:10001).
if [ "$(id -u)" = "0" ]; then
  mkdir -p "$DATA_DIR" "$STORAGE_DIR"
  chown -R 10001:10001 "$DATA_DIR" "$STORAGE_DIR"
  exec setpriv --reuid=10001 --regid=10001 --clear-groups "$0" "$@"
fi

mkdir -p "$DATA_DIR" "$STORAGE_DIR"
export SLABS_BIND="${SLABS_BIND:-0.0.0.0:${PORT:-3000}}"

if [ -n "${LITESTREAM_BUCKET:-}" ]; then
  litestream restore -if-db-not-exists -if-replica-exists -config /etc/litestream.yml "/data/beacon.db"
  exec litestream replicate -config /etc/litestream.yml -exec "/usr/local/bin/beacon"
fi

exec /usr/local/bin/beacon
