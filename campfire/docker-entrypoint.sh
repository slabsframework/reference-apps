#!/bin/sh
set -eu

if [ -n "${LITESTREAM_BUCKET:-}" ]; then
  litestream restore -if-db-not-exists -if-replica-exists -config /etc/litestream.yml "/data/campfire.db"
  exec litestream replicate -config /etc/litestream.yml -exec "/usr/local/bin/campfire"
fi

exec /usr/local/bin/campfire
