# Product

<!-- impeccable:product-schema 1 -->

## Platform

Windows desktop. This is a native Rust executable, not a web or mobile app.

## Users

Zenless Zone Zero players exporting their drive discs, agents, and W-Engines to Zenless Optimizer.

## Product Purpose

Capture game traffic, recover the login/session keys, and write optimizer-compatible ZOD JSON. A successful export is importable through Zenless Optimizer's Settings → Upload.

## Operating Context

Double-click the standalone executable and approve the Windows administrator prompt for PktMon. Start live capture before game login; then log in and open the inventory screens. The app supports live capture only; saved ETL processing and recording replay are removed at the user's request.

## Capabilities and Constraints

- Windows 10/11; Rust; embedded game/protocol assets.
- A desktop UI with capture controls and terminal-like live output is requested. PowerShell is not needed to launch the app.
- Preserve live-capture command-line options and the existing decode/export pipeline. No saved-file input modes.
- Cancellation must stop PktMon cleanly. Empty inventory must not replace an existing export. Partial inventory remains exportable with a warning.
- Protocol snapshot targets game 3.3; real-login compatibility requires the user's game capture.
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
