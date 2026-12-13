# Product

<!-- impeccable:product-schema 1 -->

## Platform

Windows desktop. This is a native Rust executable, not a web or mobile app.

## Users

Zenless Zone Zero players exporting their drive discs, agents, and W-Engines to Zenless Optimizer.

## Product Purpose

Capture game traffic, recover the login/session keys, and either write optimizer-compatible ZOD JSON (importable through Zenless Optimizer's Settings → Upload) or stream verified Live Import snapshots and incremental updates to Zenless Optimizer (local at `http://localhost:4200` or `http://localhost:4300`, or a site the player allows) over `ws://127.0.0.1:23314/ws`.

## Operating Context

Double-click the standalone executable and approve the Windows administrator prompt for PktMon. Start live capture before game login; the game sends the initial inventory during login without needing to open inventory screens. In file mode, capture auto-stops once all sections arrive. In opt-in Live Import mode, capture continues through gameplay updates until Stop, window close, or Ctrl+C. The app supports live capture only; saved ETL processing and recording replay are removed at the user's request.

## Live Import

### Starting a run

Players opt in with a desktop toggle or an equivalent CLI flag (`--live-import`, optional `--live-port`) and explicitly start each run before logging in. The walkthrough, capture board and console ask the player to log in, then show inventory progress without prompting them to open inventory screens.

The [Zenless Optimizer fork](https://github.com/hiranaka99/zzz-optimizer) remembers whether the player enabled Live Import and connects automatically when enabled. The local development site at `http://localhost:4200` and the local preview at `http://localhost:4300` are always allowed. Players can allow more sites, such as a self-hosted optimizer, with `--allow-origin`, the `ZZZ_FETCHER_ALLOW_ORIGINS` environment variable, or the Extra Zenless Optimizer sites setting. Each site has its own browser storage and account links. Both apps show connection status.

### Importing during play

Login supplies the starting inventory of Drive Discs, W-Engines and Agents. The player reviews the first import and links the verified account to a database slot. Live Import tracks progression, equipment changes and dismantling until the player stops capture.

Only one optimizer tab may apply Live Import updates at a time across both supported sites. Other tabs stay on standby and show where Live Import is active. While Live Import is enabled, disable actions that conflict with it, including equipping a planned build in the optimizer and manually importing a file into the linked slot. Players can still plan builds. Turning off Live Import restores the conflicting actions.

### Recovering and stopping

Fetcher keeps capturing if the browser closes. A late or reconnecting browser receives the current validated inventory snapshot. If Fetcher loses game data and cannot verify the current state, it keeps the last good inventory visible, marks it out of date and explains how to recover. Streaming resumes only after a complete, validated snapshot, which may require logging in again.

Stop, closing the Fetcher window and Ctrl+C each shut down PktMon and the WebSocket listener cleanly and save one ZOD JSON backup from the current capture session's last complete, validated inventory snapshot. A new login clears the previous capture session's backup candidate. If the current login never supplied a valid complete inventory or account verification failed, any existing file is left untouched.

### Release checks

Automated contract checks and workspace unit/integration tests verify account identity tracking, identical-gear IDs, incremental updates, incomplete inventories, reconnects, competing tabs, and backup safety. A real gameplay check (`#38`, see [docs/live-import-gameplay-verification.md](docs/live-import-gameplay-verification.md)) remains required before declaring Live Import ready end-to-end across both apps.

See the decisions on [local delivery](docs/adr/0001-local-live-import.md), [account links](docs/adr/0002-link-live-import-to-a-database-slot.md), [preserving local work](docs/adr/0003-preserve-local-work-during-live-import.md) and [inventory updates](docs/adr/0004-stream-inventory-changes.md).

## Capabilities and Constraints

- Windows 10/11; Rust; embedded game/protocol assets.
- A desktop UI with capture controls, Live Import toggle/status, and terminal-like live output is requested. PowerShell is not needed to launch the app.
- Preserve live-capture command-line options (including `--live-import` and `--live-port`) and the existing decode/export pipeline. No saved-file input modes.
- Single-tab lease across all allowed origins; closing or disconnecting the browser leaves capture running so a returning tab can resync from the latest snapshot, while game capture gaps require a fresh login.
- Cancellation (Stop, window close, Ctrl+C) must stop PktMon and close the WebSocket listener cleanly. In Live Import mode, exit saves one ZOD backup only from the current capture session's last complete, validated inventory snapshot; empty, incomplete, unverifiable, or failed-write runs leave any existing output untouched. Ordinary file mode keeps auto-stop and partial-export-with-warning behavior and remains the manual JSON fallback.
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
