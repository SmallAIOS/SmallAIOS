## Why

The documentation site went live with v0.3.0. Its owner found links and text hard to read, and diagrams wider than the page. Both have a plain cause in the source:

- `docs/_static/css/glass-theme.css` was written for the dark mode only, but its rules apply in the light mode too. There the sidebar, notes, code blocks and content area get dark backgrounds while the theme's text stays dark, and links are pale turquoise (`#64ffda`).
- The PlantUML diagrams on the architecture page are included with fixed sizes of 1,061 to 2,745 pixels. The text column is much narrower, so each one is cut off or needs scrolling. Their background is always white, in the dark mode as well.

## What Changes

- Colours: dark rules apply only in the dark mode, and the light mode gets its own. Every text, link and note colour has enough contrast in both.
- Diagrams: none is wider than the text column. A diagram that would be unreadable when scaled down is split into an overview and smaller ones by topic.
- A check in the docs build measures contrast and diagram width, so that neither comes back.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `docs-site`: readable colours in both modes, and diagrams that fit the page

## Impact

`docs/_static/css/`, `docs/conf.py`, `docs/architecture.rst`, `docs/traceability.rst`, `docs/nist/index.rst`, the PlantUML sources, `.github/workflows/docs.yml`. No kernel or library code.
