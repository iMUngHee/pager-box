#!/bin/bash
# Draws the app icon and the menu bar icon from assets/icon/*.svg. Run it after changing
# either drawing. Needs Google Chrome, which renders the SVG.
set -euo pipefail
cd "$(dirname "$0")/.."

chrome=${CHROME:-/Applications/Google Chrome.app/Contents/MacOS/Google Chrome}
[ -x "$chrome" ] || { echo "Chrome not found at $chrome; set CHROME" >&2; exit 1; }
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# draw <svg> <pixels> <png>
draw() {
  { printf '<style>*{margin:0}svg{display:block;width:%spx;height:%spx}</style>' "$2" "$2"
    cat "$1"; } > "$work/page.html"
  "$chrome" --headless --disable-gpu --hide-scrollbars --user-data-dir="$work/profile" \
    --default-background-color=00000000 --window-size="$2,$2" \
    --screenshot="$3" "file://$work/page.html" 2> "$work/log" || { cat "$work/log" >&2; exit 1; }
}

# Chrome has a smallest window size, so the small ones are scaled down from this one.
draw assets/icon/app.svg 1024 "$work/app.png"
mkdir "$work/app.iconset"
for size in 16 32 128 256 512; do
  sips -z $size $size "$work/app.png" --out "$work/app.iconset/icon_${size}x$size.png" > /dev/null
  sips -z $((size * 2)) $((size * 2)) "$work/app.png" \
    --out "$work/app.iconset/icon_${size}x$size@2x.png" > /dev/null
done
iconutil --convert icns --output assets/icon/app.icns "$work/app.iconset"

draw assets/icon/menu-bar.svg 576 "$work/menu-bar.png"
sips -z 36 36 "$work/menu-bar.png" --out assets/icon/menu-bar.png > /dev/null
echo "drew assets/icon/app.icns and assets/icon/menu-bar.png"
