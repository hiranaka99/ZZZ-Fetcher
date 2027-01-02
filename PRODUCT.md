# Product

<!-- impeccable:product-schema 1 -->

## Platform

Windows 10 and 11. ZZZ-Fetcher is a standalone native Rust executable with embedded game and protocol assets.

## Users

Zenless Zone Zero players exporting their Drive Discs, Agents and W-Engines to Zenless Companion.

## Product Purpose

Capture game traffic, recover the session key and deliver the inventory to Zenless Companion through a ZOD JSON file or Live Import.

## Operating Context

Double-click the executable and approve the Windows administrator prompt for PktMon. Start capture before game login, either manually or with the saved **Start capture when the app opens** setting. The How it works page, the capture board and the log guide players through login and show inventory progress. All three sections arrive during login without opening inventory screens.

File mode stops automatically once all sections arrive. A partial export includes a warning. Players can use **Settings → Upload** in Zenless Companion to import the JSON, including as a fallback when Live Import cannot verify the account.

## Pull history

Players opt in with **Settings → Save pull history** (saved) or `--pull-history`. It is the only feature that contacts HoYoverse. The setting says so, and nothing is requested until the player opens Search History in the game. A file capture then waits for the history, and Stop saves without it. Pulls already in the output file stay there and are not requested again. A failed request never costs the player their gear export. See [ADR 0006](docs/adr/0006-fetch-pull-history-with-the-game-access-key.md) and [ADR 0007](docs/adr/0007-keep-pulls-hoyoverse-has-forgotten.md).

## Updates

The window asks GitHub for a newer release when it opens and once a day after. A band under the menu announces it, with **Download**, **What's new** and **Dismiss**. Dismissing hides that version only. It never covers or stops a capture. Players replace the file themselves and can turn off automatic checks. See [ADR 0009](docs/adr/0009-notify-about-updates.md).

## Live Import

### Starting a run

Players opt in with the saved desktop toggle or `--live-import` (optional `--live-port`). The [hosted optimizer](https://hiranaka99.github.io/zenless-companion/) connects automatically when enabled. Both apps show connection status. Each [allowed site](docs/live-import-contract.md#1-endpoint-transport-and-origins) has its own browser storage and account links. Players can add sites for one launch with `--allow-origin`.

### Importing during play

The player reviews the first import and links the verified account to a database slot. Live Import tracks progression, equipment changes and dismantling. The optimizer’s [Mirror game gear](https://github.com/hiranaka99/zenless-companion/blob/master/docs/live-import.md#link-once-and-mirror-game-gear) option is an exception to [ADR 0003](docs/adr/0003-preserve-local-work-during-live-import.md). With mirroring enabled, the optimizer can remove unmatched local gear at first import and on later updates.

Optimizers that ask for it also get the account data and pull history of the JSON file, a few seconds after each change. See [ADR 0005](docs/adr/0005-export-account-data-beside-the-gear.md).

Only one tab across all built-in and player-configured sites may apply updates at a time. Standby tabs show where Live Import is active. Players can still plan builds. Equipping a planned build and manually importing a file into the linked slot remain disabled until Live Import is turned off.

### Recovering and stopping

Closing the browser leaves capture running. When the inventory is current, a returning active tab receives a fresh snapshot. If a capture gap prevents verification, Fetcher marks the last good inventory out of date and explains how to recover. Updates resume after all three full sections arrive again and pass validation. This may require another login.

Stop, window close and Ctrl+C shut down PktMon and the WebSocket listener. Fetcher saves one ZOD JSON backup from the current capture session’s last complete, validated inventory snapshot. A new login clears the previous backup candidate. A missing or empty snapshot, an unverifiable account or a failed write leaves any existing file untouched.

### Release checks

Automated checks cover account identity, identical gear, incremental updates, incomplete inventories, reconnects, competing tabs and backup safety. See the [dated login results](docs/reference.md#game-updates). The [real gameplay check for #38](docs/live-import-gameplay-verification.md) remains required before declaring Live Import ready end-to-end across both apps.

See the decisions on [local delivery](docs/adr/0001-local-live-import.md), [account links](docs/adr/0002-link-live-import-to-a-database-slot.md) and [inventory updates](docs/adr/0004-stream-inventory-changes.md).

## Capabilities and Constraints

- Keep the desktop capture controls, Live Import toggle and status, and terminal-style live output.
- Preserve the live-capture command-line options and decode/export pipeline. At the user’s request, the app supports live capture only, with no saved ETL input or recording replay.
- Keep diagnostic logs and recordings private. [Git ignore rules](.gitignore) may miss custom filenames.

## Brand Commitments

Use the visible name ZZZ-Fetcher and accurate game and optimizer terminology. The interface [matches Zenless Companion](DESIGN.md) and is fully dark. Keep the original Z-in-drive-disc icon, native file dialogs and window frame, and legible diagnostic output.

## Evidence on Hand

[README.md](README.md) documents capture, export and limitations. [The fixture generator](xtask/src/generate_fixture.rs) supplies synthetic data for [the inventory fixture](tests/fixtures/inventory.json). The [icon metadata](resources/app-icon.ico.json) records the source and exports.

## Product Principles

- Double-click startup must lead to a usable window without requiring PowerShell.
- Live output must expose real progress and errors.
- Keep the capture pipeline and export safety unchanged.
- Make privileged operation explicit through the standard Windows prompt.
