#!/usr/bin/env bash
# Splits one reference app directory into its standalone mirror repository.
#
# Usage:
#   .github/scripts/sync-mirror.sh <app> <target-sha> [owner/repo]
#
# Environment:
#   MIRROR_TOKEN       Token with contents:write on the target mirror repository.
#                      Optional when DRY_RUN=true or MIRROR_REMOTE is a local path.
#   DRY_RUN            Set to "true" to compute and compare without pushing.
#   MIRROR_REMOTE      Override the remote URL (used for local testing).
#   GITHUB_REPOSITORY_OWNER  Default org/owner when [owner/repo] is omitted.
set -euo pipefail

if [ "$#" -lt 2 ] || [ "$#" -gt 3 ]; then
  echo "Usage: $0 <app> <target-sha> [owner/repo]" >&2
  exit 2
fi

app="$1"
target_sha="$2"
owner="${GITHUB_REPOSITORY_OWNER:-slabsframework}"
target_repo="${3:-${owner}/${app}}"
remote_url="${MIRROR_REMOTE:-https://github.com/${target_repo}.git}"
dry_run="${DRY_RUN:-false}"

if ! git cat-file -e "${target_sha}^{commit}" 2>/dev/null; then
  echo "::error::Target commit ${target_sha} was not found in this checkout."
  exit 1
fi

if git rev-parse --verify --quiet origin/main >/dev/null && ! git merge-base --is-ancestor "$target_sha" origin/main; then
  echo "::error::Target commit ${target_sha} is not an ancestor of origin/main."
  exit 1
fi

if ! git cat-file -e "${target_sha}:${app}" 2>/dev/null; then
  echo "::error::Directory ${app}/ does not exist at commit ${target_sha}."
  exit 1
fi

is_https_github=false
if [[ "$remote_url" == https://github.com/* ]]; then
  is_https_github=true
fi

if [ "$is_https_github" = true ] && [ "$dry_run" != "true" ] && [ -z "${MIRROR_TOKEN:-}" ]; then
  echo "::error::MIRROR_TOKEN secret is not set. Create a fine-grained PAT or GitHub App token with contents:write on ${target_repo}."
  exit 1
fi

git_remote() {
  if [ "$is_https_github" = true ] && [ -n "${MIRROR_TOKEN:-}" ]; then
    local auth_b64
    auth_b64="$(printf 'x-access-token:%s' "$MIRROR_TOKEN" | base64 | tr -d '\n')"
    GIT_TERMINAL_PROMPT=0 \
    GIT_CONFIG_COUNT=1 \
    GIT_CONFIG_KEY_0="http.https://github.com/.extraheader" \
    GIT_CONFIG_VALUE_0="AUTHORIZATION: basic ${auth_b64}" \
      git "$@"
  else
    GIT_TERMINAL_PROMPT=0 git "$@"
  fi
}

summarize() {
  local status="$1"
  echo "${target_repo}: ${status}"
  if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    echo "- **${target_repo}**: ${status}" >>"$GITHUB_STEP_SUMMARY"
  fi
}

echo "Splitting ${app}/ at ${target_sha:0:7}..."
split_sha="$(git subtree split --quiet --prefix="$app" "$target_sha")"
echo "Computed split commit ${split_sha}"

if ! ls_output="$(git_remote ls-remote "$remote_url" refs/heads/main)"; then
  echo "::error::Could not query ${remote_url}. Verify that ${target_repo} exists and MIRROR_TOKEN has access."
  exit 1
fi

remote_sha="$(awk '{print $1}' <<<"$ls_output")"

if [ -n "$remote_sha" ] && [ "$remote_sha" = "$split_sha" ]; then
  summarize "already up to date at \`${split_sha:0:7}\`"
  exit 0
fi

if [ -n "$remote_sha" ]; then
  git_remote fetch --no-tags --quiet "$remote_url" refs/heads/main
  if ! git merge-base --is-ancestor FETCH_HEAD "$split_sha"; then
    # An older CI run can finish after a newer commit on main was already mirrored.
    # Only skip when the mirror's HEAD actually comes from origin/main's split history.
    main_sha="$(git rev-parse --verify --quiet origin/main || true)"
    if [ -n "$main_sha" ] && [ "$target_sha" != "$main_sha" ] && git merge-base --is-ancestor "$split_sha" FETCH_HEAD; then
      main_split_sha="$(git subtree split --quiet --prefix="$app" "$main_sha")"
      if git merge-base --is-ancestor FETCH_HEAD "$main_split_sha"; then
        summarize "skipped (mirror \`${remote_sha:0:7}\` is already at a newer commit from main)"
        exit 0
      fi
    fi
    echo "::error::Mirror ${target_repo} main (${remote_sha:0:7}) diverged from split (${split_sha:0:7}). Refusing to force-push."
    exit 1
  fi
fi

remote_short="${remote_sha:+${remote_sha:0:7}}"

if [ "$dry_run" = "true" ]; then
  summarize "dry run (would update \`${remote_short:-empty}\` to \`${split_sha:0:7}\`)"
  exit 0
fi

git_remote push "$remote_url" "${split_sha}:refs/heads/main"
summarize "updated \`${remote_short:-empty}\` -> \`${split_sha:0:7}\`"
