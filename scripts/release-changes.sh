#!/usr/bin/env bash
# Run from the checked-out release commit, with build tags and history available.
set -euo pipefail

notes="docs/releases/${1:?expected package version}.md"
previous=$(git describe --tags --match 'v[0-9]*.[0-9]*.[0-9]*' --abbrev=0 HEAD 2>/dev/null || true)

if [[ -s "$notes" ]] && { [[ -z "$previous" ]] || ! git diff --quiet "$previous" HEAD -- "$notes"; }; then
  cat "$notes"
else
  printf '## 本次更新 / Changes in this build\n\n'
  if [[ -z "$previous" ]]; then
    git log -1 --format='- %s (%h)'
  elif [[ "$(git rev-parse "$previous^{commit}")" == "$(git rev-parse HEAD)" ]]; then
    printf '重新打包自同一提交。 / Rebuilt from the same commit as %s.\n' "$previous"
  else
    changes=$(git log --no-merges --reverse --format='- %s (%h)' "$previous..HEAD")
    if [[ -n "$changes" ]]; then
      printf '%s\n' "$changes"
    else
      git log -1 --format='- %s (%h)'
    fi
  fi
fi
