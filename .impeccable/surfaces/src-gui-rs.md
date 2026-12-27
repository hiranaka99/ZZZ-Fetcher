---
version: 1
slug: "src-gui-rs"
primary_target: "src/gui.rs"
related_targets: ["src/gui/view.rs","src/gui/theme.rs","src/pipeline.rs"]
---

# Desktop capture surface

Mode: Operate. Zenless Zone Zero players use this native Windows app (egui) beside the game. Keep the interface fully dark, with native controls, live capture only and a prominent, legible log.

On 2026-11-25 the user chose the [Last Train Board](../../DESIGN.md) to make progress easier to read. Keep the stage board above the log, the brief amber highlight on arrival and a breakdown for each inventory section. Avoid pixel fonts, flap animation and simulated logs. The Agents row shows the level 60 count because the bundled data lacks Agent rarity.

Show the walkthrough once and let players reopen it. Repeat users can start capture with one click or have it start when the app opens. Start before game login. All three inventory sections arrive during login without opening inventory screens. For a file export, open the saved file’s folder and upload the JSON to Zenless Optimizer. Live Import continues during play.

[UI previews](../../docs/reference.md#desktop-previews) use the native renderer with synthetic data.
