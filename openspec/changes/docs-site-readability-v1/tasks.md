## 1. Colours

- [ ] 1.1 Move the colours of `glass-theme.css` to Furo's variables, and the rest into rules for the dark mode only; verify no rule with a dark background applies in the light mode
- [ ] 1.2 Choose link, sidebar, note, table and code colours for both modes; verify 4.5 to 1 for each pair

## 2. Diagrams

- [ ] 2.1 Limit every diagram to the width of the text column and link it to its full size; verify at 390, 1024 and 1440 pixels
- [ ] 2.2 Split the three widest diagrams of `architecture.rst` into an overview and parts; verify the smallest text is at least 11 pixels at 1440
- [ ] 2.3 Do the same for the diagrams of `traceability.rst` and `nist/index.rst` where needed

## 3. Check

- [ ] 3.1 Add the contrast and width check to the docs workflow; verify it fails with today's CSS and with one diagram of 2,000 pixels
- [ ] 3.2 The owner looks at the site in both modes and agrees
