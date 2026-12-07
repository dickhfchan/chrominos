#!/usr/bin/env python3
"""Records Chrome's answers to a JavaScript test suite.

Evaluates every expression in crates/chrominos-js/tests/SUITE/cases.js in
headless Chrome (a local page: no network) and writes the results to
crates/chrominos-js/tests/SUITE/expected.json, which the Rust test
crates/chrominos-js/tests/SUITE.rs compares Chrominos against. Suites:
`intl` (FR-JS-12) and `canvas` (FR-CANVAS-1).

    scripts/js-oracle.py intl            # rewrite intl/expected.json
    scripts/js-oracle.py canvas --print  # print instead of writing

Chrome's version is recorded with the results: ICU, CLDR and Skia change
between releases, so re-record after upgrading Chrome and review the diff.
"""

import json
import os
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TESTS = os.path.join(ROOT, "crates", "chrominos-js", "tests")


def find_chrome():
    if os.environ.get("CHROME_PATH"):
        return os.environ["CHROME_PATH"]
    for p in ["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "/usr/bin/google-chrome", "/usr/bin/chromium"]:
        if os.path.exists(p):
            return p
    sys.exit("Chrome not found: set CHROME_PATH")


RUNNER = """<!doctype html><meta charset="utf-8"><pre id="out"></pre>
<script>%s</script>
<script>
const results = CASES.map((src) => {
  try {
    const v = (0, eval)(src);
    return JSON.stringify(v === undefined ? '(undefined)' : v);
  } catch (e) {
    return JSON.stringify('throws ' + e.name);
  }
});
document.getElementById('out').textContent = JSON.stringify({ ua: navigator.userAgent, results });
</script>"""


def main():
    suites = [a for a in sys.argv[1:] if not a.startswith("--")]
    if len(suites) != 1 or not os.path.isdir(os.path.join(TESTS, suites[0])):
        sys.exit("usage: js-oracle.py SUITE [--print]   (SUITE: a directory under crates/chrominos-js/tests)")
    DIR = os.path.join(TESTS, suites[0])
    with open(os.path.join(DIR, "cases.js"), encoding="utf-8") as f:
        cases_js = f.read()
    tmp = tempfile.mkdtemp(prefix="intl-oracle-")
    page = os.path.join(tmp, "page.html")
    with open(page, "w", encoding="utf-8") as f:
        f.write(RUNNER % cases_js.replace("</script", "<\\/script"))
    html = subprocess.run(
        [find_chrome(), "--headless", "--disable-gpu", "--lang=en-US", f"--user-data-dir={tmp}/profile", "--dump-dom", "file://" + page],
        capture_output=True, text=True, timeout=120, env={**os.environ, "TZ": "UTC", "LANG": "en_US.UTF-8"}).stdout
    start = html.index('<pre id="out">') + len('<pre id="out">')
    text = html[start:html.index("</pre>", start)].replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", '"').replace("&nbsp;", "\u00a0").replace("&amp;", "&")
    data = json.loads(text)
    out = {"chrome": data["ua"], "results": [json.loads(r) for r in data["results"]]}
    if "--print" in sys.argv:
        for r in out["results"]:
            print(r)
        return
    with open(os.path.join(DIR, "expected.json"), "w", encoding="utf-8") as f:
        json.dump(out, f, ensure_ascii=False, indent=1)
        f.write("\n")
    print(f"{len(out['results'])} results from {out['chrome']}")


if __name__ == "__main__":
    main()
