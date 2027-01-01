## Context

The site uses Sphinx with the Furo theme. Furo has a light and a dark mode, chosen by the reader or by the system, and sets its colours through variables. `glass-theme.css` sets colours directly, several with `!important`, and for both modes.

`sphinxcontrib.plantuml` writes each diagram as an `<object>` with a fixed width and height in its style.

## Goals / Non-Goals

**Goals:** readable text in both modes; diagrams that fit; a check that keeps it so.

**Non-Goals:** a new theme, a new logo, new content.

## Decisions

1. **Use Furo's variables instead of direct colours.** What the variables cannot express goes into rules for the dark mode only, for both ways to get it: chosen by the reader, and by the system. *Alternative:* dark mode only for the whole site. Rejected: paper and projectors need light.
2. **Scale by CSS, split by hand.** All diagrams get at most the column's width and keep their proportions. The widest ones (2,745, 2,562 and 1,964 pixels) would then be too small to read, so they are split into an overview and parts. *Alternative:* sideways scrolling. Rejected: the reader never sees the whole.
3. **Diagram colours.** Diagrams keep a light background in both modes, with a margin and rounded corners, so that one drawing serves both.
4. **The check** reads the built pages with a browser in CI, in both modes and at three widths. It runs in the docs workflow.

## Risks / Trade-offs

- A split diagram can drift from its overview → the overview names only blocks that have a part of their own.
- A new Furo version can rename variables → the check fails then.
