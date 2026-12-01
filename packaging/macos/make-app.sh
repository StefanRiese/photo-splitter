#!/usr/bin/env bash
# Builds "Photo Splitter.app" (with icon) from the release GUI binary. Run on macOS.
# Usage: packaging/macos/make-app.sh [target-triple]
set -euo pipefail
cd "$(dirname "$0")/../.."

TARGET="${1:-}"
if [ -n "$TARGET" ]; then
  cargo build --release --bin photo-splitter-gui --target "$TARGET"
  BIN="target/$TARGET/release/photo-splitter-gui"
else
  cargo build --release --bin photo-splitter-gui
  BIN="target/release/photo-splitter-gui"
fi

VERSION=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)"/\1/')
APP="target/Photo Splitter.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/photo-splitter-gui"
cp assets/icon.icns "$APP/Contents/Resources/icon.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Photo Splitter</string>
  <key>CFBundleDisplayName</key><string>Photo Splitter</string>
  <key>CFBundleIdentifier</key><string>io.github.stefanriese.photo-splitter</string>
  <key>CFBundleExecutable</key><string>photo-splitter-gui</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>CFBundleDocumentTypes</key>
  <array><dict>
    <key>CFBundleTypeName</key><string>Image</string>
    <key>CFBundleTypeRole</key><string>Viewer</string>
    <key>LSItemContentTypes</key>
    <array><string>public.image</string></array>
  </dict></array>
</dict>
</plist>
PLIST

# Ad-hoc sign so the bundle launches on Apple Silicon (replace with a real identity to distribute).
codesign --force --deep --sign - "$APP" 2>/dev/null || true
echo "Created $APP"
