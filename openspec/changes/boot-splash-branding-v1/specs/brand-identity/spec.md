## Purpose

Defines the SmallAIOS logo, wordmark and colours, where their single source lives, and how every copy, including the one compiled into the kernel, is kept in step with it.

## ADDED Requirements

### Requirement: Forward pass logo
The SmallAIOS logo SHALL be the Forward pass mark: three input dots joined to two middle dots, joined to one larger output dot in the accent colour. The repository SHALL hold it as SVG in a version for light backgrounds, a version for dark backgrounds and a single-colour version, each alone and with the "SmallAIOS" wordmark.

#### Scenario: Every version is present
- **WHEN** the brand asset directory is checked
- **THEN** the light, dark and single-colour versions exist, each with and without the wordmark

#### Scenario: Readable when small
- **WHEN** the mark is rendered at 16 by 16 pixels
- **THEN** the six dots are separate and the output dot is visibly larger than the others

#### Scenario: Readable without colour
- **WHEN** the single-colour version is rendered
- **THEN** the output dot can still be told apart by its size

### Requirement: Single source for the logo
The logo's coordinates and colours SHALL be defined in one place. The SVG files and the kernel's drawing table SHALL be generated from that definition, and CI SHALL fail when a checked-in copy differs from the generated one.

#### Scenario: Copy edited by hand
- **WHEN** a generated SVG or the kernel table is changed without changing the source
- **THEN** the CI check fails and names the file that differs

### Requirement: Font and asset licences recorded
Any font used to make the wordmark SHALL have a licence that permits embedding and redistribution, and that licence SHALL be recorded next to the assets.

#### Scenario: Licence present
- **WHEN** the brand asset directory is checked
- **THEN** it names the font, its version and its licence, and includes the licence text

### Requirement: Logo used in project documentation
The README SHALL show the logo in a form that suits both light and dark page themes. The documentation site SHALL use the mark as its logo and favicon.

#### Scenario: README in dark and light themes
- **WHEN** the README is viewed in a light theme and in a dark theme
- **THEN** the logo is readable in both

#### Scenario: Documentation build
- **WHEN** the documentation site is built
- **THEN** the build succeeds without new warnings and the pages carry the logo and favicon

### Requirement: Separation from other brands
SmallAIOS branding SHALL NOT include, alter or be drawn over another company's logo. Published screenshots used as SmallAIOS branding SHALL NOT show the firmware vendor's logo.

#### Scenario: Usage rules
- **WHEN** a contributor reads the brand usage notes
- **THEN** they state these limits, the colours, the clear space and the smallest allowed size
