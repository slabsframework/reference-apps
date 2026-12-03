#!/bin/sh
set -eu

if [ -n "${LITESTREAM_BUCKET:-}" ]; then
  litestream restore -if-db-not-exists -if-replica-exists -config /etc/litestream.yml "/data/writebook.db"
  exec litestream replicate -config /etc/litestream.yml -exec "/usr/local/bin/writebook"
fi

exec /usr/local/bin/writebook
