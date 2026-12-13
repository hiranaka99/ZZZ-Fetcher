# Product

<!-- impeccable:product-schema 1 -->

## Platform

Windows desktop. This is a native Rust executable, not a web or mobile app.

## Users

Zenless Zone Zero players exporting their drive discs, agents, and W-Engines to Zenless Optimizer.

## Product Purpose

Capture game traffic, recover the login/session keys, and write optimizer-compatible ZOD JSON. A successful export is importable through Zenless Optimizer's Settings → Upload.

## Operating Context

Double-click the standalone executable and approve the Windows administrator prompt for PktMon. Start capture before logging into the game. The game sends the initial inventory during login, so players can leave the inventory screens closed. The app supports live capture only. Saved ETL processing and recording replay were removed at the user's request.

## Planned Live Import

### Starting a run

Players opt in with a desktop toggle or an equivalent CLI flag and explicitly start each run before logging in. The walkthrough, capture board and console should ask the player to log in, then show inventory progress without prompting them to open inventory screens.

The [Zenless Optimizer fork](https://github.com/hiranaka99/zzz-optimizer) remembers whether the player enabled Live Import and connects automatically when enabled. The first release supports only the local development site at `http://localhost:4200` and the local preview at `http://localhost:4300`. Each has its own browser storage and account links. Both apps show connection status.

### Importing during play

Login supplies the starting inventory of Drive Discs, W-Engines and Agents. The player reviews the first import and links the verified account to a database slot. Live Import tracks progression, equipment changes and dismantling until the player stops capture.

Only one optimizer tab may apply Live Import updates at a time across both supported sites. Other tabs show where Live Import is active. While Live Import is enabled, disable actions that conflict with it, including equipping a planned build in the optimizer and manually importing a file into the linked slot. Players can still plan builds. Turning off Live Import restores the conflicting actions.

### Recovering and stopping

Fetcher keeps capturing if the browser closes. A late or reconnecting browser receives the current validated inventory. If Fetcher loses game data and cannot verify the current state, keep the last good inventory visible, mark it out of date and explain how to recover. Resume only after a complete, validated snapshot, which may require logging in again.

Stop, closing the Fetcher window and Ctrl+C each end the run and save one ZOD JSON backup from the current capture session's last complete, validated inventory. A new login clears the previous session's backup candidate. If the current login never supplied a valid complete inventory, leave the existing file untouched.

### Release checks

Require automated tests and a real gameplay check before declaring Live Import ready. Verify account identity across logins, distinguish identical gear, and confirm upgrades, equipment swaps and dismantling reach the optimizer without another login or file upload. Exercise incomplete inventories, reconnects, competing tabs and backup safety in automated tests.

See the decisions on [local delivery](docs/adr/0001-local-live-import.md), [account links](docs/adr/0002-link-live-import-to-a-database-slot.md), [preserving local work](docs/adr/0003-preserve-local-work-during-live-import.md) and [inventory updates](docs/adr/0004-stream-inventory-changes.md).

## Capabilities and Constraints

- Windows 10/11; Rust; embedded game/protocol assets.
- A desktop UI with capture controls and terminal-like live output is requested. PowerShell is not needed to launch the app.
- Preserve live-capture command-line options and the existing decode/export pipeline. No saved-file input modes.
- Cancellation must stop PktMon cleanly. Empty inventory must not replace an existing export. The existing file workflow still permits a partial export with a warning. Live Import backups require a complete, validated inventory.
- Protocol snapshot targets game 3.4; real-login compatibility requires the user's game capture.
- Logs and capture recordings contain local diagnostic data and are excluded from version control.

## Brand Commitments

Use the visible name ZZZ-Fetcher and accurate game/optimizer terminology. An original Z-in-drive-disc icon uses the dark workspace's graphite, blue, and pale-ink palette. Preserve the fully dark UI, native Windows controls, and legible diagnostic output.

## Evidence on Hand

README.md documents capture, export, and limitations. tests/fixtures/inventory.json and xtask/src/generate_fixture.rs provide a synthetic end-to-end recording. Existing source implements capture, decryption, export, and logging. Original app brand assets now include `resources/app-icon.svg`, its PNG and multi-resolution ICO exports, and `resources/app-icon.ico.json` provenance metadata.

## Product Principles

- Double-click startup must lead to a usable window, not a disappearing console.
- Live output must expose real progress and errors.
- Keep the capture pipeline and export safety unchanged.
- Make privileged operation explicit through the standard Windows prompt.
