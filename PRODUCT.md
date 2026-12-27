# Product

<!-- impeccable:product-schema 1 -->

## Platform

Windows 10 and 11. ZZZ-Fetcher is a standalone native Rust executable with embedded game and protocol assets.

## Users

Zenless Zone Zero players exporting their Drive Discs, Agents and W-Engines to Zenless Optimizer.

## Product Purpose

Capture game traffic, recover the session key and deliver the inventory to Zenless Optimizer through a ZOD JSON file or Live Import.

## Operating Context

Double-click the executable and approve the Windows administrator prompt for PktMon. Start capture before game login, either manually or with the saved **Start capture when the app opens** setting. The walkthrough, capture board and console guide players through login and show inventory progress. All three sections arrive during login without opening inventory screens.

File mode stops automatically once all sections arrive. A partial export includes a warning. Players can use **Settings → Upload** in Zenless Optimizer to import the JSON, including as a fallback when Live Import cannot verify the account.

## Live Import

### Starting a run

Players opt in with the saved desktop toggle or `--live-import` (optional `--live-port`). The [hosted optimizer](https://hiranaka99.github.io/zzz-optimizer/) connects automatically when enabled. Both apps show connection status. Each [allowed site](docs/live-import-contract.md#1-endpoint-transport-and-origins) has its own browser storage and account links. Players can save sites in **Extra Zenless Optimizer sites** or add them for one launch with `--allow-origin`.

### Importing during play

The player reviews the first import and links the verified account to a database slot. Live Import tracks progression, equipment changes and dismantling. The optimizer’s [Mirror game gear](https://github.com/hiranaka99/zzz-optimizer/blob/master/docs/live-import.md#link-once-and-mirror-game-gear) option is an exception to [ADR 0003](docs/adr/0003-preserve-local-work-during-live-import.md). With mirroring enabled, the optimizer can remove unmatched local gear at first import and on later updates.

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

Use the visible name ZZZ-Fetcher and accurate game and optimizer terminology. Preserve the [original Z-in-drive-disc icon and fully dark interface](DESIGN.md), native Windows controls and legible diagnostic output.

## Evidence on Hand

[README.md](README.md) documents capture, export and limitations. [The fixture generator](xtask/src/generate_fixture.rs) supplies synthetic data for [the inventory fixture](tests/fixtures/inventory.json). The [icon metadata](resources/app-icon.ico.json) records the source and exports.

## Product Principles

- Double-click startup must lead to a usable window without requiring PowerShell.
- Live output must expose real progress and errors.
- Keep the capture pipeline and export safety unchanged.
- Make privileged operation explicit through the standard Windows prompt.
