# ZZZ-Fetcher reference

See the [quick start](../README.md#export-your-inventory) for desktop instructions.

## Command line

```powershell
# With no arguments, open the desktop UI:
.\ZZZ-Fetcher.exe

# Advanced console use: explicit options run without the UI.
# Ctrl+C stops live capture; --gui instead prefills the desktop controls.
.\ZZZ-Fetcher.exe --timeout 600
.\ZZZ-Fetcher.exe --live-import
.\ZZZ-Fetcher.exe --live-import --live-port 23314 -o backup.json
.\ZZZ-Fetcher.exe --gui --live-import --region Asia

# Useful flags:
--live-import            # stream verified updates over ws://127.0.0.1:<port>/ws
                         # to Zenless Optimizer until Stop / Ctrl+C.
                         # In the window it turns Live Import on for this
                         # launch; the window otherwise remembers the switch.
--live-port 23314        # WebSocket port when --live-import is active (default 23314)
--allow-origin https://optimizer.example
                         # also let this Zenless Optimizer site connect for
                         # this launch (repeatable). https://hiranaka99.github.io,
                         # http://localhost:4200 and http://localhost:4300
                         # are built in. Sites saved under More settings →
                         # Extra Zenless Optimizer sites apply to every launch.
--region Asia            # only accept this region's initial pad
                         # (Europe, America, Asia, TW,HK,MO)
                         # The login token response is required in every region.
--anchor "2026-08-31 20:15:00"   # brute-force anchor for session-key
                                 # derivation (unix seconds, RFC3339, or
                                 # local date-time); defaults to capture time
--brute-window 30        # ±seconds around the anchor to try (default 10)
-o out.json              # output file (default zzz_export.json)
```

### Start and close with the game

Tick **More settings → Close ZZZ-Fetcher when the game closes** and the window closes,
through the same stop and save as the close button, once Zenless Zone Zero
has run and exited. ZZZ-Fetcher can't start itself when the game starts, but a
small script can. This one runs at Windows sign-in and opens the app each time
`ZenlessZoneZero.exe` starts. With **Start capture when the app opens** also
ticked, the capture is already waiting when the game reaches its login screen.

```powershell
# zzz-fetcher-with-game.ps1: adjust the path, then start it at sign-in, e.g.
# from a shortcut in shell:startup to
#   powershell -NoProfile -WindowStyle Hidden -ExecutionPolicy Bypass -File <this script>
$Fetcher = "C:\Tools\ZZZ-Fetcher\ZZZ-Fetcher.exe"
$gameUp = $false
while ($true) {
    Start-Sleep -Seconds 2
    $isUp = @(Get-Process -Name ZenlessZoneZero -ErrorAction SilentlyContinue).Count -gt 0
    if ($isUp -and -not $gameUp -and
        -not (Get-Process -Name ZZZ-Fetcher -ErrorAction SilentlyContinue)) {
        Start-Process -FilePath $Fetcher
    }
    $gameUp = $isUp
}
```

Windows asks for administrator approval each time the app opens, unless
the script itself runs elevated (for example as a Task Scheduler task with
**Run with highest privileges**).

If the session pad is not derived within the brute-force window, inventory
cannot be decoded — widen `--brute-window` or pin `--anchor` to roughly when
you logged in. Live capture uses the timestamp of the observed login response.

If no inventory can be exported, the desktop UI reports an error and leaves the
output file untouched; command-line mode returns a failing exit code. In standard
file mode, if only part of the inventory was received, the app exports the
available items and reports a warning.

In **Live Import** mode (`--live-import`), capture ignores file-mode auto-stop
and time limits and keeps running until **Stop capture**, closing the window,
or pressing Ctrl+C. On exit it closes the WebSocket listener cleanly and saves
one ZOD JSON backup from the current capture session's last complete, validated
inventory snapshot. If that snapshot is missing or empty, or account identity
could not be verified, any existing output file is left untouched.
To fall back manually, omit `--live-import` and run
a standard file export, then upload via Settings → Upload. The log and capture
statistics remain visible in the desktop window.

Exports replace the destination only after the complete JSON has been written.
Capture failures can still export validated inventory received before the error,
but return a failing exit code. A new validated login resets session keys,
buffered messages, inventory, and the completion grace period together.

The app reports progress every five seconds in the live-output pane (or terminal
in command-line mode) and appends plain-text output and errors to
`zzz-fetcher.log` (override in More settings → Log and export details, or with
`--log FILE`). Progress distinguishes
receiving game packets, reassembling messages, recovering the login and session
keys, and collecting inventory.

The `KCP:` log line separates incoming/outgoing messages and buffered fragments.
Fetcher gives late packets 150 ms to fill a gap before skipping data the game
has already acknowledged. It discards incomplete messages. Live Import can
continue when the missing fragments belong entirely to one identified
non-inventory message. A gap that could include a login or inventory change
pauses updates until a fresh complete inventory arrives.

For an idle or failed capture, enable **Save diagnostic recording** in **More
settings…** before starting. The desktop app keeps existing recordings and
chooses a free numbered filename, such as `zzz-capture-2.jsonl`. A recording-on
note beside the capture controls offers **Turn off** without reopening settings.
Choose a filename in an existing folder; folder-only destinations are rejected.

Console use requires a recording filename that does not already exist:

```powershell
.\ZZZ-Fetcher.exe --record zzz-login.capture.jsonl --timeout 90 --brute-window 60
```

Recordings are for troubleshooting only. The app cannot import or replay them.
Keep recordings and logs private. They can contain sensitive session data.
The [Git ignore rules](../.gitignore) cover `*.log`, `zzz-capture*.jsonl`,
`*.capture.jsonl` and numbered variants such as `zzz-login.capture-2.jsonl`.
Custom names such as `example.jsonl` may still appear in Git. Save them outside
the repository and use only synthetic data for test fixtures.

## How capture works

1. **Capture** — PktMon reads the game's UDP port `20501`. If Npcap is
   installed and available, Fetcher also listens for incoming packets from
   that port using Npcap. The log shows when this extra capture is active.
   Diagnostic recordings may include both copies of a packet.
2. **Reassembly** — KCP stream reassembly per direction, then message framing
   (12-byte header + XORed protobuf body).
3. **Crypto** — the server's random key arrives RSA-encrypted in
   `PlayerGetTokenScRsp` (static client keypair); each region seeds an initial
   pad from it (`std::mt19937_64`, 4096 bytes). The session pad is derived by
   brute-forcing the session-key time offset around the capture anchor.
4. **Extraction** — `GetEquipDataScRsp` (discs), `GetWeaponDataScRsp`
   (wengines), `GetAvatarDataScRsp` (agents + equipped discs/wengines), plus
   `PlayerSyncScNotify` incremental updates during play. All three initial
   sections arrive during login without opening inventory screens.
5. **Export & Live Import** — game ids mapped to zenless-optimizer keys via
   vendored datamine maps; either ZOD JSON written in file mode or verified
   snapshots/deltas streamed over `ws://127.0.0.1:23314/ws` in opt-in Live
   Import mode (see [Live Import contract](live-import-contract.md) and
   [gameplay verification](live-import-gameplay-verification.md)).

## Game updates

A changed login command ID can be recognized by validating its RSA-encrypted
key. An inventory protocol change may still require updating the bundled assets.

Protocol field numbers, command IDs and region seeds live in
`assets/datamine.json`; `nap.json` provides field types and XOR constants.
The static RSA key is in `src/crypto/rsa.rs`. Optimizer metadata lives in
`characterMap.json`, `discIdMap.json`, and `wengineIdMap.json`.
`assets/lock.json` pins their sources and checksums. See
[asset maintenance](../assets/README.md) for reproducible refresh commands.
The bundled protocol snapshot targets game version 3.4; see
[asset sources](../assets/README.md) for its upstream revision. Synthetic captures
verify the decode/export path. A real desktop login on 2026-11-02 confirmed all
three inventory responses on game 3.3 with no reported capture-buffer loss; the
3.4 snapshot was confirmed with a real login on 2026-12-23.

## Build and test

Install Rust, the Visual Studio C++ build tools and the Windows SDK.
Run these commands from the repository root. Local `cargo xtask check` works
without Node.js. CI also requires Node.js to run the independent Live Import
verifier (`verify.mjs`).

```powershell
cargo xtask check                          # fmt, strict Clippy, and workspace tests
cargo xtask build                          # release build and project-folder executable
cargo test --workspace --locked            # app + xtask tests, incl. asset/fixture checks
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings  # CI lint gate
cargo build --release --locked             # target/release/zzz-fetcher.exe only
cargo xtask update-assets --check          # offline snapshot validation
cargo xtask generate-fixture --check       # independent fixture validation
cargo xtask check-live-contract            # Live Import v1 JSON Schema + Rust validator
node contracts/live-import/v1/verify.mjs   # independent JS contract verification
```

The Windows SDK resource compiler is required to embed the administrator and
DPI-awareness manifest. Tests inherit this manifest: run them from an elevated
terminal, or set `$env:__COMPAT_LAYER = 'RunAsInvoker'` only for the test process
and remove it afterward. Do not apply that override to normal live capture.

The original app icon is `resources/app-icon.svg`; committed PNG and multi-size
ICO exports provide the window/taskbar and executable icons. To regenerate them,
run `cargo xtask generate-icon`. Normal builds and app startup do not run `xtask`.

The internal Cargo package, default log filename, and export `source` identifier
remain `zzz-fetcher`; the visible application name and copied executable use
`ZZZ-Fetcher`.

The toolchain is pinned in `rust-toolchain.toml` and lint levels live in
`[workspace.lints]` in `Cargo.toml`. Export rules have regression coverage against the pinned optimizer's
slot, rarity, and substat contract. Invalid records are reported and skipped;
they are not silently clamped into plausible inventory. Documented defaults
such as an omitted W-Engine level becoming level 1 are preserved.

For an optional real importer check (uses an installed Chromium-based browser
such as Microsoft Edge, Google Chrome, or Chromium via CDP; pass `--browser` or
set `CHROME` to override):

```powershell
cargo xtask generate-fixture --check --export target/optimizer-check.json
cargo xtask check-optimizer target/optimizer-check.json
```

The browser check uses a fresh isolated profile, disables networking before
reading the export, and compares imported inventory fields for changes.

### Desktop previews

```powershell
cargo xtask preview-ui
```

This builds the optional `ui-review` feature and writes 19 PNGs to
`.impeccable/review/usability` covering desktop, narrow, compact and 150% zoom
states. Add `--offline` if Cargo dependencies are cached. Each preview uses
a temporary settings folder and a 30-second timeout.
The native renderer uses synthetic status, inventory and log lines without
starting a game capture. Screenshots can show local folder paths.
Normal release builds exclude this feature and its synthetic data.
