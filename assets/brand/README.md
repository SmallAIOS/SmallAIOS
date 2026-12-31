# SmallAIOS brand

The mark is called **Forward pass**: a small neural network whose output is
lit. Three input dots, two in the middle, one larger output dot in the accent
colour.

| File | Use |
|---|---|
| `mark-light.svg`, `logo-light.svg` | On light backgrounds |
| `mark-dark.svg`, `logo-dark.svg` | On dark backgrounds |
| `mark-mono.svg`, `logo-mono.svg` | One colour: print, engraving. Takes the colour of the text around it if placed inline; black otherwise |

`mark-*` is the drawing alone, `logo-*` has the name beside it.

## Rules

- **Colours:** ink `#0D1220`, pale `#EEF1F7`, slate `#5B6B8C`, signal orange
  `#FF6A3D`. The output dot is the only orange dot. Muted `#8C9ABA` is for
  secondary text on the boot screen, not for the logo.
- **Orange is not a status:** signs and cockpit displays use orange and amber
  for warnings. Signal orange belongs to the logo and the name; never show a
  state, a value or a message in it.
- **Clear space:** keep at least the width of the output dot free on every
  side of the drawing. The files' own margin is smaller: leave more around it.
- **Smallest size:** the mark 16 pixels or 5 mm high, the logo with the name
  24 pixels or 8 mm. Below that the dots run together.
- **Do not** stretch, turn or mirror it, change its colours, or put text or
  pictures on it. The light versions do not go on dark backgrounds.
- **Other companies' logos:** never include, change or draw over another
  company's logo, and never combine it with ours into one mark. Pictures used
  to present SmallAIOS must not show the logo of a firmware or board maker,
  such as the one a Jetson shows before our boot screen. Naming a product we
  run on in plain text is fine.

## Changing it

Everything here except this file and the licence is generated, and so is what
the kernel draws at boot. CI compares the copies.

1. Edit `tools/brand/brand.json`.
2. `tools/brand/generate.py` (needs only Python).
3. `tools/brand/render_reference.py <chromium>` renews the pictures the
   kernel's drawing test compares with (needs Pillow and a Chromium).
4. `cargo test -p smallaios-kernel --lib screen`

For another font or name, first run
`tools/brand/extract_wordmark.py <font.otf>` (needs fontTools).

## Font

The letters are outlines from **Inter Bold, version 4.000**
(git-a52131595), © 2016 The Inter Project Authors,
<https://github.com/rsms/inter>. The font is under the SIL Open Font License
1.1, which permits embedding and redistribution; its text is in
[`Inter-LICENSE.txt`](Inter-LICENSE.txt). The font file itself is not in this
repository; `tools/brand/wordmark.json` records its SHA-256 checksum.
