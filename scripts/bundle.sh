#!/bin/bash
# Builds dist/pager-box.app, signed ad hoc. Needs the Command Line Tools, not Xcode.
set -euo pipefail
cd "$(dirname "$0")/.."

app=dist/pager-box.app
min_macos=13.0
version=$(cargo metadata --no-deps --format-version 1 |
  sed -n 's/.*"name":"pager-box","version":"\([^"]*\)".*/\1/p')
[ -n "$version" ] || { echo "cannot read the version from Cargo.toml" >&2; exit 1; }

cargo build --release --locked
target=$(cargo metadata --no-deps --format-version 1 |
  sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp assets/icon/app.icns "$app/Contents/Resources/app.icns"
cp "$target/release/pager-box" "$app/Contents/MacOS/pager-box"
swiftc -O -target "$(uname -m)-apple-macos$min_macos" helper/sign.swift -o "$app/Contents/MacOS/pager-box-sign"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>io.github.imunghee.pager-box</string>
  <key>CFBundleName</key><string>pager-box</string>
  <key>CFBundleExecutable</key><string>pager-box</string>
  <key>CFBundleIconFile</key><string>app</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>$min_macos</string>
  <key>LSUIElement</key><true/>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST

codesign --force --sign - "$app/Contents/MacOS/pager-box-sign"
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
echo "built $app ($version)"
