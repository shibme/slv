#!/usr/bin/env bash
# Finds out the GitHub repository, such as amagioss/slv: from the environment, or from the address
# that Git pushes to.
slv_resolve_repository() {
  local root="${1:?repo root required}"
  local repository="${SLV_REPOSITORY:-${GITHUB_REPOSITORY:-}}"
  if [ -n "$repository" ]; then
    printf '%s' "$repository"
    return 0
  fi
  local remote
  remote="$(git -C "$root" config --get remote.origin.url 2>/dev/null || true)"
  case "$remote" in
    git@github.com:*) remote="${remote#git@github.com:}"; remote="${remote%.git}" ;;
    https://github.com/*) remote="${remote#https://github.com/}"; remote="${remote%.git}" ;;
    ssh://git@github.com/*) remote="${remote#ssh://git@github.com/}"; remote="${remote%.git}" ;;
    *) remote="" ;;
  esac
  if [ -z "$remote" ]; then
    echo "unable to determine GitHub repository; set SLV_REPOSITORY or GITHUB_REPOSITORY" >&2
    return 1
  fi
  printf '%s' "$remote"
}
