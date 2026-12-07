#!/usr/bin/env bash
# Decides which apps deploy.yml deploys, and at which commit.
#
# The target is the newest commit on main that passed CI. An app deploys when
# its folder changed between the commit Fly runs and the target, or when Fly
# cannot say which commit it runs. A manual run also deploys the app it names,
# or all of them. An app that already runs the target, or a newer commit, is
# left alone.
#
# Comparing with what Fly runs, rather than with what a push changed, means a
# deploy that failed or was cancelled is retried by the next run.
#
# Reads FORCE (from the manual run's "app" input), FLY_API_TOKEN_<APP> for each
# app, and GH_TOKEN to look up CI runs. Needs the full history of origin/main.
# Writes "sha" and "include" (the deploy job's matrix) to $GITHUB_OUTPUT and a
# table of decisions to $GITHUB_STEP_SUMMARY.
set -euo pipefail

# Each app's folder, its public URL, and the secret that holds its Fly deploy token.
apps=(
  "beacon https://beaconprobes.com FLY_API_TOKEN_BEACON"
  "fizzy https://slabs-fizzy.fly.dev FLY_API_TOKEN_FIZZY"
  "writebook https://slabs-writebook.fly.dev FLY_API_TOKEN_WRITEBOOK"
  "campfire https://slabs-campfire.fly.dev FLY_API_TOKEN_CAMPFIRE"
)

is_commit() {
  [[ "$1" =~ ^[0-9a-f]{40}$ ]] && git cat-file -e "$1^{commit}" 2>/dev/null
}

deploy_nothing() {
  echo "::warning::$1"
  {
    echo "sha="
    echo "include=[]"
  } >>"$GITHUB_OUTPUT"
  exit 0
}

target="$(gh run list --repo "$GITHUB_REPOSITORY" --workflow ci.yml --branch main --event push \
  --status success --limit 1 --json headSha --jq '.[0].headSha // empty')"
if [ -z "$target" ]; then
  deploy_nothing "No commit on main has passed CI yet, so nothing deploys."
elif ! is_commit "$target" || ! git merge-base --is-ancestor "$target" origin/main; then
  deploy_nothing "The newest commit that passed CI, ${target:0:7}, is not on main as fetched, so nothing deploys this run."
fi

# Prints "deploy: <reason>" or "skip: <reason>".
decide() {
  local app="$1" live="$2"
  if [ "${FORCE:-}" = "all" ] || [ "${FORCE:-}" = "$app" ]; then
    echo "deploy: requested by a manual run"
  elif ! is_commit "$live"; then
    echo "deploy: the live commit is unknown"
  elif [ "$live" = "$target" ]; then
    echo "skip: up to date"
  elif git merge-base --is-ancestor "$target" "$live"; then
    echo "skip: production runs a newer commit"
  elif git merge-base --is-ancestor "$live" "$target" && git diff --quiet "$live" "$target" -- "$app/"; then
    echo "skip: no changes in $app/"
  else
    echo "deploy: $app/ changed"
  fi
}

include="[]"
summary=$'| App | Live commit | Decision |\n| --- | --- | --- |'
for entry in "${apps[@]}"; do
  read -r app url token <<<"$entry"
  if live="$(FLY_API_TOKEN="${!token:-}" "$(dirname "$0")/fly-live-sha.sh" "slabs-$app")"; then
    decision="$(decide "$app" "$live")"
  else
    echo "::warning::Could not read which commit slabs-$app runs. The next scheduled run tries again."
    live="unknown"
    decision="skip: Fly did not answer"
  fi

  echo "slabs-$app runs ${live//$'\n'/, }: $decision"
  summary+=$'\n'"| $app | ${live//$'\n'/, } | $decision |"
  if [[ "$decision" == deploy:* ]]; then
    force="$([ "${FORCE:-}" = "all" ] || [ "${FORCE:-}" = "$app" ] && echo true || echo false)"
    include="$(jq -c --arg app "$app" --arg url "$url" --arg token "$token" --argjson force "$force" \
      '. + [{app: $app, url: $url, token: $token, force: $force}]' <<<"$include")"
  fi
done

{
  echo "### Deploy plan for \`${target:0:7}\`"
  echo
  echo "$summary"
} >>"${GITHUB_STEP_SUMMARY:-/dev/null}"
{
  echo "sha=$target"
  echo "include=$include"
} >>"$GITHUB_OUTPUT"
