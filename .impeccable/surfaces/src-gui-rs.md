---
version: 1
slug: "src-gui-rs"
primary_target: "src/gui.rs"
related_targets: ["src/gui/view.rs","src/gui/theme.rs","src/session.rs"]
---

# Desktop capture surface

Target: src/gui.rs; related: src/gui/*.rs, src/session.rs, src/export.rs.
Mode: Operate. Windows desktop, native egui. Live capture only. The user pins a fully dark interface, native controls, and a legible real log.

Audience and job: Zenless Zone Zero players exporting inventory to Zenless Optimizer, at a gaming PC with the game open beside the window. First-timers need the order of steps; repeat users want one click and to watch the stages arrive. Success: every stage shows Arrived and an export is saved in this run.

User decisions (2026-11-25): replace the visual world; fix layout and proportions, make progress legible, give results substance; serve first-time and repeat users progressively. Results show a per-section breakdown; a first-run walkthrough appears once and can be reopened.

## Direction contract

THESIS: The capture is a night-metro departure board. Each real pipeline stage (Login, Session key, Drive Discs, Agents, W-Engines, Export) is a row that goes from Waiting to Now to Arrived with its time and count. Refuses the log-first developer console where progress hides in transcript lines.

OWN-WORLD: Matte black board plate (#050506) over a black work area (#0b0c0e), graphite rail and header (#16181c), warm pale text (#e9e6df). Amber (#ffb000) only for live figures: clock, times, counts, the current row. Green means arrived, red means failed, each with a drawn mark and words. One line colour per stage: brand blue for Login and Session key, violet Drive Discs, cyan Agents, pink W-Engines, pale Export. Bahnschrift (DIN lineage) for board, headings, labels and buttons; Segoe UI for prose; Consolas for the log. Fixed-cell digits. Square-shouldered 3-point corners.

STORY: Open the app, read the one-time walkthrough, choose region and export file, start capture at the game's login screen, log in, open the three inventory screens while rows arrive, then open the export folder and upload to the optimizer.

FIRST VIEWPORT: 1120x760. A 52-point header with a blue line strip, ZZZ-Fetcher, App/Game versions and an amber clock. A 272-point rail holds Region, export file, help, then Start/Stop (44 points, blue when idle) and More settings at the bottom. The work area stacks the board plate (status headline with elapsed time, one guidance sentence, then Time / Stage / Count / Status rows) over the real log with its Copy, Clear and Auto-scroll controls and log-folder footer. Below 900 points the rail becomes a top strip and the board drops its Time column.

FORM: Last Train Board, candidate 1 of 7 on the ordered list, chosen by the user as the pick card over the rolled direction (seed:41c1abc47b052b28). Signature move: the stage board itself, with a brief amber settle when a row arrives. No pixel fonts, no flap animation, no styled stand-in for the log.

FINISH: unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance

## Unresolved

Agent rarity is not in the bundled game data; the Agents row reports how many are at level 60 instead of a rarity split.
