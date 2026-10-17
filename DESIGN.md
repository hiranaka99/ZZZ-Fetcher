---
name: ZZZ-Fetcher
description: Native Windows capture workspace with a real session transcript
colors:
  setup: "#20252d"
  text: "#e1e7ef"
  muted: "#a6b2c2"
  primary: "#285b91"
  input: "#151a21"
  terminal: "#11151b"
  error-on-dark: "#ffa7ab"
  warning-on-dark: "#f5cc85"
typography:
  title:
    fontFamily: "Segoe UI Semibold, Segoe UI, sans-serif"
    fontSize: "24px"
    fontWeight: 600
  heading:
    fontFamily: "Segoe UI Semibold, Segoe UI, sans-serif"
    fontSize: "18px"
    fontWeight: 600
  button:
    fontFamily: "Segoe UI Semibold, Segoe UI, sans-serif"
    fontSize: "14px"
    fontWeight: 600
  label:
    fontFamily: "Segoe UI Semibold, Segoe UI, sans-serif"
    fontSize: "13px"
    fontWeight: 600
    letterSpacing: "0.1px"
  body:
    fontFamily: "Segoe UI, sans-serif"
    fontSize: "14px"
    fontWeight: 400
    lineHeight: "20px"
    letterSpacing: "0.08px"
  helper:
    fontFamily: "Segoe UI, sans-serif"
    fontSize: "13px"
    fontWeight: 400
    lineHeight: "18px"
    letterSpacing: "0.08px"
  log:
    fontFamily: "Consolas, monospace"
    fontSize: "13px"
    fontWeight: 400
rounded:
  action: "4px"
spacing:
  group: "7px"
  horizontal: "8px"
  control-x: "10px"
  control-y: "6px"
  setup-inset: "16px"
  output-inset: "18px"
components:
  button-primary:
    backgroundColor: "{colors.primary}"
    textColor: "{colors.text}"
    rounded: "{rounded.action}"
    typography: "{typography.button}"
    height: "38px"
  path-input:
    backgroundColor: "{colors.input}"
    textColor: "{colors.text}"
    height: "30px"
  transcript:
    backgroundColor: "{colors.terminal}"
    textColor: "{colors.text}"
    typography: "{typography.log}"
---

# Design System: ZZZ-Fetcher

## Overview

**Creative North Star: "Dark capture workspace"**

A live-capture-only native Windows workspace. Graphite setup surfaces and a darker transcript keep every app-owned region dark. Familiar controls, consistent alignment, and text-labeled states take precedence over decoration. The user explicitly rejects bright panels and fields.

**Key Characteristics:**
- Dark task controls, fields, menus, and diagnostic output.
- Sans-serif interface text; monospace reserved for actual logs.
- Flat tonal layering and modest control corners.
- Persistent actions and honest capture/export states.

## Colors

Setup and input are two graphite layers; text and muted supply readable hierarchy on both. Primary marks the main capture action and selection. Error and warning colors communicate state alongside words, never by color alone. The shared dark control vocabulary covers idle, hover, active, selected, focus, disabled, and open states.

## Typography

The app reads local Windows Fonts files `segoeui.ttf` (Segoe UI regular), `seguisb.ttf` (Segoe UI Semibold), and `consola.ttf` (Consolas) when available. The named `UI Semibold` egui family selects the real Semibold face through `FontId`, not egui `strong` emphasis. Its fallback chain retains Segoe UI regular and bundled proportional coverage; regular and monospace families retain bundled egui coverage when local faces or glyphs are unavailable. The weight tokens describe the preferred faces, not synthesized weight in fallback fonts.

All native sizes and tracking are egui logical points and follow Windows DPI scaling; frontmatter `px` strings are portable preview representations, not physical screen pixels or CSS used by the app.

### Hierarchy

- **App title:** the title role introduces ZZZ-Fetcher, with real Semibold weight.
- **Section headings:** the heading role separates setup and live output without competing with the app title.
- **Buttons:** the button role applies Semibold to actions. Default body and control text remain 14 logical points; ordinary input values use the regular face.
- **Field and status labels:** the label role pairs Semibold with modest tracking. Result counts use the button-size Semibold face while retaining label tracking.
- **Body:** regular prose uses explicit leading and tracking from the body role.
- **Helper:** regular secondary instructions, elapsed time, version, and paths use the helper role. Filenames wrap within the parent field width; full editable paths also remain available through the input and hover text.
- **Version metadata:** the header pairs explicitly labeled App and Game versions in the helper role. Game comes from the embedded protocol asset lock; hover text distinguishes the targeted version from the installed client.
- **Transcript:** the log role uses Consolas with font-measured rows at least 20 logical points high and a separate 3-point gap. Text is vertically centered in each row; rows are not a fixed CSS line-height.

Prose and helper measure follows the available native column width rather than a fixed character limit. Long diagnostic lines remain unwrapped and horizontally scrollable. Title, heading, button, and label leading uses native font metrics rather than an authored line-height; only label, body, and helper tracking is explicitly changed.

**The Two Voices Rule.** Sans serves tasks and states; monospace serves the real chronological transcript.

## Layout

The default native client area is 1120×760 logical points, minimum 760×640. The header is 59 points. At widths below 900 points, the 310-point setup column becomes a compact top panel: region and the pre-login instruction at left, export destination and basename at right. These essentials are pinned outside advanced scrolling (94-point allocation); compact Start/Stop has a fixed 50-point allocation. The setup panel starts at 260 points and can resize from 260 to 300; advanced content scrolls with a persistent solid scrollbar and its disclosure remains visible. The output fills the remaining space. No mode selector or saved-file input is present.

Groups use small gaps; compact setup reduces vertical item spacing to 3 points. Setup and output have distinct insets. Transcript header and footer reserve their own space. Virtualized log scrolling is constrained to the remaining rectangle, including when that height is less than a row.

## Elevation & Depth

Flat surfaces and understated seams establish hierarchy. No decorative glow, texture, or artificial material. Standard native window chrome and egui control states retain their expected behavior.

## Shapes

Primary actions have subtly rounded corners. Inputs, selects, checkboxes, collapsible settings, and scrollbars follow the existing egui control vocabulary. No ornamental badges or custom window frame.

## Components

The sidecar's HTML/CSS snippets are self-contained illustrative previews for the design panel, not shipping components. Browser hover, focus, borders, and line-height approximate the native egui vocabulary; source-defined egui states remain authoritative.

### Actions

Start capture is the only primary operation. Stop is secondary, separate, and disabled when idle or already stopping. Capture settings disable while a worker is active. Closing an active window requests cancellation and waits for cleanup.

### Paths

Dark editable destination fields pair with native Browse dialogs. A visible helper-role basename wraps within the parent width, making the export and optional diagnostic recording easy to inspect. Browse width is measured with the current button font metrics plus horizontal padding, leaving the remaining row width for the input. Invalid destinations, conflicting output paths, and existing recording files surface actionable messages before capture. Native Windows file dialogs follow the operating system theme.

### App Icon

An original geometric Z sits inside a drive-disc ring on a rounded graphite square.
`resources/app-icon.svg` is the source; `resources/app-icon.png` and multi-resolution
`resources/app-icon.ico` carry the existing palette into the native window, taskbar,
Explorer, and shortcuts. The mark uses no external game art or font glyphs.


### Transcript

Timestamped real logs, semantic severity colors, and a text-labeled state. Horizontal scrolling preserves long lines. Follow tail, Copy output, and Clear view are scoped to retained output; Clear never deletes logs or exports. The view retains up to 2000 lines; skipped events are reported and the file log remains independent.

### Results

Display actual exported inventory counts, partial/cancelled notices, saved path, and Open export folder only when the current run confirms a saved export. Existing files are not success evidence.

## Do's and Don'ts

- **Do** preserve native keyboard focus, file pickers, DPI scaling, and window controls.
- **Do** keep the transcript clipped between its header and footer.
- **Do** expose selected filenames and text-labeled status.
- **Do** keep all app-owned surfaces dark; use pale text for contrast, not light backgrounds.
- **Don't** replace actual output with synthetic terminal decoration.
- **Don't** let a previous export imply that a failed current run succeeded.
- **Don't** make color the only indication of warnings or failure.
