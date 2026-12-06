#!/usr/bin/env bash
# Builds and packages the Linux x64 portable folder.
#
# Usage:
#   ./scripts/package-linux.sh                 # builds dist/Folio Flow/
#   ./scripts/package-linux.sh <release-tag>   # also creates dist/Folio-Flow-<tag>-Linux-x64.tar.gz + .sha256
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TAG="${1:-}"
STAGE="$ROOT/dist/Folio Flow"

bash "$ROOT/scripts/fetch-pdfium.sh" linux

(
    cd "$ROOT"
    cargo build --release --locked
)

rm -rf "$STAGE"
mkdir -p "$STAGE"
cp "$ROOT/target/release/folio" "$STAGE/folio"
chmod +x "$STAGE/folio"
cp "$ROOT/vendor/pdfium/x86_64-unknown-linux-gnu/libpdfium.so" "$STAGE/libpdfium.so"
cp "$ROOT/LICENSE" "$STAGE/LICENSE.txt"
cp "$ROOT/assets/icons/LICENSE" "$STAGE/LICENSE.lucide"
cp "$ROOT/vendor/pdfium/x86_64-unknown-linux-gnu/LICENSE.pdfium" "$STAGE/LICENSE.pdfium"
cp "$ROOT/docs/USAGE.zh-CN.md" "$STAGE/USAGE.zh-CN.md"

if [[ -n "$TAG" ]]; then
    ARCHIVE="$ROOT/dist/Folio-Flow-${TAG}-Linux-x64.tar.gz"
    CHECKSUM="${ARCHIVE}.sha256"
    rm -f "$ARCHIVE" "$CHECKSUM"
    tar -C "$ROOT/dist" -czf "$ARCHIVE" "Folio Flow"
    (
        cd "$ROOT/dist"
        sha256sum "$(basename "$ARCHIVE")" > "$(basename "$CHECKSUM")"
    )
    ls -lh "$ARCHIVE" "$CHECKSUM"
fi
