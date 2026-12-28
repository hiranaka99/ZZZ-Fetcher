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

<!-- impeccable:design-map -->
Name: ZZZ-Fetcher
Colors: primary: line #2b6ee0; secondary: amber #ffb000; tertiary: success #3ddc84; neutral: board #050506; primary: line-hover #4080ee; primary: line-pressed #215bbe; primary: on-line #f6f8ff (+21 more in the sidecar)
Fonts: Bahnschrift (title, headline, heading, board-row, action, button, label, caps); Segoe UI (body, helper); Consolas (log)
Type sizes: title 22px, headline 20px, heading 18px, board-row 19px, action 15px, button 14px, label 13px, caps 12px, body 14px, helper 13px, log 13px
Spacing: item-x 8px, item-y 7px, control-x 11px, control-y 6px, group 8px, section 12px, block 18px, rail-inset 18px, header-inset 20px, plate-inset 20px, plate-inset-compact 16px, column-gap 20px
Radius: bar 1px, control 3px, popup 4px
North Star: "Last Train Board"
Rules:
- The Live Amber Rule. Amber marks a figure that is live or a row that is being called, and nothing else.
- The Two Yellows Rule. A caveat is written in the paler notice yellow and never sits beside amber in a headline.
- The Mark And Words Rule. Every state is a drawn shape plus a word: filled disc for Arrived, half-filled ring for the stage being called, open ring for Next and Waiting, ring with a bar for Not received, cross for Failed.
- The Line Colour Rule. A stage's colour is a 4-point bar directly left of its name.
- The Three Voices Rule. Bahnschrift announces (the board, headings, labels, buttons), Segoe UI explains (prose and what the user types, picks or ticks), Consolas records (the log).
- The Named Face Rule. Every button label names the semibold Bahnschrift instance itself.
- (+2 more)
Don't:
- Don't use amber for anything that is not a live figure or the row being called.
- Don't tint a waiting row; the only amber field is the wash of an arrival.
- Don't set the notice yellow beside amber in a headline.
- Don't let colour be the only sign of a warning, a failure or an arrival.
- Don't use pixel or dot-matrix fonts, or animate rows as split flaps.
- Don't replace the real log with a styled stand-in, or wrap its lines.
- Don't let an earlier export stand in for the result of the current run.
- Don't add glow, gradients, shadows or light surfaces to the board or its surroundings.
Components (12): Buttons, Navigation, The Board (signature), Walkthrough, Log, Settings view, App icon, Primary action, Neutral button, Filename field, Header, The board
Map: resources/app-icon.svg
Map: resources/app-icon.png
Map: resources/app-icon.ico
Map: resources/app-icon.ico.json
Full: .impeccable/design-full.md (read a section when you need its detail)
