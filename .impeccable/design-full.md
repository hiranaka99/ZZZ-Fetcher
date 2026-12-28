---
name: ZZZ-Fetcher
description: A night-metro departure board for a live inventory capture, native on Windows
colors:
  board: "#050506"
  ground: "#0b0c0e"
  rail: "#16181c"
  field: "#0f1013"
  rule: "#2a2d33"
  row-rule: "#1b1d21"
  text: "#e9e6df"
  muted: "#9b978e"
  no-time: "#40444c"
  amber: "#ffb000"
  success: "#3ddc84"
  error: "#ff6259"
  warning: "#ffcb6b"
  line: "#2b6ee0"
  line-hover: "#4080ee"
  line-pressed: "#215bbe"
  on-line: "#f6f8ff"
  line-discs: "#a070f0"
  line-agents: "#27b5c4"
  line-wengines: "#e2589a"
  link: "#84b0ff"
  button: "#1c1f24"
  button-hover: "#262a31"
  button-pressed: "#1a3260"
  border: "#3a3e46"
  border-hover: "#767c88"
  well: "#343840"
  well-hover: "#424751"
typography:
  title:
    fontFamily: "Bahnschrift, Segoe UI Semibold, Segoe UI, sans-serif"
    fontSize: "22px"
    fontWeight: 700
  headline:
    fontFamily: "Bahnschrift, Segoe UI Semibold, Segoe UI, sans-serif"
    fontSize: "20px"
    fontWeight: 600
  heading:
    fontFamily: "Bahnschrift, Segoe UI Semibold, Segoe UI, sans-serif"
    fontSize: "18px"
    fontWeight: 600
  board-row:
    fontFamily: "Bahnschrift, Segoe UI, sans-serif"
    fontSize: "19px"
    fontWeight: 400
  action:
    fontFamily: "Bahnschrift, Segoe UI Semibold, Segoe UI, sans-serif"
    fontSize: "15px"
    fontWeight: 600
    letterSpacing: "0.3px"
  button:
    fontFamily: "Bahnschrift, Segoe UI Semibold, Segoe UI, sans-serif"
    fontSize: "14px"
    fontWeight: 600
  label:
    fontFamily: "Bahnschrift, Segoe UI Semibold, Segoe UI, sans-serif"
    fontSize: "13px"
    fontWeight: 600
    letterSpacing: "0.3px"
  caps:
    fontFamily: "Bahnschrift, Segoe UI Semibold, Segoe UI, sans-serif"
    fontSize: "12px"
    fontWeight: 600
    letterSpacing: "1.4px"
    fontVariation: "'wght' 600, 'wdth' 87.5"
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
  bar: "1px"
  control: "3px"
  popup: "4px"
spacing:
  item-x: "8px"
  item-y: "7px"
  control-x: "11px"
  control-y: "6px"
  group: "8px"
  section: "12px"
  block: "18px"
  rail-inset: "18px"
  header-inset: "20px"
  plate-inset: "20px"
  plate-inset-compact: "16px"
  column-gap: "20px"
components:
  header:
    backgroundColor: "{colors.rail}"
    textColor: "{colors.text}"
    typography: "{typography.title}"
    height: "52px"
    padding: "11px 20px"
  setup-rail:
    backgroundColor: "{colors.rail}"
    textColor: "{colors.text}"
    width: "272px"
    padding: "18px"
  button-primary:
    backgroundColor: "{colors.line}"
    textColor: "{colors.on-line}"
    typography: "{typography.action}"
    rounded: "{rounded.control}"
    height: "44px"
  button-primary-hover:
    backgroundColor: "{colors.line-hover}"
  button-primary-inline:
    backgroundColor: "{colors.line}"
    textColor: "{colors.on-line}"
    typography: "{typography.button}"
    rounded: "{rounded.control}"
    padding: "6px 11px"
    height: "30px"
  button-primary-active:
    backgroundColor: "{colors.line-pressed}"
  button-secondary:
    backgroundColor: "{colors.button}"
    textColor: "{colors.text}"
    typography: "{typography.button}"
    rounded: "{rounded.control}"
    padding: "6px 11px"
    height: "30px"
  button-secondary-hover:
    backgroundColor: "{colors.button-hover}"
  button-secondary-active:
    backgroundColor: "{colors.button-pressed}"
  field:
    backgroundColor: "{colors.field}"
    textColor: "{colors.text}"
    typography: "{typography.body}"
    rounded: "{rounded.control}"
    height: "30px"
  board-plate:
    backgroundColor: "{colors.board}"
    textColor: "{colors.text}"
    padding: "14px 20px 12px"
  board-row:
    textColor: "{colors.text}"
    typography: "{typography.board-row}"
    height: "34px"
  board-row-compact:
    height: "25px"
  log:
    backgroundColor: "{colors.ground}"
    textColor: "{colors.text}"
    typography: "{typography.log}"
  settings-bar:
    backgroundColor: "{colors.rail}"
    textColor: "{colors.text}"
    typography: "{typography.heading}"
    padding: "11px 20px"
  settings-view:
    backgroundColor: "{colors.ground}"
    textColor: "{colors.text}"
    padding: "18px 20px"
---

# Design System: ZZZ-Fetcher

## Overview

**Creative North Star: "Last Train Board"**

The capture is a night-metro departure board. Each real stage of the pipeline (Login, Session key, Drive Discs, Agents, W-Engines, Export) is a row on a matte black plate, and a run is watched the way a platform is watched: rows go from upcoming, to called, to arrived, each with its time and its count. The board replaces a log-first console in which progress hid in transcript lines; the real log is still there, directly underneath, in its own plain voice.

ZZZ-Fetcher is a native Windows desktop app drawn with egui. Nothing here is HTML or CSS. Every size in this file is an egui logical point that follows Windows DPI scaling and the app's zoom; the `px` strings in the frontmatter are portable representations of those points, not physical pixels and not styles the app uses. The app is dark only: it sets the dark theme on the window itself and has no light variant.

The mood is quiet, exact and nocturnal. Three near-black surfaces carry the structure, warm pale text carries the reading, and a single amber is kept for figures that are live. Controls stay native and familiar; the only authored motion is a brief amber settle on the row that has just arrived.

**Key Characteristics:**
- One board row per real capture stage, in the order the stages happen.
- Amber only for live figures and the row being called.
- Every state has a drawn mark and words; colour is never the only signal.
- One line colour per stage, always beside the stage name.
- Fixed-cell digits, so clocks, times and counts keep their columns.
- Flat, matte and square-shouldered; a real log under the board, never a styled stand-in.

## Colors

Three near-black surfaces step from the plate up to the rail, warm pale ink reads on all of them, and colour is spent only on meaning: amber for what is live, a blue service line for the next action, three section lines, and state colours that always arrive with a mark and a word.

### Primary
- **Service Line Blue** (`line`, #2b6ee0): the service's own line colour. It fills the one primary action, draws the strip beside the product name, marks the Login and Session key rows, and is the selection fill. Hover lifts it (`line-hover`), press deepens it (`line-pressed`), and its text is `on-line`.
- **Link Blue** (`link`, #84b0ff): text links on dark surfaces (How it works, Turn off, Review settings, Get the latest version) and the border of a pressed neutral control.

### Secondary
- **Departure Amber** (`amber`, #ffb000): live figures only. The header clock, the elapsed time beside the headline, arrival times in the Time column, counts, and the row being called (its mark, its status words and its dash). The only amber surface is the brief wash over a row at the moment it arrives; a waiting row is never tinted.

### Tertiary
- **Drive Disc Violet** (`line-discs`, #a070f0), **Agent Cyan** (`line-agents`, #27b5c4), **W-Engine Pink** (`line-wengines`, #e2589a): the line bar of each inventory row. The Export row's bar is the pale text colour. A line colour identifies a stage; it never reports a state.
- **Arrived Green** (`success`, #3ddc84): the filled mark and the words Arrived and Saved, and the headline of a clean saved export.
- **Failure Red** (`error`, #ff6259): the cross mark, Not saved, the failure message, validation problems and ERROR log lines.
- **Notice Yellow** (`warning`, #ffcb6b): caveats in prose. The Not received mark and words, the notes under a saved board, notices, WARN log lines and the log overflow note. It is paler than the amber on purpose.

### Neutral
- **Board Plate** (`board`, #050506): the plate behind the board, the darkest surface in the window.
- **Work Ground** (`ground`, #0b0c0e): the work area behind the log and the settings view.
- **Graphite Rail** (`rail`, #16181c): header, setup rail, compact strip, settings bar and menus.
- **Field Well** (`field`, #0f1013): text fields and other inset wells.
- **Warm Pale Ink** (`text`, #e9e6df): primary text, the text cursor, the Next mark, and the Export line bar.
- **Platform Grey** (`muted`, #9b978e): helper text, tracked capital headings, waiting rows, quiet annotations, and the time prefix of log lines.
- **Rule** (`rule`, #2a2d33) and **Row Rule** (`row-rule`, #1b1d21): the hairline above and below the log, and the fainter hairline above every board row.
- **Unlit Dash** (`no-time`, #40444c): the dash in the Time column of a stage that has not arrived.
- **Control greys** (`button`, `button-hover`, `border`, `border-hover`, `well`, `well-hover`): resting and hovered neutral buttons and their borders, and the wells of checkboxes and sliders, which are lighter than the rail so they read as controls and not as holes in it.

### Named Rules
**The Live Amber Rule.** Amber marks a figure that is live or a row that is being called, and nothing else. It is never decoration, never a warning, and never a button.

**The Two Yellows Rule.** A caveat is written in the paler notice yellow and never sits beside amber in a headline. When a saved export has caveats, the headline stays in pale ink next to the amber elapsed time; the warning mark and the yellow words live on the affected row and in the notes under the board.

**The Mark And Words Rule.** Every state is a drawn shape plus a word: filled disc for Arrived, half-filled ring for the stage being called, open ring for Next and Waiting, ring with a bar for Not received, cross for Failed. A state that could only be told apart by colour is not finished.

**The Line Colour Rule.** A stage's colour is a 4-point bar directly left of its name. It never appears without the name and never changes with state.

## Typography

**Display Font:** Bahnschrift (with Segoe UI Semibold, then Segoe UI, then egui's bundled fonts)
**Body Font:** Segoe UI (with egui's bundled proportional font)
**Label/Mono Font:** Consolas for the log (with egui's bundled monospace font)

**Character:** Bahnschrift's DIN lineage is the lettering of signage and timetables, set here without any costume: no pixel face, no flap. Segoe UI keeps instructions and field values in the voice of Windows itself, and Consolas is reserved for output that is really a log.

The fonts are read from the Windows font folder at run time (`bahnschrift.ttf`, `segoeui.ttf`, `seguisb.ttf`, `consola.ttf`); none is bundled. Bahnschrift is one variable font used as four instances: regular 400 for board rows, semibold 600 for headings, labels and buttons, bold 700 for the product name and the clock, and semibold at 87.5 width for tracked capital headings. Without Bahnschrift, each role falls back to Segoe UI, Semibold where the role asks for weight; egui's bundled fonts remain as last coverage. Weight comes from choosing a real face, never from egui's `strong`, which only changes colour. Bahnschrift's glyphs are shifted down by a tenth of the font size, because its line gap sits wholly under the baseline; that is what centres its text in rows and buttons.

### Hierarchy
- **Title** (Bahnschrift 700, 22): the product name in the header and the amber clock opposite it.
- **Headline** (Bahnschrift 600, 20; 18 in the compact layout): the run's status on the board plate, with the elapsed time beside it in the same face, and the walkthrough's title.
- **Heading** (Bahnschrift 600, 18): the title of the settings view and of each of its sections.
- **Board row** (Bahnschrift 400, 19; 16 compact): stage names, arrival times, counts and status words, and the walkthrough's step titles.
- **Action** (Bahnschrift 600, 15, tracking 0.3): the capture action.
- **Button** (Bahnschrift 600, 14): the label of every other button.
- **Label** (Bahnschrift 600, 13, tracking 0.3): field labels, each in a row 18 points high so fields in neighbouring columns stay level.
- **Caps** (Bahnschrift 600 at 87.5 width, 12, tracking 1.4, uppercase, muted): the board's column headings (Time, Stage, Count, Status) and the Log heading. A column or section heading only; never an eyebrow above a headline.
- **Body** (Segoe UI 400, 14 on a 20-point line, tracking 0.08): the guidance sentence while it is the next thing to do, field values, the select and its menu, checkbox labels, failure messages.
- **Helper** (Segoe UI 400, 13 on an 18-point line, tracking 0.08, muted): secondary instructions, folder hints, versions, the run number, paths, and the quiet annotation beside an arrived row.
- **Log** (Consolas 400, 13): the transcript only, in rows at least 20 points high with a 3-point gap.

### Named Rules
**The Three Voices Rule.** Bahnschrift announces (the board, headings, labels, buttons), Segoe UI explains (prose and what the user types, picks or ticks), Consolas records (the log). A face is never borrowed for another's job.

**The Named Face Rule.** Every button label names the semibold Bahnschrift instance itself. egui draws button text in the body face whatever its button style says, so a button that does not name its face comes out in Segoe UI; that is a defect, not a variant.

**The Fixed Cell Rule.** Digits that tick or stack (the clock, elapsed time, arrival times, counts, walkthrough step numbers) are painted one glyph at a time in cells as wide as the widest digit, because egui cannot ask a font for tabular figures. Counts are grouped in thousands with a comma.

## Layout

The window opens at 1120 × 760 and can shrink to 760 × 640. A 52-point header spans the top: a 6 × 26 blue line strip, the product name, the App and Game versions in helper text, and the local clock at the right edge. Below it, a 272-point setup rail sits left of the work area, and the work area stacks the board plate over the log.

- **Setup rail** (inset 18): Region, then the export filename with its folder underneath, then the opt-in **Live Import** checkbox and the How it works link. The capture action (44 high) and More settings (32 high) are both full width and pinned to the bottom of the rail; the fields above them scroll if the window is short.
- **Board plate** (inset 20 at the sides, 14 above, 12 below): the status headline with elapsed time, actions or the run number at the right, one guidance sentence, then the board (plus Live Import status lines or saved-run caveats underneath). The plate is as tall as its content, but always leaves 150 points under itself for the log (130 when the log is empty), with the plate's own margins counted on top of that. Only in a window too short for that does the board scroll inside the plate, behind a solid scrollbar.
- **Log area** (inset 20 at the sides, 10 above, 12 below): a 30-point controls row, a hairline, the transcript, a hairline, and the log folder footer. Header and footer keep their place however short the window is.
- **Compact layout** (window narrower than 900): the rail becomes a strip above the board (inset 16). Region and the export filename share one row, with the folder hint beside the Export file label instead of under the field; the **Live Import** toggle sits directly below; the capture action and More settings (both 36 high) and How it works share the next row. The strip is as tall as its content. Plate and log insets drop to 16, plate padding to 10 above and 8 below.
- **Board columns:** Time (76 wide), Stage (flexible), Count (84 wide, right-aligned, 20 before Status), Status (172 wide; 146 compact). The Time column and the column headings belong to the wide layout, and the Time column is dropped whenever the Stage column would be left with less than 330. Without a Time column the arrival time is appended to the status words (Arrived 21:02).

Rhythm is tight and even: 8 across and 7 down between items, 8 between a help line and the next field, 12 between fields. Prose wraps to its column; long paths lose their beginning rather than their end, and the full path is on hover.

## Elevation & Depth

Flat. Depth is tonal: the plate is the darkest surface, the work ground one step lighter, the rail and header a step lighter again, and fields sink below the rail. Hairlines separate; nothing glows, floats or carries texture. No shadow is authored anywhere. The region menu keeps egui's stock popup shadow and a 1-point border, which is the only place one surface sits over another.

The one lit effect belongs to the board: a row that has just arrived is washed in amber and settles to nothing. It is the only amber field on the plate; the row the capture is waiting on is not tinted.

### Named Rules
**The Matte Plate Rule.** The board is paint on a black plate, not a screen effect. No glow, no scanlines, no gradients, no glass.

## Shapes

Square-shouldered. Buttons, fields, the select and checkboxes share a 3-point corner; menus use 4. Board rows have no corners at all: they are full-width bands divided by a 1-point hairline along their top edge. The line bar is a 4-point upright with a 1-point corner, as tall as the row's lettering. State marks are small circles and strokes drawn by the painter (stroke 1.6; the failure cross 2.0), never glyphs from a font, so they do not depend on a typeface having a symbol. A stage with no arrival time shows an 18-point dash where the time would be.

## Components

The sidecar's HTML and CSS snippets are illustrative previews for the design panel. They are not shipping code; the Rust source is the authority for every state.

### Buttons
- **Shape:** 3-point corners, 1-point border, no shadow; controls are at least 30 high with 11 × 6 padding.
- **Primary:** filled with the service line blue, pale `on-line` text. There is one per screen and it marks the next step: Start capture when idle, Start new capture after a failure, and Open export folder once an export is saved. After a save the capture action in the rail returns to the neutral style, so blue never appears twice.
- **Capture action:** one stable control, 44 high in the rail and 36 in the compact strip, set in the action face. It reads Start capture, then Stop capture, then a disabled Stopping…; Stop is a neutral button, never blue and never red. When the form blocks a capture it is disabled and the reason is written in red beside it. A Review settings link follows the reason only when the fix is in the settings view; a problem with the export file shows its message alone, because the field is right there.
- **Hover / pressed:** primary lightens, then deepens, and gains a pale border (1 point on hover, 1.5 pressed). Neutral buttons lighten with a brighter border; pressed, they turn deep blue with a link-blue border.
- **Neutral:** graphite fill with a grey border, labelled in the button face: Browse…, More settings, Back to capture, Copy path, Copy log, Clear view, Log folder, Restore defaults, Got it. Open export folder is the same control filled blue.
- **Disabled:** drawn at 55% opacity.
- **Links:** How it works, Turn off, Review settings and Get the latest version are plain link-blue text.

### Inputs / Fields
- **Style:** a 30-high well in the field colour with 3-point corners; values in body text.
- **Filename fields:** the field edits the filename only, beside a Browse… button sized from its own label. The folder is shown underneath in helper text, cut from the left with an ellipsis when it does not fit, with the full path on hover; the folder changes through the native Windows dialog, which follows the system theme.
- **Region:** a native select, Auto-detect by default.
- **Numbers:** drag values 104 wide and left-aligned like text fields. Seconds carry an `s` suffix; a capture time limit of zero reads No limit.
- **Validation:** one sentence in red helper text that names the field and says what to do (Export needs a filename. / Export folder does not exist. Choose an existing folder. / Export and log must use different files.). It sits beside the start action; the recording's own problem appears beside its field in the settings view, and any other problem fixed there appears in that view’s bar.
- **Checkboxes:** labelled in body text, with wells lighter than the rail.
- **Focus and selection:** egui's own focus outline and a blue selection with a pale 1-point stroke; the text cursor is 1.5 points of pale ink.

### Navigation
One window, two views: the capture and the settings. More settings and Back to capture swap them instantly, under a header that never moves. Nothing opens over the window except the region menu and native file dialogs.

### The Board (signature)
Six rows, always present, always in capture order: Login, Session key, Drive Discs, Agents, W-Engines, Export.
- **Row:** 34 high at 19 points; 25 high at 16 in the compact layout. From the left: arrival time or dash, line bar, stage name, detail, count, mark, status words. Waiting rows set their name in muted grey; every other row uses pale ink.
- **The row being called:** carried by an amber dash in the Time cell, the amber half-filled mark and amber status words (Waiting for you, Reading, Saving). It has no background of its own; the sentence above the board says what to do.
- **Detail** is helper text and appears only once an export is saved: a breakdown of the section, the saved filename on Export, or how to collect a section that is missing. It never repeats the guidance. Truncated text ends with an ellipsis and appears in full on hover.
- **Statuses by run state:** idle shows Next on Login and Upcoming on the rest; a running capture shows Starting, Waiting for you, Reading, Receiving, Saving, Waiting, On Stop (during active Live Import) and Arrived; a failed run shows Not received on stages that never arrived and Not saved with a cross on Export; a saved run shows Arrived, Saved, and Not received with the bar mark on any missing section. Active Live Import runs also list the endpoint, connected browser origin, standby count and update number on one line under the board, with the allowed sites on hover, and any `OutOfDate` or `UnverifiableAccount` caveat with its mark on a second. When the game holds items this version does not know, the guidance above the board names them (three at most, then a count) and asks for an app update instead of a new login, or a standard JSON export while no newer version exists. A Get the latest version link follows it, and the caveat names the items beside its mark.
- **Results:** Drive Discs and W-Engines show their S, A and B counts, with a dash for a rank nobody holds. Agents shows how many are at Lv 60, because the bundled game data has no agent rank. Counts sit in the amber Count column, grouped in thousands.
- **Arrival:** the moment a row arrives it is washed in amber at 22% and settles to nothing over 0.9 seconds on a cubic ease-out. Nothing else on the plate is ever tinted, and nothing moves, flips or slides. When a new login advances `capture_session` during a Live Import run, arrival timestamps reset so the new login's stages arrive fresh.
- **Headline and guidance:** the status and the sentence under it are always chosen together. The sentence is body text while it is the next thing to do (during a capture and once an export is saved) and helper text otherwise. After a failure its own message, in red, takes the place of the sentence. A saved export lists skipped items and an early end as yellow sentences with the bar mark under the board; a missing section is explained on its row, and choosing Stop is never a caveat.
- **Accessibility:** each row is exposed to assistive technology as one sentence (Drive Discs: Arrived 21:03, 912. S 412 · A 380 · B 120).

### Walkthrough
On first launch the walkthrough takes the board's place on the plate: a headline and three numbered steps with one short line each, set in the board's own rows and hairlines, with muted fixed-cell numerals in a 40-point column. Got it dismisses it, and the dismissal is remembered by an empty marker file; starting a capture dismisses it too. How it works reopens it at any time when no capture is running.

### Log
The real transcript, below the board. Consolas at 13 in rows at least 20 high with a 3-point gap; long lines do not wrap and scroll sideways. The window's log writes local time as HH:MM:SS, the same clock as the board, and that leading time is drawn in muted grey; the saved log file keeps UTC. Lines are coloured by level: red for errors, notice yellow for warnings, pale ink for info, muted for the rest. Each capture begins with a muted Capture N line. The view keeps the newest 2000 lines and says so in the footer when older lines are hidden or events were skipped; the file always has everything. Copy log, Clear view and Auto-scroll sit right of the Log heading; Clear view never deletes files. The footer holds Log folder and the log's path on one truncated line. An empty log says, in one muted line, what will appear there; in a short window it is shown whole or not at all, never clipped.

### Settings view
More settings swaps everything under the header for the settings view; the setup rail, board and log return unchanged with Back to capture or Esc. Esc in a text field only ends the edit. Changes apply as they are made, so there is no Save or Done.
- **Bar** (rail, inset 20 at the sides, 16 compact, 11 above and below): Back to capture, the Settings heading, one helper sentence saying which settings outlast the app, and Restore defaults at the right edge. A blocking problem in red or a notice in yellow sits under that row. The bar stays put while the sections scroll behind a solid scrollbar.
- **Sections** (work ground, 18 above and below, a `rule` hairline between them): App, Export, Live Import, Troubleshooting. A 252-point column (192 compact) holds the heading. The fields sit beside it, at most 560 wide.
- **Fields:** App has the start and close switches. Export has the capture time limit and completion wait (disabled with a note while Live Import is on) and the export source name. Live Import has the port (default 23314). Troubleshooting has the log file and the optional diagnostic recording, which shows its filename field once ticked. Explanations are on hover; a visible helper line appears only when Live Import disables the export limits.
- **Restore defaults** resets everything in the view except where files are saved, leaves the main form alone, and is disabled when nothing differs.
- **Availability:** More settings is disabled while a capture runs, and a running capture always shows the board. When diagnostic recording is on, a note with a Turn off link stays beside the capture controls.

### App icon
An original DIN-proportioned geometric Z in warm pale ink (`text`) on a matte black plate (`board`), encircled by an open Service Line Blue (`line`) drive-disc ring with a Departure Amber (`amber`) live node at 3 o'clock, set inside a square-shouldered Graphite Rail (`rail`) tile with a `border` hairline. Flat and matte with no gradients, glow or shadows. `resources/app-icon.svg` is the source; `resources/app-icon.png` and the multi-resolution `resources/app-icon.ico` are exported from it via `cargo xtask generate-icon`, with provenance in `resources/app-icon.ico.json`. No other raster ships with the app.

## Do's and Don'ts

### Do:
- **Do** keep every app-owned surface dark, with the board plate as the darkest and the rail as the lightest.
- **Do** give every state a drawn mark and a word, and keep each stage's line bar beside its name.
- **Do** say each instruction once, in the sentence under the headline, and put background detail on hover.
- **Do** paint figures that tick or stack in fixed cells, and group counts in thousands.
- **Do** keep one blue action on screen, and let it mean the next step.
- **Do** say what to do in the row that is waiting for the user, in the board's own face.
- **Do** name the semibold Bahnschrift face on every button label.
- **Do** keep the real log under the board, with its header and footer always in place.
- **Do** take every size as a logical point, and keep native focus, file dialogs, DPI scaling and window chrome.

### Don't:
- **Don't** use amber for anything that is not a live figure or the row being called.
- **Don't** tint a waiting row; the only amber field is the wash of an arrival.
- **Don't** set the notice yellow beside amber in a headline.
- **Don't** let colour be the only sign of a warning, a failure or an arrival.
- **Don't** use pixel or dot-matrix fonts, or animate rows as split flaps.
- **Don't** replace the real log with a styled stand-in, or wrap its lines.
- **Don't** let an earlier export stand in for the result of the current run.
- **Don't** add glow, gradients, shadows or light surfaces to the board or its surroundings.
