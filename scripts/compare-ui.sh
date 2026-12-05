#!/usr/bin/env bash
# Side-by-side comparison of the browser *UI* (tab strip, toolbar, omnibox
# and viewport) between a real Google Chrome window and Chrominos.
#
#   scripts/compare-ui.sh [PAGE] [WIDTH] [HEIGHT]
#
# 1. Opens PAGE in a fresh, isolated Chrome profile (so the user's own
#    profile, extensions and sign-in never appear in the capture), sizes
#    the window to WIDTH×HEIGHT points and captures it with `screencapture`.
# 2. Renders the same window offscreen with `chrominos screenshot-ui`.
# 3. Runs `chrominos-compare diff` to produce target/compare/index.html.
#
# macOS only. Requires Screen Recording permission for the terminal.
# Chrome draws at the display's backing scale (2× on Retina); Chrominos is
# rendered at the same scale so the images align pixel-for-pixel.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PAGE="${1:-$ROOT/tests/pages/020-document.html}"
WIDTH="${2:-1000}"
HEIGHT="${3:-700}"
OUT="$ROOT/target/compare/ui"
CHROME="${CHROME_PATH:-/Applications/Google Chrome.app/Contents/MacOS/Google Chrome}"
mkdir -p "$OUT"

case "$PAGE" in
  *://*) URL="$PAGE" ;;
  *)     URL="file://$(cd "$(dirname "$PAGE")" && pwd)/$(basename "$PAGE")" ;;
esac

PROFILE="$(mktemp -d)"
trap 'kill "${CHROME_PID:-0}" 2>/dev/null && wait "$CHROME_PID" 2>/dev/null; rm -rf "$PROFILE" 2>/dev/null || true' EXIT

"$CHROME" --user-data-dir="$PROFILE" --no-first-run --no-default-browser-check \
  --disable-features=ChromeWhatsNewUI --window-position=0,40 \
  --window-size="$WIDTH,$HEIGHT" --new-window "$URL" >/dev/null 2>&1 &
CHROME_PID=$!
# Wait for the window, then capture it. The window id is the largest
# on-screen, normal-layer window owned by this Chrome process; retry while
# Chrome is still starting up.
find_window() {
  swift - "$CHROME_PID" 2>/dev/null <<'SWIFT'
import CoreGraphics
let pid = Int(CommandLine.arguments[1])!
let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as! [[String: Any]]
var best: (Int, Double) = (0, 0)
for w in list where (w[kCGWindowOwnerPID as String] as? Int) == pid && (w[kCGWindowLayer as String] as? Int) == 0 {
    let b = w[kCGWindowBounds as String] as! [String: Double]
    let area = b["Width"]! * b["Height"]!
    if area > best.1 { best = (w[kCGWindowNumber as String] as! Int, area) }
}
if best.0 != 0 { print(best.0) }
SWIFT
}
sleep 3
for _ in $(seq 1 20); do
  WID="$(find_window || true)"
  if [ -n "$WID" ] && screencapture -o -x -l "$WID" "$OUT/chrome.png" 2>/dev/null; then break; fi
  WID=""
  sleep 1
done
if [ -z "$WID" ]; then echo "could not capture the Chrome window: is the screen locked, or is Screen Recording permission missing for this terminal?" >&2; exit 1; fi
sleep 1  # let the page finish painting, then capture again
screencapture -o -x -l "$WID" "$OUT/chrome.png"

# Backing scale factor = captured pixel width / requested point width.
PX_W="$(sips -g pixelWidth "$OUT/chrome.png" | awk '/pixelWidth/ {print $2}')"
SCALE="$(python3 -c "print(round($PX_W / $WIDTH, 2))")"

cd "$ROOT"
cargo build -q --release -p chrominos-shell -p chrominos-compare
./target/release/chrominos screenshot-ui "$URL" -o "$OUT/chrominos.png" \
  --width "$WIDTH" --height "$HEIGHT" --scale "$SCALE"
./target/release/chrominos-compare --out "$OUT" diff "$OUT/chrome.png" "$OUT/chrominos.png"
echo "report: $OUT/index.html"
