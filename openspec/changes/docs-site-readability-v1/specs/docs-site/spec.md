## ADDED Requirements

### Requirement: Readable colours in both modes
Text on the documentation site SHALL have a contrast of at least 4.5 to 1 against its background, in the light and in the dark mode. This covers body text, links, sidebar entries, notes, tables and code. Links in body text SHALL be recognisable without relying on colour alone.

#### Scenario: Light mode
- **WHEN** a reader opens any page with the light mode
- **THEN** no dark-mode background lies behind dark text, and every text and link reaches the contrast

#### Scenario: Dark mode
- **WHEN** a reader opens any page with the dark mode
- **THEN** every text and link reaches the contrast

### Requirement: Diagrams fit the page
A diagram on the documentation site SHALL NOT be wider than the text column. Its smallest text SHALL be at least 11 pixels high on a 1440 pixel wide window; a diagram that cannot meet this SHALL be split. A reader SHALL be able to open each diagram at full size.

#### Scenario: Large architecture diagram
- **WHEN** a reader opens the architecture page on a 1440 pixel wide window
- **THEN** every diagram is fully visible without scrolling sideways, and its labels can be read

#### Scenario: Phone
- **WHEN** a reader opens the page on a 390 pixel wide screen
- **THEN** the page itself does not scroll sideways, and each diagram can be opened at full size
