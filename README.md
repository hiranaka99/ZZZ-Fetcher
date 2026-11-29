# ZZZ-Fetcher

Drive disc / agent / wengine fetcher for **Zenless Zone Zero**. Captures game
traffic with [PktMon](https://learn.microsoft.com/windows-server/networking/technologies/pktmon),
decrypts it with the protocol's session crypto, and exports a ZOD JSON file
importable by [zenless-optimizer](https://frzyc.github.io/zenless-optimizer/)
(Settings → Upload).

Modeled after [reliquary-archiver](https://github.com/IceDynamix/reliquary-archiver)
(HSR equivalent) and [zzz_packet_capture](https://github.com/AleXu224/zzz_packet_capture).

## version 1.4.0

- New departure-board interface. Each capture stage (Login, Session key, Drive
  Discs, Agents, W-Engines, Export) has its own row that goes from Waiting to
  Arrived with its time and count; the row the capture is waiting on says what
  to do in the game.
- A saved export shows a breakdown beside each count: Drive Discs and W-Engines
  by rank, and how many Agents are at level 60. **Copy path** joins **Open
  export folder**.
- A three-step walkthrough opens on first launch and stays available under
  **How it works**.
- The setup rail edits the export filename and shows its folder; **Browse…**
  changes the folder. The log sits under the board with the same controls.
- Updated the app icon to match the night-metro departure-board palette and
  square-shouldered geometry.

## version 1.3.0

- Keep **Live output** prominent, with one stable **Start capture** / **Stop
  capture** action and optional controls in **More settings…**.
- Show plain-language live status and actual received inventory counts, then the
  saved export's counts and any partial, stopped, or skipped-item notices.
- Simplify compact windows to region, export filename, and capture actions.
  Editing the compact filename preserves its folder; **Browse…** changes the
  destination.
- Keep previous diagnostic recordings by automatically numbering repeated
  desktop captures. The visible recording-on note includes **Turn off**.
- Rename transcript controls to **Copy log** and **Auto-scroll**, and keep the
  log folder accessible in the footer.

## version 1.2.3

- Prefer network-interface capture to reduce duplicate packets and prevent
  login-burst loss seen in real desktop captures. Compatibility capture remains
  available automatically when interface selection is unsupported.
- Report native capture-buffer losses directly in the log.
- Verified all three inventory responses with a real desktop login on
  2026-11-02, with zero reported buffer loss and no reassembly gaps.
- The local `pktmon` patch and its Windows API references are documented in
  [vendor/pktmon/ZZZ-FETCHER-PATCHES.md](vendor/pktmon/ZZZ-FETCHER-PATCHES.md).

## version 1.2.2

- Fixed a capture reassembly stall: a missed KCP segment no longer blocks all
  later inventory responses once the game has acknowledged receiving it.
- Discards damaged fragmented messages during recovery, preserves message
  direction, and reports buffered fragments and recovered capture gaps.
- Bundled 3.3 protocol files match upstream revision
  `296ab5723cbe552d16388e1da1abfd239f6603b2` (checked 2026-11-02).

## version 1.2.1

- Updated protocol commands, field layouts, and XOR data for game version 3.3.
- Refreshed the synthetic capture regression and verified imports with Zenless Optimizer 1.14.2+zo.

## version 1.2

- Standalone, double-click Windows app with administrator prompt and a dark UI.
- Live capture only, with Start/Stop, region and export settings, and terminal-like output.
- Refined typography, native file pickers, copy/clear/follow controls, and a custom app icon.
- Header displays the app version and the game version targeted by bundled assets.
- Graceful capture cleanup, protected export replacement, and validated inventory records.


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
   (wengines), `GetAvatarDataScRsp` (agents + equipped discs/wengines).
5. **Export** — game ids mapped to zenless-optimizer keys via vendored
   datamine maps; ZOD JSON written.

## requirements

- Windows 10/11 (PktMon)
- The executable requests **administrator access when opened** (Windows UAC)
- Start capture **before logging into the game**, so it includes the login
  handshake required for decryption. If already logged in, return to the login
  screen or restart the game after capture starts, then log in and open the
  drive disc / agent screens.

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
**No PowerShell, Python, browser, or separate runtime is required to use it.**

1. Leave the game at its login screen.
2. Choose your region (or Auto-detect) and an export destination.
3. Click **Start capture**, then log into the game and open the inventory screens.
4. Watch the board. Each stage has a row: Login, Session key, Drive Discs,
   Agents, W-Engines and Export. Capture stops automatically after all inventory
   sections arrive, or use the same action's **Stop capture** state to finish
   early. It becomes **Start new capture** after the run.
5. After an export is saved, use **Open export folder** or **Copy path** and
   import the JSON in Zenless Optimizer → Settings → Upload.

The first launch opens a three-step walkthrough in place of the board. **Got it**
closes it for good; **How it works** brings it back.

The app supports **live capture only**. Saved ETL processing and recording replay
have been removed; there is no mode selector. The interface is dark throughout.
**More settings…** opens a scrollable popup for the capture time limit, completion
wait, and optional diagnostic recording. **Session key recovery** contains the
login time override and search window; **Log and export details** contains the
log destination and export source. **Restore defaults** resets the capture time
limit, completion wait, login-time override, search window, and export source,
and turns diagnostic recording off. Region and all file destinations are kept.
**Done** closes the popup. Capture settings disable while capturing.

The headline above the board tells you when to log in, when the login is being
read, and when inventory is arriving. A row reads **Waiting for you** with its
instruction while the capture needs something from the game, then **Arrived**
with the time and the actual count. After a save, each inventory row adds a
breakdown of the exported items (Drive Discs and W-Engines by rank, Agents at
level 60), the Export row shows the filename, and any partial, stopped, or
skipped-item notices follow the board. A section that never arrived reads **Not
received**. **Open export folder** and **Copy path** appear only after the
current run confirms a saved export. Errors stay visible in the window. Closing
during capture requests a stop and waits for capture cleanup.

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
.\ZZZ-Fetcher.exe --gui --region Asia

# Useful flags:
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
output file untouched; command-line mode returns a failing exit code. If only part
of the inventory was received, the app exports the available items and reports a
warning. The log and capture statistics remain visible in the desktop window.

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
`1.14.2+zo`, checked 2026-10-24). Characters retain the `specialty` field for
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
The bundled protocol snapshot targets game version 3.3; see
[asset sources](assets/README.md) for its upstream revision. Synthetic captures
verify the decode/export path. A real desktop login on 2026-11-02 confirmed all
three inventory responses with no reported capture-buffer loss. Later game
updates still need compatibility checks.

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
