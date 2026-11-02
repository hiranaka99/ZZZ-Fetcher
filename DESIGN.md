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
  success-on-dark: "#a6d8bb"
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
    height: "40px"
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

Setup and input are two graphite layers; text and muted supply readable hierarchy on both. Primary marks the main capture action and selection. Error, warning, and pale-green success colors communicate state alongside words, never by color alone. Success marks received inventory and a confirmed saved export. The shared dark control vocabulary covers idle, hover, active, selected, focus, disabled, and open states.

## Typography

The app reads local Windows Fonts files `segoeui.ttf` (Segoe UI regular), `seguisb.ttf` (Segoe UI Semibold), and `consola.ttf` (Consolas) when available. The named `UI Semibold` egui family selects the real Semibold face through `FontId`, not egui `strong` emphasis. Its fallback chain retains Segoe UI regular and bundled proportional coverage; regular and monospace families retain bundled egui coverage when local faces or glyphs are unavailable. The weight tokens describe the preferred faces, not synthesized weight in fallback fonts.

All native sizes and tracking are egui logical points and follow Windows DPI scaling; frontmatter `px` strings are portable preview representations, not physical screen pixels or CSS used by the app.

### Hierarchy

- **App title:** the title role introduces ZZZ-Fetcher, with real Semibold weight.
- **Section headings:** the heading role separates setup and live output without competing with the app title.
- **Buttons:** the button role applies Semibold to actions. Default body and control text remain 14 logical points; ordinary input values use the regular face.
- **Field and status labels:** the label role pairs Semibold with modest tracking. Result counts use the button-size Semibold face while retaining label tracking.
- **Body:** regular prose uses explicit leading and tracking from the body role.
- **Helper:** regular secondary instructions, elapsed time, version, and paths use the helper role. Long filenames and footer paths truncate within their available width; full paths remain available through input, hover text, and native Browse dialogs.
- **Version metadata:** the header pairs explicitly labeled App and Game versions in the helper role. Game comes from the embedded protocol asset lock; hover text distinguishes the targeted version from the installed client.
- **Transcript:** the log role uses Consolas with font-measured rows at least 20 logical points high and a separate 3-point gap. Text is vertically centered in each row; rows are not a fixed CSS line-height.

Prose and helper measure follows the available native column width rather than a fixed character limit. Long diagnostic lines remain unwrapped and horizontally scrollable. Title, heading, button, and label leading uses native font metrics rather than an authored line-height; only label, body, and helper tracking is explicitly changed.

**The Two Voices Rule.** Sans serves tasks and states; monospace serves the real chronological transcript.

## Layout

The default native client area is 1120×760 logical points, minimum 760×640. The header is 55 points. A 310-point setup column keeps the login prerequisite above Region and the export destination. At widths below 900 points, setup becomes a compact top strip: Region and an editable export filename share a row; one Start/Stop action and More settings share the next. The strip is 150 points high, or 190 when diagnostic recording is enabled so its Turn off action remains visible. Compact essentials can scroll when content exceeds their space. The transcript fills the remaining area. No mode selector or saved-file input is present.

Related controls use tight gaps, with larger separation between instructions and settings. Setup and output retain their distinct insets. More settings opens a 360-point anchored popup, constrained to the viewport width, with solid resting scrollbars and pinned Restore defaults / Done controls. Transcript header and footer reserve their own space. Virtualized log scrolling is constrained to the remaining rectangle, including when that height is less than a row.

## Elevation & Depth

Flat surfaces and understated seams establish hierarchy. No decorative glow, texture, or artificial material. Standard native window chrome and egui control states retain their expected behavior.

## Shapes

Primary actions have subtly rounded corners. Inputs, selects, checkboxes, collapsible settings, and scrollbars follow the existing egui control vocabulary. No ornamental badges or custom window frame.

## Components

The sidecar's HTML/CSS snippets are self-contained illustrative previews for the design panel, not shipping components. Browser hover, focus, borders, and line-height approximate the native egui vocabulary; source-defined egui states remain authoritative.

### Actions

One stable 40-point action changes from Start capture (or Start new capture) to Stop capture, then a disabled Stopping state. Blue identifies the start operation; the active stop control uses the neutral field surface. Capture settings disable while a worker is active. Closing an active window requests cancellation and waits for cleanup.

### Paths

Dark editable destination fields pair with native Browse dialogs. The wide layout shows the full path and a truncated basename helper; the compact layout edits the basename directly while preserving its parent folder, with the full path on hover. Browse width is measured from the button font. Empty paths, folders used as filenames, invalid destinations, and conflicting outputs surface actionable messages before capture. Diagnostic recordings automatically choose a new numbered filename when the configured file exists, preserving prior recordings. A visible recording-on note offers Turn off outside the popup. Native Windows file dialogs follow the operating system theme.

### App Icon

An original geometric Z sits inside a drive-disc ring on a rounded graphite square.
`resources/app-icon.svg` is the source; `resources/app-icon.png` and multi-resolution
`resources/app-icon.ico` carry the existing palette into the native window, taskbar,
Explorer, and shortcuts. The mark uses no external game art or font glyphs.


### Transcript

Timestamped real logs remain the primary work area. Structured capture snapshots supply plain-language login, collection, and export status without parsing log text; received inventory sections show actual counts and missing sections say waiting. Horizontal scrolling preserves long lines. Auto-scroll, Copy log, and Clear view apply to retained output; Clear never deletes files. The view retains up to 2000 lines; skipped display events are reported independently of the saved log. The footer provides Log folder and a single-line path with the full destination on hover.

### Results

Display actual exported inventory counts, partial/cancelled notices, skipped-item totals, saved basename, and Open export folder only when the current run confirms a saved export. Use Export saved with notes for omissions or a user-stopped result, and Partial export saved when an inventory section is missing. Existing files are not success evidence. Success uses the pale green state color alongside explicit text; warnings retain the existing amber treatment.

## Do's and Don'ts

- **Do** preserve native keyboard focus, file pickers, DPI scaling, and window controls.
- **Do** keep the transcript clipped between its header and footer.
- **Do** expose selected filenames and text-labeled status.
- **Do** keep all app-owned surfaces dark; use pale text for contrast, not light backgrounds.
- **Don't** replace actual output with synthetic terminal decoration.
- **Don't** let a previous export imply that a failed current run succeeded.
- **Don't** make color the only indication of warnings or failure.
