#!/usr/bin/env bash
# Decides whether one app needs a deploy. Prints "deploy: <reason>" or
# "skip: <reason>".
#
# An app deploys when its folder changed between the commit Fly runs and the
# target, when Fly cannot say which commit it runs, or when a manual run asks
# for it. It is left alone when it already runs the target, a newer commit, or
# an older commit with the same folder.
#
# Run from the repository root with the full history of main. Both the plan
# step and the deploy job's last check use this, so they never disagree.
#
# Usage: fly-deploy-decision.sh <app> <live commit> <target commit> <force: true|false>
set -euo pipefail

app="$1" live="$2" target="$3" force="$4"

is_commit() {
  [[ "$1" =~ ^[0-9a-f]{40}$ ]] && git cat-file -e "$1^{commit}" 2>/dev/null
}

if [ "$force" = "true" ]; then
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
