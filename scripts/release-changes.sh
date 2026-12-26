#!/usr/bin/env bash
# The bundled, local changelog is also the sole source of GitHub release notes.
set -euo pipefail
version="${1:?expected package version}"
if [[ ! "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "Invalid version: $version" >&2
  exit 1
fi
awk -v target="$version" '
  /^## / { active=($0 == "## " target); if(active) found++; next }
  active { print; if ($0 ~ /[^[:space:]]/ && $0 !~ /^#/) body=1 }
  END {
    if (found != 1 || !body) {
      print "CHANGELOG.md must contain one non-empty ## " target " section." > "/dev/stderr"
      exit 1
    }
  }
' CHANGELOG.md
