#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""Draw the logo with a web browser, for the kernel's drawing test.

Usage: render_reference.py <chrome or chromium program>

The kernel draws the logo with its own code. Its test compares that with
these pictures, which come from the SVGs through somebody else's renderer.
Run this after the logo changes: the test fails until then. Needs Pillow.
"""
import hashlib
import json
import pathlib
import re
import subprocess
import sys
import tempfile

from PIL import Image

ROOT = pathlib.Path(__file__).parent.parent.parent
INK = json.loads((ROOT / "tools/brand/brand.json").read_text())["colours"]["ink"]
# Name, source, the part of the SVG that is shown, and the size in pixels.
PICTURES = [
    ("mark", "mark-dark.svg", "0 0 100 100", 96, 96),
    ("wordmark", "logo-dark.svg", None, 240, 36),
]

for name, source, box, width, height in PICTURES:
    svg = (ROOT / "assets/brand" / source).read_text()
    if box is None:
        x, y = re.search(r"translate\((\d+) (\d+)\)", svg).groups()
        box = f"{x} {y} {40 * width / height} 40"
    svg_tag = f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{box}" width="{width}" height="{height}" style="display:block">'
    page = re.sub(r"<svg [^>]*>", svg_tag, svg, count=1)
    with tempfile.TemporaryDirectory() as work:
        html, png = pathlib.Path(work, "page.html"), pathlib.Path(work, "page.png")
        html.write_text(f'<body style="margin:0;background:{INK}">{page}</body>')
        subprocess.run([sys.argv[1], "--headless", "--no-sandbox", "--hide-scrollbars", "--force-device-scale-factor=1",
                        f"--window-size={max(width, 500)},{max(height, 500)}", f"--screenshot={png}", html.as_uri()],
                       check=True, capture_output=True, timeout=60)
        picture = Image.open(png).convert("RGB").crop((0, 0, width, height))
    digest = hashlib.sha256((ROOT / "assets/brand" / source).read_bytes()).hexdigest()
    out = ROOT / f"kernel/tests/data/{name}.ppm"
    out.write_bytes(f"P6\n# {source} sha256 {digest} on {INK}\n{width} {height}\n255\n".encode() + picture.tobytes())
    print(out.relative_to(ROOT), out.stat().st_size)
