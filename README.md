# ZZZ-Fetcher

Drive disc / agent / wengine fetcher for **Zenless Zone Zero**. Captures game
traffic with [PktMon](https://learn.microsoft.com/windows-server/networking/technologies/pktmon),
decrypts it with the protocol's session crypto, and exports a ZOD JSON file
importable by [zenless-optimizer](https://frzyc.github.io/zenless-optimizer/)
(Settings → Upload).

Modeled after [reliquary-archiver](https://github.com/IceDynamix/reliquary-archiver)
(HSR equivalent) and [zzz_packet_capture](https://github.com/AleXu224/zzz_packet_capture).

See the [changelog](CHANGELOG.md) for release history.

> [!NOTE]
> ZZZ-Fetcher is an unofficial fan tool, not affiliated with or endorsed by
> HoYoverse. It only reads a copy of the traffic between the game and its
> server: it sends no packets and doesn't modify, inject into or read the
> memory of the game client. Using it may still go against the game's terms of
> service; use it at your own risk.

Licensed under the [MIT License](LICENSE). Bundled third-party material is
listed in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

## how it works

1. **Capture** — Live PktMon stream, filtered to
   the game's UDP port `20501`.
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
   vendored datamine maps; either written as ZOD JSON in file export mode or
   streamed over `ws://127.0.0.1:23314/ws` to local Zenless Optimizer in
   opt-in Live Import mode.

## requirements

- Windows 10/11 (PktMon)
- The executable requests **administrator access when opened** (Windows UAC)
- Start capture **before logging into the game**, so it includes the login
  handshake required for decryption. If already logged in, return to the login
  screen or restart the game after capture starts, then log in — the game sends
  the initial inventory during login without needing to open inventory screens.

## executable

Download `ZZZ-Fetcher.exe` from the
[latest GitHub release](https://github.com/hiranaka99/ZZZ-Fetcher/releases/latest)
and place it in the project folder. Release binaries are attached to releases
and are excluded from Git history.

To build it from source with Rust and the Visual Studio C++ build tools
installed, run:

```powershell
cargo xtask build
```

Cargo alone puts the executable in `target\release\zzz-fetcher.exe`;
`cargo xtask build` copies it into the project folder as `ZZZ-Fetcher.exe`. Game assets and
the app icon are embedded, so the executable can be used on its own.

## desktop app

Double-click `ZZZ-Fetcher.exe` and approve the Windows administrator prompt.
**No PowerShell, Python, or separate runtime is required to use it.**

### Standard file export (default)

1. Leave the game at its login screen.
2. Choose your region (or Auto-detect) and an export destination.
3. Click **Start capture**, then log into the game. The game delivers Drive
   Discs, Agents, and W-Engines during login without needing to open inventory
   screens.
4. Watch the board. Each stage has a row: Login, Session key, Drive Discs,
   Agents, W-Engines and Export. Capture stops automatically after all inventory
   sections arrive, or use **Stop capture** to finish early.
5. After an export is saved, use **Open export folder** or **Copy path** and
   import the JSON in Zenless Optimizer → Settings → Upload.

### Live Import (opt-in)

Tick **Live Import** in the setup panel before starting a run to stream updates
directly to a local Zenless Optimizer (`http://localhost:4200` or
`http://localhost:4300`) over `ws://127.0.0.1:23314/ws`:

1. Leave the game at its login screen, check **Live Import**, and click **Start capture**.
2. Open local Zenless Optimizer (`http://localhost:4200` or `http://localhost:4300`)
   and connect Live Import. You can connect before or after logging into the game.
3. Log into the game without needing to open inventory screens. Once all three
   sections validate, the board shows Live Import as active and updates stream as
   you play.
4. **Single-tab coordination:** Only one browser tab across `localhost:4200` and
   `localhost:4300` holds the active lease at a time; extra tabs stay on standby
   and take over automatically if the active tab disconnects or releases its lease.
5. **Browser disconnect vs. game capture gaps:** Closing or refreshing the browser
   leaves capture running — reconnect any time to resync from the latest
   validated snapshot. If game packet loss or a decode/validation error marks the
   capture session **Out of date**, log into the game again so a new capture
   session collects a fresh snapshot.
6. **Safe backup on Stop / window close / Ctrl+C:** Live Import ignores auto-stop
   and time limits and runs until you click **Stop capture**, close the window,
   or press Ctrl+C. Stopping shuts down capture and the WebSocket listener
   (`1001 Going Away`), then writes **one** ZOD backup from the current capture
   session's last complete, validated snapshot. Any existing export file is left
   untouched if no valid snapshot was received in the current capture session
   (including empty captures, incomplete logins, switching from complete account A
   to incomplete account B, unverifiable logins, or failed disk writes).
7. **Manual JSON fallback:** If a game login cannot verify your account identity
   (`Unverifiable account`), Live Import will not stream or write a backup. Turn
   off **Live Import** and run a standard file export, then upload the JSON via
   Zenless Optimizer → Settings → Upload.

The first launch opens a three-step walkthrough in place of the board. **Got it**
closes it for good; **How it works** brings it back.

The app supports **live capture only**. Saved ETL processing and recording replay
have been removed; there is no mode selector. The interface is dark throughout.
**More settings…** opens a scrollable popup for the file-mode capture time limit
and completion wait (disabled when **Live Import** is checked), **Live Import
port** (default `23314`), and optional diagnostic recording. **Session key
recovery** contains the login time override and search window; **Log and export
details** contains the log destination and export source. **Restore defaults**
resets the capture time limit, completion wait, Live Import port (`23314`),
login-time override, search window, and export source, and turns diagnostic
recording off. **Live Import**, region, and all file destinations are kept.
**Done** closes the popup. Capture settings disable while capturing.

The headline above the board tells you when to log in, when the login is being
read, when inventory is arriving, and Live Import's connection, streaming,
out-of-date, or unverifiable states. Rows read **Waiting for you**, **Reading**,
or **Receiving** while the capture waits on the game, then **Arrived** with the
time and the actual count. After a save, each inventory row adds a breakdown of
the exported items (Drive Discs and W-Engines by rank, Agents at level 60), the
Export row shows the filename, and any partial, stopped, or skipped-item notices
follow the board (a clean Stop in Live Import mode saves without a caveat). A
section that never arrived reads **Not received**. **Open export folder** and
**Copy path** appear only after the current run confirms a saved export. Errors
stay visible in the window. Closing during capture requests a stop, waits for
capture and WebSocket cleanup, and saves any qualifying backup before closing.

**Copy log** copies the retained transcript, **Auto-scroll** follows new lines,
and **Clear view** clears the displayed lines while keeping saved files. The
view retains up to 2000 lines and reports hidden lines or skipped display events;
the saved log is independent. **Log folder** opens its location from the footer.

The UI uses Bahnschrift for the board, headings and buttons, Segoe UI for
instructions and Consolas for the log, all read from Windows, with Segoe UI and
bundled fallbacks if a font is unavailable. Text follows Windows DPI scaling;
Ctrl + `+` / `-` zooms the UI and Ctrl + `0` resets it. The export field edits
the filename and keeps the selected folder; the wide layout shows that folder
underneath. Hover for the full path or use **Browse…** to change folders. Long
filenames and footer paths truncate to fit their available space. Below 900
points of width the setup rail becomes a strip above the board, and a very short
window scrolls the board so the log keeps its place.

The header shows the app name and distinguishes the app version from the game
version targeted by the bundled protocol assets (`assets/lock.json`). It does not
detect your installed client.

On double-click launch, default export and log files are placed beside the
executable. Choose another destination if that folder is not writable.


## usage

```powershell
# With no arguments, open the desktop UI:
.\ZZZ-Fetcher.exe

# Advanced console use: explicit options run without the UI.
# Ctrl+C stops live capture; --gui instead prefills the desktop controls.
.\ZZZ-Fetcher.exe --timeout 600
# Live Import mode (runs continuously until Ctrl+C, then writes one ZOD backup):
.\ZZZ-Fetcher.exe --live-import
.\ZZZ-Fetcher.exe --live-import --live-port 23314 -o backup.json
.\ZZZ-Fetcher.exe --gui --live-import --region Asia

# Useful flags:
--live-import            # stream live updates to localhost:4200 / 4300 until Ctrl+C
--live-port 23314        # WebSocket port when --live-import is active (default 23314)
--region Asia            # only accept this region's initial pad
                         # (Europe, America, Asia, TW,HK,MO)
                         # The login token response is required in every region.
--anchor "2026-08-31 20:15:00"   # brute-force anchor for session-key
                                 # derivation (unix seconds, RFC3339, or
                                 # local date-time); defaults to capture time
--brute-window 30        # ±seconds around the anchor to try (default 10)
-o out.json              # output file (default zzz_export.json)
```

If the session pad is not derived within the brute-force window, inventory
cannot be decoded — widen `--brute-window` or pin `--anchor` to roughly when
you logged in. Live capture uses the timestamp of the observed login response.

If no inventory can be exported, the desktop UI reports an error and leaves the
output file untouched; command-line mode returns a failing exit code. In
standard file mode, if only part of the inventory was received, the app exports
the available items and reports a warning; if you run into an unverifiable
account or repeated Live Import gaps, turn off Live Import (`--live-import`) to
fall back to a manual JSON export and upload via Settings → Upload. In Live
Import mode, only the current capture session's last complete, validated
snapshot is saved as a ZOD backup on Stop, window close, or Ctrl+C; otherwise
the existing output file is left untouched. The log and capture statistics
remain visible in the desktop window.

Exports replace the destination only after the complete JSON has been written.
Capture failures can still export validated inventory received before the error,
but return a failing exit code. A new validated login resets session keys,
buffered messages, inventory, and the completion grace period together.

The app reports progress every five seconds in the live-output pane (or terminal
in command-line mode) and appends plain-text output and errors to
`zzz-fetcher.log` (override in More settings → Log and export details, or with
`--log FILE`). Progress distinguishes
receiving game packets, reassembling messages, recovering the login/session
keys, and collecting inventory.

The `KCP:` log line separates incoming/outgoing messages and buffered fragments.
If the capture misses a segment that the game has already received, the peer's
cumulative acknowledgement allows reassembly to continue beyond the gap.
Incomplete messages affected by a gap are discarded, not reconstructed with
missing bytes. If an inventory response was damaged, a fresh login capture may
still be necessary. Live compatibility needs confirmation with a real login.

For an idle or failed capture, enable **Save diagnostic recording** in **More
settings…** before starting. The desktop app keeps existing recordings and
chooses a free numbered filename, such as `zzz-capture-2.jsonl`. A recording-on
note beside the capture controls offers **Turn off** without reopening settings.
Choose a filename in an existing folder; folder-only destinations are rejected.

Console use requires a recording filename that does not already exist:

```powershell
.\ZZZ-Fetcher.exe --record zzz-login.capture.jsonl --timeout 90 --brute-window 60
```

Optional recordings are diagnostic output only; the app does not import or replay
them. Save them for protocol troubleshooting, and do not share account captures
without reviewing their sensitive session data.

Capture recordings and logs are excluded from Git. A changed login command ID
can be recognized by validating its RSA-encrypted key; an inventory protocol
change may still require updating the bundled assets.

## importing

Open <https://frzyc.github.io/zenless-optimizer/> → Settings → Upload and
select the exported JSON. Discs/wengines equipped on an agent get that
agent's name as their location; unowned items have an empty location.

The export is tested against Zenless Optimizer's live importer (version
`1.15.0+zo`, checked 2026-12-02). Characters retain the `specialty` field for
earlier importers; the current optimizer derives it from the character key.
Unlevelled W-Engines are represented as level 1. Items absent from the bundled
optimizer maps are skipped with warnings; new game content may need a later
optimizer metadata update before it can be imported.

This does not preserve every game or optimizer setting: disc/W-Engine locks
and disc trash flags currently default to `false`, character potential defaults
to `0`, and optimizer teams, builds, and preferences are not captured. Review
these values after import. Compatibility with later optimizer versions needs
rechecking when their import rules change.

## when the game updates

Protocol field numbers, command IDs and region seeds live in
`assets/datamine.json`; `nap.json` provides field types and XOR constants.
The static RSA key is in `src/crypto/rsa.rs`. Optimizer metadata lives in
`characterMap.json`, `discIdMap.json`, and `wengineIdMap.json`.
`assets/lock.json` pins their sources and checksums. See
[asset maintenance](assets/README.md) for reproducible refresh commands.
The bundled protocol snapshot targets game version 3.4; see
[asset sources](assets/README.md) for its upstream revision. Synthetic captures
verify the decode/export path. A real desktop login on 2026-11-02 confirmed all
three inventory responses on game 3.3 with no reported capture-buffer loss; the
3.4 snapshot has not yet been confirmed with a real login.

## build

```powershell
cargo xtask check                          # fmt, strict Clippy, and workspace tests (matches CI)
cargo xtask build                          # release build and project-folder executable
cargo test --workspace --locked            # app + xtask tests, incl. asset/fixture checks
cargo clippy --workspace --all-targets --all-features -- -D warnings  # CI lint gate
cargo build --release --locked             # target/release/zzz-fetcher.exe only
cargo xtask update-assets --check          # offline snapshot validation
cargo xtask generate-fixture --check       # independent fixture validation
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

Developer-only native UI previews use the actual renderer with synthetic status,
inventory, paths, and log lines; they do not start a game capture. Run:

```powershell
cargo xtask preview-ui
```

The task builds the optional `ui-review` feature and writes 16 PNGs to
`.impeccable/review/usability` covering desktop, narrow, compact, and 150% zoom
states. Use `--no-build` to reuse a preview build (and `--offline` when offline
with cached Cargo dependencies). Normal release builds exclude this feature and
its synthetic data. These previews verify layout and states, not live protocol
compatibility.

The Windows CI workflow runs formatting, strict Clippy, tests, and asset/fixture
checks. The toolchain is pinned in `rust-toolchain.toml` and lint levels live in
`[workspace.lints]` in `Cargo.toml`, so local runs match CI. Export rules have regression coverage against the pinned optimizer's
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
