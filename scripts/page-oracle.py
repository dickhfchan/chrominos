#!/usr/bin/env python3
"""Records the DOM Chrome ends with for each page of a page suite.

Loads every crates/chrominos-js/tests/SUITE/pages/*.html (files starting
with `_` are the pages' subresources) in headless Chrome from file://, lets
it settle (virtual time, as `--dump-dom` does) and writes
`document.documentElement.outerHTML` for each to
crates/chrominos-js/tests/SUITE/expected.json, which the Rust test
crates/chrominos-js/tests/SUITE.rs compares Chrominos against. Suites:
`docwrite` (FR-JS-1, FR-JS-28).

    scripts/page-oracle.py docwrite
    scripts/page-oracle.py docwrite --print
"""

import json
import os
import re
import shutil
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


def main():
    suites = [a for a in sys.argv[1:] if not a.startswith("--")]
    if len(suites) != 1 or not os.path.isdir(os.path.join(TESTS, suites[0], "pages")):
        sys.exit("usage: page-oracle.py SUITE [--print]   (SUITE: a directory under crates/chrominos-js/tests with pages/)")
    DIR = os.path.join(TESTS, suites[0])
    pages = sorted(p for p in os.listdir(os.path.join(DIR, "pages")) if p.endswith(".html") and not p.startswith("_"))
    chrome = find_chrome()
    profile = tempfile.mkdtemp(prefix="page-oracle-")
    out = {}
    version = ""
    try:
        for p in pages:
            url = "file://" + os.path.join(DIR, "pages", p)
            r = subprocess.run(
                [chrome, "--headless", "--disable-gpu", "--no-first-run", "--no-default-browser-check", f"--user-data-dir={profile}",
                 "--allow-file-access-from-files", "--virtual-time-budget=5000", "--dump-dom", url],
                capture_output=True, text=True, timeout=120)
            dom = r.stdout.strip()
            # --dump-dom prints the doctype first; the test compares the
            # document element.
            dom = re.sub(r"^<!DOCTYPE[^>]*>\s*", "", dom, flags=re.I)
            out[p] = dom
        version = subprocess.run([chrome, "--version"], capture_output=True, text=True).stdout.strip()
    finally:
        shutil.rmtree(profile, ignore_errors=True)
    data = {"chrome": version, "pages": out}
    if "--print" in sys.argv:
        for k, v in out.items():
            print(k, v)
        return
    with open(os.path.join(DIR, "expected.json"), "w", encoding="utf-8") as f:
        json.dump(data, f, indent=1, ensure_ascii=False)
        f.write("\n")
    print(f"{len(out)} pages from {version}")


if __name__ == "__main__":
    main()
