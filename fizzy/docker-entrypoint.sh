#!/bin/sh
set -eu

if [ -n "${LITESTREAM_BUCKET:-}" ]; then
  litestream restore -if-db-not-exists -if-replica-exists -config /etc/litestream.yml "/data/fizzy.db"
  exec litestream replicate -config /etc/litestream.yml -exec "/usr/local/bin/fizzy"
fi

exec /usr/local/bin/fizzy
