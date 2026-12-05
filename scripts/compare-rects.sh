#!/bin/sh
# Compares element geometry between Chrome and Chrominos for one page.
#
# Usage: scripts/compare-rects.sh tests/pages/050-flex-row.html [width]
#
# Chrome: each element's getBoundingClientRect() (headless, --dump-dom).
# Chrominos: the fragment tree from `chrominos dump`. Rows are paired in
# document order; "!!" marks a mismatch. Inline elements that Chrominos
# splits into several fragments, and flex items reordered by `order` (listed
# in order-modified document order), can shift the pairing; use it on pages of
# block-level boxes, or read the two columns side by side.
set -eu
PAGE=$1
WIDTH=${2:-800}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
CHROME=${CHROME:-"/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"}
BIN="$ROOT/target/release/chrominos"
[ -x "$BIN" ] || cargo build --release -p chrominos-shell --manifest-path "$ROOT/Cargo.toml"

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
cp "$PAGE" "$TMP/p.html"
[ -d "$(dirname "$PAGE")/assets" ] && cp -R "$(dirname "$PAGE")/assets" "$TMP/"
cat >> "$TMP/p.html" <<'JS'
<script>
const out = [...document.querySelectorAll('body *')].filter(e => e.tagName !== 'SCRIPT').map(e => {
  const r = e.getBoundingClientRect();
  return `${r.x} ${r.y} ${r.width} ${r.height}`;
});
document.body.innerHTML = '<pre id=o></pre>';
document.getElementById('o').textContent = '\n' + out.join('\n') + '\n';
</script>
JS
"$CHROME" --headless=new --disable-gpu --hide-scrollbars --user-data-dir="$TMP/profile" --window-size="$WIDTH,600" \
  --dump-dom "file://$TMP/p.html" 2>/dev/null | sed -n '/<pre/,/<\/pre>/p' | sed '1d;$d' > "$TMP/chrome.txt"
"$BIN" dump --width "$WIDTH" "$PAGE" 2>/dev/null | sed -n '/== Fragments/,$p' | grep -E '^ +<[a-z0-9]+> (Block|Atomic)' | sed 1d \
  | sed -E 's/.*x=([-0-9.]+) y=([-0-9.]+) w=([-0-9.]+) h=([-0-9.]+).*/\1 \2 \3 \4/' > "$TMP/chrominos.txt"
echo "   Chrome (x y w h)               | Chrominos"
paste -d'|' "$TMP/chrome.txt" "$TMP/chrominos.txt" | awk -F'|' '
  function near(a, b,   i, n, m, x, y) { n = split(a, x, " "); m = split(b, y, " "); if (n != m) return 0;
    for (i = 1; i <= n; i++) if ((x[i] - y[i]) > 0.02 || (y[i] - x[i]) > 0.02) return 0; return 1 }
  { printf "%s %-31s | %s\n", near($1, $2) ? "  " : "!!", $1, $2 }'
