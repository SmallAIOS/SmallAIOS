#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""Make every copy of the SmallAIOS logo from tools/brand/*.json.

Usage: generate.py            write the files
       generate.py --check    fail and name the files that differ

Writes the SVGs in assets/brand/, and the kernel's drawing table and
wordmark mask in kernel/src/screen/. Standard library only.
"""
import hashlib
import json
import pathlib
import sys

HERE = pathlib.Path(__file__).parent
ROOT = HERE.parent.parent
BRAND = json.loads((HERE / "brand.json").read_text())
LETTERS = json.loads((HERE / "wordmark.json").read_text())["letters"]
COLOURS, MARK, WORD = BRAND["colours"], BRAND["mark"], BRAND["wordmark"]


def tenths(value):
    whole, rest = divmod(value, 10)
    return f"{whole}.{rest}" if rest else str(whole)


def mark_svg(line, dot, output, indent):
    t = tenths
    out = [f'<g stroke="{line}" stroke-width="{t(MARK["line_width"])}" stroke-linecap="round">']
    out += [f'  <line x1="{t(a)}" y1="{t(b)}" x2="{t(c)}" y2="{t(d)}"/>' for a, b, c, d in MARK["lines"]]
    out += ["</g>", f'<g fill="{dot}">']
    out += [f'  <circle cx="{t(x)}" cy="{t(y)}" r="{t(r)}"/>' for x, y, r in MARK["dots"]]
    x, y, r = MARK["output_dot"]
    out += ["</g>", f'<circle cx="{t(x)}" cy="{t(y)}" r="{t(r)}" fill="{output}"/>']
    return [" " * indent + row for row in out]


def flatten(path, steps=16):
    """Closed polygons for one letter, curves cut into straight pieces."""
    polygons, points = [], []
    for code, *v in path:
        if code == "M":
            points = [(v[0], v[1])]
        elif code == "L":
            points.append((v[0], v[1]))
        elif code == "C":
            p0 = points[-1]
            for i in range(1, steps + 1):
                t, u = i / steps, 1 - i / steps
                points.append(tuple(
                    u * u * u * p0[k] + 3 * u * u * t * v[k] + 3 * u * t * t * v[2 + k] + t * t * t * v[4 + k]
                    for k in (0, 1)))
        else:
            polygons.append(points)
    return polygons


def bounds(letters):
    points = [p for item in letters for polygon in flatten(item["path"]) for p in polygon]
    xs, ys = [p[0] for p in points], [p[1] for p in points]
    return min(xs), min(ys), max(xs), max(ys)


LEFT, BOTTOM, RIGHT, TOP = bounds(LETTERS)
FIRST, END = WORD["accent"]


def path_data(letters):
    """SVG path in font units, moved so that the word's box starts at 0, 0."""
    out = []
    for item in letters:
        for code, *v in item["path"]:
            pairs = [f"{v[i] - round(LEFT)} {round(TOP) - v[i + 1]}" for i in range(0, len(v), 2)]
            out.append(code + " ".join(pairs))
    return "".join(out)


def svg(kind, with_word):
    line, dot, output = {
        "light": (COLOURS["slate"], COLOURS["ink"], COLOURS["signal"]),
        "dark": (COLOURS["slate"], COLOURS["pale"], COLOURS["signal"]),
        "mono": ("currentColor",) * 3,
    }[kind]
    if not with_word:
        body = mark_svg(line, dot, output, 2)
        width, title = 100, "SmallAIOS"
    else:
        # Letters 40 high, their middle level with the output dot, and the
        # mark's own margin of clear space on the right.
        scale = 40 / (TOP - BOTTOM)
        width = round(108 + (RIGHT - LEFT) * scale + 10)
        title = "SmallAIOS"
        body = mark_svg(line, dot, output, 2)
        body.append(f'  <g transform="translate(108 30) scale({scale:.6f})">')
        for letters, colour in ((LETTERS[:FIRST] + LETTERS[END:], dot), (LETTERS[FIRST:END], output)):
            body.append(f'    <path fill="{colour}" d="{path_data(letters)}"/>')
        body.append("  </g>")
    head = f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} 100" width="{width}" height="100" role="img">'
    note = "  <!-- Made by tools/brand/generate.py from tools/brand/brand.json. Do not edit. -->"
    return "\n".join([head, note, f"  <title>{title}</title>", *body, "</svg>", ""]).encode()


def mask():
    """The word as rows of 4-bit coverage, high half first, and the columns
    in which the accent letters lie."""
    rows, fine = WORD["mask_height"], 16
    scale = rows / (TOP - BOTTOM)
    columns = int((RIGHT - LEFT) * scale) + 1
    columns += columns % 2
    edges = []
    for item in LETTERS:
        for polygon in flatten(item["path"]):
            moved = [((x - LEFT) * scale, (TOP - y) * scale) for x, y in polygon]
            edges += zip(moved, moved[1:] + moved[:1])
    cover = [[0.0] * columns for _ in range(rows)]
    for sub in range(rows * fine):
        y = (sub + 0.5) / fine
        crossings = sorted(
            (x0 + (y - y0) * (x1 - x0) / (y1 - y0), 1 if y1 > y0 else -1)
            for (x0, y0), (x1, y1) in edges if (y0 <= y) != (y1 <= y))
        winding = 0
        for (x, direction), after in zip(crossings, crossings[1:]):
            winding += direction
            if winding:
                for column in range(int(x), min(int(after[0]) + 1, columns)):
                    part = min(after[0], column + 1) - max(x, column)
                    cover[sub // fine][column] += max(part, 0) / fine
    level = [[min(15, int(c * 15 + 0.5)) for c in row] for row in cover]
    accent = []
    for group in (LETTERS[:FIRST], LETTERS[FIRST:END], LETTERS[END:]):
        x0, _, x1, _ = bounds(group)
        accent.append(((x0 - LEFT) * scale, (x1 - LEFT) * scale))
    (_, before), (start, stop), (after, _) = accent
    if not (int(before) < int(start) and int(stop) < int(after)):
        sys.exit("the accent letters share a mask column with their neighbours")
    data = bytes(row[i] << 4 | row[i + 1] for row in level for i in range(0, columns, 2))
    return data, columns, rows, int(start), int(stop) + 1


def rust(columns, rows, start, stop):
    def table(items):
        return "\n".join("    [" + ", ".join(map(str, item)) + "]," for item in items)
    colours = "\n".join(
        f"pub const {name.upper()}: u32 = 0x{value[1:3]}_{value[3:]};".replace("0x", "0x00")
        for name, value in COLOURS.items())
    x, y, r = MARK["output_dot"]
    return f"""// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The SmallAIOS logo as numbers. Made by `tools/brand/generate.py` from
//! `tools/brand/brand.json`. Do not edit: CI compares this file.

{colours}

/// The mark's box is this wide and high. Its other lengths use the same unit.
pub const BOX: i32 = {MARK["box"]};
pub const LINE_WIDTH: i32 = {MARK["line_width"]};
/// x and y of one end, x and y of the other.
pub const LINES: [[i32; 4]; {len(MARK["lines"])}] = [
{table(MARK["lines"])}
];
/// x, y and radius.
pub const DOTS: [[i32; 3]; {len(MARK["dots"])}] = [
{table(MARK["dots"])}
];
pub const OUTPUT_DOT: [i32; 3] = [{x}, {y}, {r}];

/// "{WORD["text"]}" as 4-bit coverage, two columns to a byte, the left one in
/// the high half.
pub static WORDMARK: &[u8; {columns * rows // 2}] = include_bytes!("wordmark.bin");
pub const WORDMARK_WIDTH: i32 = {columns};
pub const WORDMARK_HEIGHT: i32 = {rows};
/// Columns of the letters in the accent colour, first and one past the last.
pub const WORDMARK_ACCENT: (i32, i32) = ({start}, {stop});
""".encode()


def main():
    data, *shape = mask()
    files = {
        ROOT / "kernel/src/screen/wordmark.bin": data,
        ROOT / "kernel/src/screen/brand.rs": rust(*shape),
    }
    for kind in ("light", "dark", "mono"):
        files[ROOT / f"assets/brand/mark-{kind}.svg"] = svg(kind, False)
        files[ROOT / f"assets/brand/logo-{kind}.svg"] = svg(kind, True)
    if sys.argv[1:] == ["--check"]:
        wrong = [p for p, want in files.items() if not p.is_file() or p.read_bytes() != want]
        for p in wrong:
            print(f"FAIL: {p.relative_to(ROOT)} differs from what tools/brand/generate.py makes")
        # The browser's pictures cannot be made here, only recognised.
        for name, source in (("mark", "mark-dark.svg"), ("wordmark", "logo-dark.svg")):
            digest = hashlib.sha256(files[ROOT / "assets/brand" / source]).hexdigest()
            p = ROOT / f"kernel/tests/data/{name}.ppm"
            if f"{digest} on {COLOURS['ink']}\n".encode() not in p.read_bytes()[:200]:
                print(f"FAIL: {p.relative_to(ROOT)} shows an older {source} or background; run render_reference.py")
                wrong.append(p)
        if wrong:
            sys.exit(1)
        print(f"PASS: {len(files)} generated brand files are up to date")
    elif not sys.argv[1:]:
        for p, want in files.items():
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(want)
            print(f"{p.relative_to(ROOT)}: {len(want)} bytes")
    else:
        sys.exit(__doc__)


main()
