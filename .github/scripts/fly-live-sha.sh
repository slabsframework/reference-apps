#!/usr/bin/env bash
# Prints the git commit that each machine of a Fly app runs, one per line,
# or "unknown" for a machine whose image does not say.
#
# Images built by deploy.yml are tagged with their commit. Images that flyctl
# built in GitHub Actions carry it in the GH_SHA label instead.
#
# Usage: FLY_API_TOKEN=... fly-live-sha.sh <fly-app>
set -euo pipefail

flyctl image show --app "$1" --json | jq -r '
  .[]
  | (.Labels | if type == "string" then (fromjson? // {}) elif type == "object" then . else {} end) as $labels
  | if ((.Tag // "") | test("^[0-9a-f]{40}$")) then .Tag
    else ($labels.GH_SHA // "unknown")
    end
' | sort -u
