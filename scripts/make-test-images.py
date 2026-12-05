#!/usr/bin/env python3
"""Generates the images used by tests/pages/04x-images*.html (deterministic,
no dependencies beyond the standard library; JPEG/GIF via macOS `sips`)."""
import os, struct, subprocess, zlib

OUT = os.path.join(os.path.dirname(__file__), "..", "tests", "pages", "assets")

def png(path, w, h, pixel):
    raw = b"".join(b"\0" + b"".join(bytes(pixel(x, y)) for x in range(w)) for y in range(h))
    def chunk(t, d):
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)
    data = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
    data += chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")
    with open(path, "wb") as f:
        f.write(data)

def quadrants(x, y, w, h):
    colors = [(26, 115, 232, 255), (52, 168, 83, 255), (251, 188, 4, 255), (234, 67, 53, 255)]
    return colors[(1 if x >= w // 2 else 0) + (2 if y >= h // 2 else 0)]

os.makedirs(OUT, exist_ok=True)
png(f"{OUT}/quad-80x60.png", 80, 60, lambda x, y: quadrants(x, y, 80, 60))
png(f"{OUT}/solid-40x40.png", 40, 40, lambda x, y: (147, 52, 230, 255))
# Alpha: opaque red square with a half-transparent border ring.
png(f"{OUT}/alpha-32.png", 32, 32,
    lambda x, y: (220, 20, 60, 255) if 8 <= x < 24 and 8 <= y < 24 else (0, 0, 255, 128))
for fmt, ext in (("jpeg", "jpg"), ("gif", "gif"), ("bmp", "bmp")):
    subprocess.run(["sips", "-s", "format", fmt, f"{OUT}/solid-40x40.png", "--out", f"{OUT}/solid-40x40.{ext}"],
                   check=True, capture_output=True)
