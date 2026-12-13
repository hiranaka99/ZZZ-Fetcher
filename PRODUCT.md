# Product

<!-- impeccable:product-schema 1 -->

## Platform

Windows desktop. This is a native Rust executable, not a web or mobile app.

## Users

Zenless Zone Zero players exporting their drive discs, agents, and W-Engines to Zenless Optimizer.

## Product Purpose

Capture game traffic, recover the login/session keys, and either write optimizer-compatible ZOD JSON (importable through Zenless Optimizer's Settings → Upload) or stream verified Live Import snapshots and incremental updates to local Zenless Optimizer (`http://localhost:4200` or `http://localhost:4300`) over `ws://127.0.0.1:23314/ws`.

## Operating Context

Double-click the standalone executable and approve the Windows administrator prompt for PktMon. Start live capture before game login; the game sends the initial inventory during login without needing to open inventory screens. In file mode, capture auto-stops once all sections arrive. In opt-in Live Import mode, capture continues through gameplay updates until Stop, window close, or Ctrl+C. The app supports live capture only; saved ETL processing and recording replay are removed at the user's request.

## Capabilities and Constraints

- Windows 10/11; Rust; embedded game/protocol assets.
- A desktop UI with capture controls, Live Import toggle/status, and terminal-like live output is requested. PowerShell is not needed to launch the app.
- Preserve live-capture command-line options (including `--live-import` and `--live-port`) and the existing decode/export pipeline. No saved-file input modes.
- Single-tab lease across `http://localhost:4200` and `http://localhost:4300`; closing or disconnecting the browser leaves capture running so a returning tab can resync from the latest snapshot, while game capture gaps require a fresh login.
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
