---
version: 1
slug: "src-gui-rs"
primary_target: "src/gui.rs"
related_targets: ["src/gui/view.rs","src/gui/board.rs","src/gui/kit.rs","src/gui/theme.rs","src/gui/settings_view.rs","crates/fetcher-core/src/pipeline.rs"]
---

# Desktop capture surface

Mode: Operate. Zenless Zone Zero players use this native Windows app (egui) beside the game. Keep the interface fully dark, with native controls, live capture only and a prominent, legible log.

On 2026-12-28 the user asked for a complete redesign that matches Zenless Companion. [DESIGN.md](../../DESIGN.md) replaces the earlier departure board. Keep the stage board above the log, the brief highlight on arrival and a breakdown for each inventory section. Don't simulate logs. The Agents row shows the level 60 count because the bundled data lacks Agent rarity.

Open the How it works page by itself until it has been read once. Repeat users can start capture with one click or have it start when the app opens. Start before game login. All three inventory sections arrive during login without opening inventory screens. For a file export, open the saved file’s folder and upload the JSON to Zenless Companion. Live Import continues during play.

[UI previews](../../docs/reference.md#desktop-previews) use the native renderer with synthetic data.
