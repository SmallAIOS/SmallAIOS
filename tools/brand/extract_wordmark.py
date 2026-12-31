#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""Take the wordmark's letter outlines from a font file, once.

Usage: extract_wordmark.py <Inter-Bold.otf>

Needs fontTools. Writes tools/brand/wordmark.json, which is checked in, so
that generate.py and CI need neither the font nor fontTools. Curves are
kept as cubics in font units, y upwards, one entry for each letter.
"""
import hashlib
import json
import pathlib
import sys

from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.ttLib import TTFont

here = pathlib.Path(__file__).parent
path = pathlib.Path(sys.argv[1])
word = json.loads((here / "brand.json").read_text())["wordmark"]
font = TTFont(path)
em = font["head"].unitsPerEm
glyphs, cmap = font.getGlyphSet(), font.getBestCmap()
spacing = round(em * word["letter_spacing_per_mille"] / 1000)

letters, x = [], 0
for letter in word["text"]:
    pen = DecomposingRecordingPen(glyphs)
    glyphs[cmap[ord(letter)]].draw(pen)
    path_out = []
    for op, points in pen.value:
        if op not in ("moveTo", "lineTo", "curveTo", "closePath"):
            sys.exit(f"unexpected {op} in '{letter}'")
        code = {"moveTo": "M", "lineTo": "L", "curveTo": "C", "closePath": "Z"}[op]
        path_out.append([code] + [round(v) + (x if i == 0 else 0) for p in points for i, v in enumerate(p)])
    letters.append({"letter": letter, "path": path_out})
    x += glyphs[cmap[ord(letter)]].width + spacing

out = {
    "font": font["name"].getDebugName(4),
    "version": font["name"].getDebugName(5),
    "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
    "units_per_em": em,
    "letters": letters,
}
text = json.dumps(out).replace('{"letter"', '\n{"letter"')
(here / "wordmark.json").write_text(text + "\n")
