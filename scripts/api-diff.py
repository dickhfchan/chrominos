#!/usr/bin/env python3
"""Compares the JavaScript API surface of Chrome and Chrominos.

Loads scripts/api-inventory.html (a local file: no network) in headless
Chrome and in Chrominos, and reports the names Chrome exposes that
Chrominos lacks, and the reverse, for windows and dedicated workers.

    scripts/api-diff.py [--out DIR] [--grep TEXT]

Writes DIR/missing.txt and DIR/extra.txt (one name per line) and prints a
summary: missing interfaces first, then missing members of interfaces
Chrominos has (the gaps most likely to break a site).
"""

import argparse
import os
import re
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PAGE = os.path.join(ROOT, "scripts", "api-inventory.html")
LINE = re.compile(r"^(window|worker) (\S+)$")


def chrome_path():
    if os.environ.get("CHROME_PATH"):
        return os.environ["CHROME_PATH"]
    for p in [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        "/usr/bin/google-chrome",
        "/usr/bin/chromium",
    ]:
        if os.path.exists(p):
            return p
    sys.exit("Chrome not found: set CHROME_PATH")


def names(text):
    out = set()
    for raw in text.splitlines():
        # Chrominos's DOM dump quotes and indents text nodes.
        line = raw.lstrip("| ").strip('"')
        m = LINE.match(line)
        if m:
            out.add(line)
    return out


def chrome_names(tmp):
    html = subprocess.run(
        [chrome_path(), "--headless", "--disable-gpu", "--allow-file-access-from-files", "--virtual-time-budget=5000",
         f"--user-data-dir={tmp}/profile", "--dump-dom", "file://" + PAGE],
        capture_output=True, text=True, timeout=120).stdout
    return names(html.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&"))


def chrominos_names():
    exe = os.path.join(ROOT, "target", "release", "chrominos")
    if not os.path.exists(exe):
        sys.exit("build first: cargo build --release")
    dump = subprocess.run([exe, "dump", PAGE], capture_output=True, text=True, timeout=120,
                          env={**os.environ, "CHROMINOS_JS_LOG": "0"}).stdout
    return names(dump.split("== Fragments ==")[0])


def interface(name):
    # "window Foo.bar" / "window Foo::bar" / "window foo~bar" -> "window Foo"
    scope, rest = name.split(" ", 1)
    return scope + " " + re.split(r"\.|::|~", rest, maxsplit=1)[0]


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", default=None)
    ap.add_argument("--grep", default=None, help="only report names containing TEXT")
    a = ap.parse_args()
    tmp = a.out or tempfile.mkdtemp(prefix="api-diff-")
    os.makedirs(tmp, exist_ok=True)
    chrome, ours = chrome_names(tmp), chrominos_names()
    if not any(n.startswith("worker ") for n in ours):
        print("note: no worker inventory from Chrominos")
    missing = sorted(chrome - ours)
    extra = sorted(ours - chrome)
    if a.grep:
        missing = [n for n in missing if a.grep in n]
        extra = [n for n in extra if a.grep in n]
    for fname, data in [("missing.txt", missing), ("extra.txt", extra)]:
        with open(os.path.join(tmp, fname), "w") as f:
            f.write("\n".join(data) + "\n")
    have = {interface(n) for n in ours}
    whole = sorted({interface(n) for n in missing if interface(n) not in have})
    partial = {}
    for n in missing:
        i = interface(n)
        if i in have and n != i:
            partial.setdefault(i, []).append(n.split(" ", 1)[1])
    print(f"Chrome {len(chrome)} names, Chrominos {len(ours)}; missing {len(missing)}, extra {len(extra)}")
    print(f"Missing interfaces/globals: {len(whole)}; interfaces with missing members: {len(partial)}")
    print(f"Lists in {tmp}")
    for i, ms in sorted(partial.items(), key=lambda kv: -len(kv[1])):
        print(f"  {i}: {len(ms)} missing")


if __name__ == "__main__":
    main()
