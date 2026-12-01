#!/usr/bin/env bash
# Builds and packages the macOS Universal (x86_64 + arm64) Folio Flow.app bundle.
#
# Usage:
#   ./scripts/package-macos.sh                 # builds dist/Folio Flow.app
#   ./scripts/package-macos.sh <release-tag>   # also creates dist/Folio-Flow-<tag>-macOS-Universal.zip + .sha256
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -n 1)"
TAG="${1:-}"
APP="$ROOT/dist/Folio Flow.app"

if [[ -z "$VERSION" ]]; then
    echo "error: could not determine package version from Cargo.toml" >&2
    exit 1
fi

bash "$ROOT/scripts/fetch-pdfium.sh" macos

(
    cd "$ROOT"
    cargo build --release --locked --target x86_64-apple-darwin
    cargo build --release --locked --target aarch64-apple-darwin
)

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

lipo -create \
    "$ROOT/target/x86_64-apple-darwin/release/folio" \
    "$ROOT/target/aarch64-apple-darwin/release/folio" \
    -output "$APP/Contents/MacOS/Folio Flow"
chmod +x "$APP/Contents/MacOS/Folio Flow"

lipo -create \
    "$ROOT/vendor/pdfium/x86_64-apple-darwin/libpdfium.dylib" \
    "$ROOT/vendor/pdfium/aarch64-apple-darwin/libpdfium.dylib" \
    -output "$APP/Contents/MacOS/libpdfium.dylib"
install_name_tool -id "@executable_path/libpdfium.dylib" "$APP/Contents/MacOS/libpdfium.dylib"

cp "$ROOT/assets/icon/Assets.car" "$APP/Contents/Resources/Assets.car"
cp "$ROOT/assets/icon/AppIcon.icns" "$APP/Contents/Resources/AppIcon.icns"
cp "$ROOT/assets/icon/PdfDocIcon.icns" "$APP/Contents/Resources/PdfDocIcon.icns"

cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>zh_CN</string>
    <key>CFBundleDisplayName</key>
    <string>Folio Flow</string>
    <key>CFBundleDocumentTypes</key>
    <array>
        <dict>
            <key>CFBundleTypeExtensions</key>
            <array>
                <string>pdf</string>
            </array>
            <key>CFBundleTypeIconFile</key>
            <string>PdfDocIcon</string>
            <key>CFBundleTypeIconSystemGenerated</key>
            <integer>0</integer>
            <key>CFBundleTypeName</key>
            <string>PDF document</string>
            <key>CFBundleTypeRole</key>
            <string>Editor</string>
            <key>LSHandlerRank</key>
            <string>Default</string>
            <key>LSItemContentTypes</key>
            <array>
                <string>com.adobe.pdf</string>
            </array>
        </dict>
        <dict>
            <key>CFBundleTypeName</key><string>Image</string>
            <key>CFBundleTypeRole</key><string>Viewer</string>
            <key>LSHandlerRank</key><string>Alternate</string>
            <key>CFBundleTypeExtensions</key><array><string>png</string><string>jpg</string><string>jpeg</string><string>bmp</string><string>gif</string><string>tif</string><string>tiff</string><string>webp</string></array>
            <key>LSItemContentTypes</key><array><string>public.jpeg</string><string>public.png</string><string>public.tiff</string><string>org.webmproject.webp</string><string>com.compuserve.gif</string><string>com.microsoft.bmp</string></array>
        </dict>
    </array>
    <key>CFBundleExecutable</key>
    <string>Folio Flow</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundleIconName</key>
    <string>AppIcon</string>
    <key>CFBundleIdentifier</key>
    <string>com.kelsoz.folio-flow</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>Folio Flow</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>${VERSION}</string>
    <key>CFBundleVersion</key>
    <string>${VERSION}</string>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.productivity</string>
    <key>LSMinimumSystemVersion</key>
    <string>13.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSPrincipalClass</key>
    <string>NSApplication</string>
    <key>UTImportedTypeDeclarations</key>
    <array>
        <dict>
            <key>UTTypeConformsTo</key>
            <array>
                <string>public.data</string>
                <string>public.composite-content</string>
            </array>
            <key>UTTypeDescription</key>
            <string>PDF document</string>
            <key>UTTypeIconFile</key>
            <string>PdfDocIcon</string>
            <key>UTTypeIdentifier</key>
            <string>com.adobe.pdf</string>
            <key>UTTypeTagSpecification</key>
            <dict>
                <key>public.filename-extension</key>
                <array>
                    <string>pdf</string>
                </array>
                <key>public.mime-type</key>
                <array>
                    <string>application/pdf</string>
                </array>
            </dict>
        </dict>
    </array>
</dict>
</plist>
EOF

plutil -lint "$APP/Contents/Info.plist"

codesign --force --deep --sign - "$APP"
codesign --verify --deep --strict "$APP"

lipo -info "$APP/Contents/MacOS/Folio Flow"
lipo -info "$APP/Contents/MacOS/libpdfium.dylib"

# Smoke-test the assembled Universal binary against the sample PDF fixture.
SMOKE_DIR="$ROOT/target/checks"
mkdir -p "$SMOKE_DIR"
SMOKE_MD="$SMOKE_DIR/macos-export.md"
rm -f "$SMOKE_MD"
"$APP/Contents/MacOS/Folio Flow" --export-markdown "$ROOT/tests/fixtures/sample.pdf" "$SMOKE_MD"
grep -q "Introduction" "$SMOKE_MD"
grep -q "Results" "$SMOKE_MD"
echo "Smoke export check passed: $SMOKE_MD"

if [[ -n "$TAG" ]]; then
    ARCHIVE="$ROOT/dist/Folio-Flow-${TAG}-macOS-Universal.zip"
    CHECKSUM="${ARCHIVE}.sha256"
    rm -f "$ARCHIVE" "$CHECKSUM"
    ditto -c -k --sequesterRsrc --keepParent "$APP" "$ARCHIVE"
    (
        cd "$ROOT/dist"
        shasum -a 256 "$(basename "$ARCHIVE")" > "$(basename "$CHECKSUM")"
    )
    ls -lh "$ARCHIVE" "$CHECKSUM"
fi
