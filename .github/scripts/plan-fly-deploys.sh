#!/usr/bin/env bash
# Decides which apps deploy.yml deploys, and at which commit.
#
# A push deploys every app whose folder it changed. A manual run deploys the
# app it names, or all of them.
#
# Reads FORCE (from the manual run's "app" input) and BEFORE (the commit main
# pointed to before the push). Writes "sha" and "include" (the deploy job's
# matrix) to $GITHUB_OUTPUT.
set -euo pipefail

# Each app's folder, its public URL, and the secret that holds its Fly deploy token.
apps=(
  "beacon https://beaconprobes.com FLY_API_TOKEN_BEACON"
  "fizzy https://slabs-fizzy.fly.dev FLY_API_TOKEN_FIZZY"
  "writebook https://slabs-writebook.fly.dev FLY_API_TOKEN_WRITEBOOK"
  "campfire https://slabs-campfire.fly.dev FLY_API_TOKEN_CAMPFIRE"
)

target="$(git rev-parse HEAD)"

changed=""
if [ "$GITHUB_EVENT_NAME" = "push" ]; then
  if [ -z "${BEFORE:-}" ] || [ "$BEFORE" = "0000000000000000000000000000000000000000" ]; then
    changed="$(git diff --name-only HEAD~1 HEAD || true)"
  else
    changed="$(git diff --name-only "$BEFORE" "$target" || true)"
  fi
fi

include="[]"
for entry in "${apps[@]}"; do
  read -r app url token <<<"$entry"
  if [ "${FORCE:-}" = "all" ] || [ "${FORCE:-}" = "$app" ] || grep -q "^$app/" <<<"$changed"; then
    include="$(jq -c --arg app "$app" --arg url "$url" --arg token "$token" \
      '. + [{app: $app, url: $url, token: $token}]' <<<"$include")"
  fi
done

echo "Deploying $(jq -r 'map(.app) | if length == 0 then "nothing" else join(", ") end' <<<"$include") at $target"
{
  echo "sha=$target"
  echo "include=$include"
} >>"$GITHUB_OUTPUT"
