#!/usr/bin/env python3
"""Records Chrome's answers to a JavaScript test suite.

Evaluates every expression in crates/chrominos-js/tests/SUITE/cases.js in
headless Chrome (a local page: no network) and writes the results to
crates/chrominos-js/tests/SUITE/expected.json, which the Rust test
crates/chrominos-js/tests/SUITE.rs compares Chrominos against. Suites:
`intl` (FR-JS-12), `canvas` (FR-CANVAS-1), `cssom`, `media` and
`platform` (FR-JS-14), `wasm` (FR-WASM-1), `webgl` (FR-WEBGL-1, with --gpu). A case may return a promise; its settled value is
recorded (the Rust side then uses `common::check_async`).

Suites that need layout live in crates/chrominos-engine/tests/SUITE
(`geometry` and `computed`, FR-JS-5; `wrap`, FR-LAYOUT-5): the engine's test runs them through a `Page`, and
Chrome runs them with an 800×600 viewport, the one the test uses
(headless Chrome's window size counts 87 px of browser frame).

    scripts/js-oracle.py intl            # rewrite intl/expected.json
    scripts/js-oracle.py canvas --print  # print instead of writing

Chrome's version is recorded with the results: ICU, CLDR and Skia change
between releases, so re-record after upgrading Chrome and review the diff.
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TESTS = os.path.join(ROOT, "crates", "chrominos-js", "tests")
ENGINE_TESTS = os.path.join(ROOT, "crates", "chrominos-engine", "tests")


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
// A case may return a promise (crypto.subtle, a worker's answer): its
// settled value is recorded, a rejection as "rejects <name>".
const show = (v) => JSON.stringify(v === undefined ? '(undefined)' : v) ?? JSON.stringify('(' + typeof v + ')');
Promise.all(CASES.map((src) => {
  let v;
  try {
    v = (0, eval)(src);
  } catch (e) {
    return JSON.stringify('throws ' + e.name);
  }
  return v instanceof Promise ? v.then(show, (e) => JSON.stringify('rejects ' + (e && e.name))) : show(v);
})).then((results) => {
  document.getElementById('out').textContent = JSON.stringify({ ua: navigator.userAgent, results });
});
</script>"""


def main():
    suites = [a for a in sys.argv[1:] if not a.startswith("--")]
    dirs = [os.path.join(t, suites[0]) for t in (TESTS, ENGINE_TESTS)] if len(suites) == 1 else []
    dirs = [d for d in dirs if os.path.isfile(os.path.join(d, "cases.js"))]
    if not dirs:
        sys.exit("usage: js-oracle.py SUITE [--print] [--gpu: with the GPU, for webgl]   (SUITE: a directory under crates/chrominos-js/tests or crates/chrominos-engine/tests)")
    DIR = dirs[0]
    layout = DIR.startswith(ENGINE_TESTS)
    with open(os.path.join(DIR, "cases.js"), encoding="utf-8") as f:
        cases_js = f.read()
    # A suite may need Chrome flags of its own (gc: --js-flags=--expose-gc).
    flags_file = os.path.join(DIR, "flags.txt")
    extra = open(flags_file, encoding="utf-8").read().split() if os.path.isfile(flags_file) else []
    tmp = tempfile.mkdtemp(prefix="intl-oracle-")
    page = os.path.join(tmp, "page.html")
    with open(page, "w", encoding="utf-8") as f:
        f.write(RUNNER % cases_js.replace("</script", "<\\/script"))
    try:
        html = subprocess.run(
            [find_chrome(), "--headless"] + ([] if "--gpu" in sys.argv else ["--disable-gpu"]) + ["--lang=en-US", "--virtual-time-budget=10000", "--allow-file-access-from-files", f"--user-data-dir={tmp}/profile"]
            + (["--window-size=800,687", "--hide-scrollbars"] if layout else []) + extra + ["--dump-dom", "file://" + page],
            capture_output=True, text=True, timeout=300, env={**os.environ, "TZ": "UTC", "LANG": "en_US.UTF-8"}).stdout
    finally:
        # The scratch profile goes too (Chrome has exited, or was killed at the timeout).
        shutil.rmtree(tmp, ignore_errors=True)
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
