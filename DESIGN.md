---
name: ZZZ-Fetcher
description: The desktop half of Zenless Companion. The same dark film poster, set around one capture.
colors:
  background: "#141012"
  card: "#20171b"
  popover: "#2a2025"
  strip: "#100c0e"
  accent: "#35282e"
  border: "#45363d"
  input: "#7b6670"
  control: "#332a2e"
  control-hover: "#483b41"
  heading: "#f5ece5"
  foreground: "#eadfd8"
  muted-foreground: "#bfafac"
  primary: "#c39a6b"
  primary-foreground: "#1c1317"
  positive: "#9cb58a"
  destructive: "#d9786c"
  rank-s: "#e0a457"
  rank-a: "#c08ad0"
  rank-b: "#7fb0d2"
typography:
  display:
    fontFamily: "League Gothic, sans-serif"
    fontWeight: 400
  body:
    fontFamily: "Libre Franklin, Segoe UI, sans-serif"
    fontSize: "15px"
    lineHeight: "22px"
  helper:
    fontFamily: "Libre Franklin, Segoe UI, sans-serif"
    fontSize: "14px"
    lineHeight: "20px"
  log:
    fontFamily: "Consolas, monospace"
    fontSize: "13px"
rounded:
  sm: "4px"
  md: "6px"
  lg: "8px"
---

# Design System: ZZZ-Fetcher

## Overview

**North Star: "The One-Sheet."** ZZZ-Fetcher looks like a page of [Zenless Companion](https://github.com/hiranaka99/zenless-companion), the site it feeds. Its [`DESIGN.md`](https://github.com/hiranaka99/zenless-companion/blob/master/apps/zzz-frontend/DESIGN.md) decides the look. This file says how that look is set in a native egui window, and what is particular to a capture. When Companion's tokens in `apps/zzz-frontend/src/styles.css` change, change `src/gui/theme.rs` with them.

Sizes are egui points, which follow Windows scaling and the app's zoom. The code is in `src/gui`: `theme.rs` has the colours and fonts, `kit.rs` the controls, `board.rs` the board, and `view.rs` and `settings_view.rs` the pages.

## Colors

- **Dark only.** `background` for the page, `card` for a notice, `popover` for menus, `strip` for the band with the log.
- **Brass (`primary`) is for actions, links and focus**, never for a state. One filled brass button per view: Start capture, or Open export folder once an export is saved. Stop capture is an outline button.
- **State colours** are only for the icon: `positive` for arrived, `rank-s` for a warning, `destructive` for an error. The words beside it stay light.
- **Rank colours** are for the letters S, A and B.
- Text and controls get their colour from `theme.rs`, never from a raw value.

## Typography

- **League Gothic** is for headings, the run's status and the counts. Not below 24, and never for labels, buttons or running text.
- **Two tones.** In a line of League Gothic the fact is bright and the words around it are quiet: "**912** Drive Discs", "**Export saved** in 2:41".
- **Libre Franklin** is for everything else: 15 for body, 14 for helper text, buttons and fields, and nothing below 13. Weights are 400, 500, 600 and 700 of one variable font. A button has to name its weight with `action`, because egui sets button text in the body weight.
- **Consolas** is for the log only.
- League Gothic, Libre Franklin and the icons are part of the app, in `resources/fonts`. Segoe UI fills in glyphs that Libre Franklin lacks.
- Figures that tick or stack are painted in cells of one width (`Figures`), because egui cannot ask a font for tabular figures. Counts are grouped in thousands.
- Sentence case everywhere. No small label above a heading.

## Layout

- The window opens at 1120 × 760 and can shrink to 760 × 640. Margins are 32, and 16 below a width of 900, where text and rows are a step smaller too.
- **Menu:** the product name, Capture, How it works, then the versions and Settings at the far end. The open page has the light plate. Everything but Capture waits while a capture runs.
- **Update band:** under the menu on every page, only while a newer version is announced. Two lines on `card`, with Download, What's new and Dismiss at the far end.
- **Capture page:** the setup on the left (304 wide, 236 compact), the board on the right, and the log in a strip along the end. The capture button is at the bottom of the setup and never scrolls away. The board takes the height it needs and the log gets the rest, at least 150. In a window too short for both, the board scrolls.
- Rows with thin rules between them. Never a card in a card. A card is only for a notice.

## Components

- **Buttons** say what they do. Primary is filled, secondary has an outline, tertiary is ghost and only used in the menu and the log. Controls are 36 high.
- **Switches**, not checkboxes, for every on/off setting: the name, the switch at the right edge and below it what the setting does.
- **Icons** are from Lucide, the set Companion uses. To add one, add its glyph to `resources/fonts/LucideSubset.ttf`:
  `pyftsubset lucide.ttf --unicodes=<all codepoints in kit.rs> --output-file=LucideSubset.ttf`
- **Notices** are one message on a card, and the icon says how serious it is.
- **Focus** is a brass ring around the control, 3 wide.

### The board

Six rows, always there, in capture order: Login, Session key, Drive Discs, Agents, W-Engines, Export. The steps are plain lines. The three inventory sections are set like lines on a poster, and so is Pull history, which comes before Export when the player turned it on.

- Every state is an icon and a word: a check for Arrived and Saved, a dot in a ring for the stage the capture waits on, an open ring for Next, Upcoming and Waiting, a triangle for Not received, a cross for Not saved. The arrival time is at the right edge.
- Details appear as soon as a row has arrived and follow the inventory during Live Import: the ranks of a section or of the pulls. A saved export adds its file name, or how to collect what is missing. A rank nobody holds shows a dash. Agents show how many are at Lv. 60, because the bundled data has no Agent rank.
- A row that has just arrived is lit with `accent` for 0.9 seconds. It is the only movement besides the switches.
- Status and guidance are always chosen together. The sentence under the status says each instruction once. After a failure, a notice with the reason takes its place.
- Live Import adds the address, the connected site and the update number under the board, and a notice if the inventory is out of date or the account can't be verified.
- Assistive technology reads each row as one sentence.

### The log

The real transcript, never a stand-in. Lines don't wrap. The time and INFO are quiet, warnings and errors have their colour. The view keeps the newest 2000 lines and says when some are hidden. Clear view never deletes files. An empty log is one line high.

During Live Import it also lists what the player changes in the game, one line for each thing: "Hugo: Lv. 1 → 10". More than three new or removed items share a line with their number and ranks. Names are the English ones from the game. Lock and discard marks are left out.

### Settings

One column, at most 720 wide, with a rule and a heading for each part. Changes apply at once, so there is no Save. Esc goes back to Capture, unless it only ended a text edit. Restore defaults resets everything on the page except where files are saved.

### App icon

A geometric Z inside an open brass drive-disc ring with a pale node, on `card`. The source is `resources/app-icon.svg`. `cargo xtask generate-icon` exports the rest.

## Do's and Don'ts

- Do use the game's words: Agent, W-Engine, Drive Disc.
- Do check a change with `cargo xtask preview-ui`.
- Don't tell states apart by colour alone.
- Don't let an earlier export stand in for the result of the current run.
- Don't show Agent art. Companion has it, but the owner doesn't want it in ZZZ-Fetcher.
- Don't add glows, gradient text, glass effects or decorative icons.
- Don't show a made-up number. If a fact is unknown, leave it out.
