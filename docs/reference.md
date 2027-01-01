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
                         # to Zenless Companion until Stop / Ctrl+C.
                         # In the window it turns Live Import on for this
                         # launch; the window otherwise remembers the switch.
--live-port 23314        # WebSocket port when --live-import is active (default 23314)
--allow-origin https://optimizer.example
                         # also let this Zenless Companion site connect for
                         # this launch (repeatable). https://hiranaka99.github.io,
                         # http://localhost:4200 and http://localhost:4300
                         # are built in.
--pull-history           # also save the pull history (see below). In the window
                         # it turns the setting on for this launch only.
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

Turn on **Settings → Close ZZZ-Fetcher when the game closes** and the window closes,
through the same stop and save as the close button, once Zenless Zone Zero
has run and exited. ZZZ-Fetcher can't start itself when the game starts, but a
small script can. This one runs at Windows sign-in and opens the app each time
`ZenlessZoneZero.exe` starts. With **Start capture when the app opens** also
on, the capture is already waiting when the game reaches its login screen.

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
`zzz-fetcher.log` (override in Settings → Troubleshooting, or with
`--log FILE`). Progress distinguishes
receiving game packets, reassembling messages, recovering the login and session
keys, and collecting inventory.

The `KCP:` log line separates incoming/outgoing messages and buffered fragments.
Fetcher processes in-order messages immediately. It allows 500 ms for late
packets to fill a gap before skipping data the game has already acknowledged.
If capture ends first or the receive buffer fills up, Fetcher checks for
gaps immediately. It discards incomplete messages. Live Import can
continue when the missing fragments belong entirely to one identified
non-inventory message. A gap that could include a login or inventory change
pauses updates until a fresh complete inventory arrives.

For an idle or failed capture, enable **Save diagnostic recording** in **More
settings** before starting. The desktop app keeps existing recordings and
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

1. **Capture** — PktMon reads UDP port `20501`, the port of the game's servers.
   PktMon can skip a packet without reporting it, so Fetcher reads incoming
   packets from Windows' raw sockets too. These see IPv4 only, and a firewall can
   hide packets from them. If Npcap is installed and available, Fetcher also reads
   the port using Npcap. The log shows which of these are active. Only the game's
   own traffic is decoded or recorded (see [below](#only-the-games-traffic)).
   Diagnostic recordings may include several copies of an incoming packet. On
   Windows 10, raw sockets also show whom the game writes to, because PktMon is
   slower there.
2. **Reassembly** — KCP stream reassembly per direction, then message framing
   (12-byte header + XORed protobuf body). A connection first seen after its
   beginning waits up to three seconds for earlier packets from another source.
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

### Only the game's traffic

Other programs and devices can use port `20501` too, and a login can be made up
from public data. So Fetcher ignores every packet unless:

- **Outgoing:** it leaves one of this PC's addresses from a port that only
  `ZenlessZoneZero.exe` holds, in the Windows session where Fetcher runs. Approving
  the administrator prompt with another account doesn't change the session. If
  Fetcher runs without a session, as some scheduled tasks do, the game may run in any.
- **Incoming:** it reaches such an address and port, and the game wrote to its
  sender from that port in the last 30 seconds. A reply that is seen first waits
  up to five seconds for that packet.

Fetcher asks Windows for the ports and addresses at most every 50 milliseconds,
and an answer stands for up to a second. The game may have opened its port after
the last answer, so a packet is only refused by an answer that is newer than
itself. Until then it waits, as does everything after it on the same port. That
takes up to two seconds if Windows gives no answer. Up to 32 MiB can wait: the last
quarter is kept for the game's own packets, and the one before it for ports with few
packets.

The game must run on this PC under its usual name. Traffic that another program
sends for it isn't read, such as from a relay tool, an Android emulator or a
virtual machine. The log names up to five programs whose traffic was ignored.

Some limits remain:

- Someone on the local network who also forges the addresses in their packets can
  still get past these checks. Their replies can also push out real ones that
  arrive before the game's first packet.
- If another program opens the game's port right after the game closed it, its
  packets can pass for up to a second.
- A flood can still lose the game's packets if it is too fast for Windows' own
  capture buffers, or fills that space before Windows answers. Log in again then.
- On Windows 10 there is no limit on the packets that wait to be checked, so a
  flood can use a lot of memory.

As a second barrier, the number of connections and the amount of data waiting for
a missing packet are limited. The connection of the current login is never dropped
to stay within them.

## Account data in the export

The JSON file has an `accountData` block next to `characters`, `discs` and
`wengines`. Live Import backups have it too. It isn't part of the ZOD format. Live
Import sends the same block to optimizers that ask for it (see
[ADR 0005](adr/0005-export-account-data-beside-the-gear.md) and the
[contract](live-import-contract.md#7-account-data)).

```json
"accountData": {
  "version": 1,
  "gameVersion": "3.4",
  "updatedAt": 1766000060,
  "interKnotLevel": 60,
  "items": [{ "id": 501, "count": 240, "recoveredAt": 1765999360 }],
  "bangboo": [{ "id": 54001, "level": 60, "promotion": 5, "rank": 2,
                "skills": [{ "type": 2, "level": 5 }], "obtainedAt": 1730000000 }],
  "channels": [{ "id": 2001, "type": 2, "scheduleId": 2001072,
                 "startsAt": 1796162400, "endsAt": 1799762399,
                 "cost": [{ "itemId": 111, "count": 1 }],
                 "featuredS": [1601], "featuredA": [1421, 1441],
                 "pullsUntilS": 71, "pullsUntilA": 4 }],
  "agents": [{ "id": 1011, "obtainedAt": 1730053051 }]
}
```

- **IDs** are the game's own, so items appear even when neither app knows them
  yet. Names are in the game's `ItemTemplateTb`. Times are Unix seconds.
- **`items`** covers everything countable: Dennies (`10`), Polychromes (`100`),
  Master Tapes (`110`), Encrypted Master Tapes (`111`), Boopons (`112`), Battery
  Charge (`501`), and the materials for Agents, skills, W-Engines and Bangboo.
  `recoveredAt` is when an item that refills over time last gained a unit.
- **`bangboo`** ranks run from 1 to 5, and `promotion` is 0-based as for Agents.
- **`channels`** are the open signal channels. `type` is 1 for the standard
  channel, 2 for Agents, 3 for W-Engines and 5 for Bangboo. `pullsUntilS` and
  `pullsUntilA` count down to the guaranteed rank. `selectedBangboo` appears on
  the Bangboo channel. The game's message doesn't show which S-Rank the next
  guarantee gives, so the file can't say either.
- **A missing key** means that part never arrived or this game version changed it.
  The log has the reason. An empty list means the account has none.
- **After a capture gap**, item and Bangboo updates pause until the game sends the
  full list again, so the counts stay correct for an earlier moment.

### Pull history

The game shows Search History on a web page, so the pulls themselves are never in
the captured traffic. The temporary access key for that page is. With **Save pull
history** or `--pull-history`, Fetcher takes the key when the player opens Search
History and requests every channel from HoYoverse: three channels side by side,
but at most four pages of 20 pulls a second. See
[ADR 0006](adr/0006-fetch-pull-history-with-the-game-access-key.md).

```json
"pullHistory": {
  "channels": [{ "type": 2, "readAt": 1766000090 }],
  "pulls": [{ "id": "1766000000000000042", "channelType": 2,
              "itemId": 1011, "rank": 3, "time": 1765992605 }]
}
```

- **`channels`** lists the channel types read without a gap: 1, 2, 3 and 5 as above,
  102 for reruns of Agent channels and 103 for reruns of W-Engine channels. `readAt`
  is when that was; later pulls aren't in the file. A type left out could not be
  read, so its pulls are unknown rather than none.
- **`pulls`** run from new to old within each channel. `id` is unique.
  `rank` is 2 for B, 3 for A and 4 for S.
- **`time`** is Unix seconds, like every time in this block. The game's list shows
  the region's server time instead: UTC+1 in Europe, UTC-5 in America and UTC+8 in
  the others, all year round.
- **New pulls** take about an hour to show up in the game's list, and so in the file.
- **Pulls already in the output file** are kept, also when HoYoverse no longer lists
  them or the option is off, and only newer ones are requested. If they're from
  another account, or so old that pulls in between may be missing, the file is first
  copied to `<name>-old-pulls.json`. See
  [ADR 0007](adr/0007-keep-pulls-hoyoverse-has-forgotten.md).
- **A file capture waits** for the history once the gear has arrived. It ends when
  the history is read, at the capture time limit, or on **Stop capture**.
- **If a request fails**, Fetcher tries up to eight times. After that it keeps the
  complete channels, says why in the log, and retries when the game receives a new
  key.
- **The key stays private.** It is held in memory, sent only to HoYoverse over
  HTTPS and never logged. A diagnostic recording does contain it in encrypted form,
  which is one more reason to keep recordings private.

## Game updates

A changed login command ID can be recognized by validating its RSA-encrypted
key. An inventory protocol change may still require updating the bundled assets.

Protocol field numbers, command IDs and region seeds live in
`assets/datamine.json`; `nap.json` provides field types and XOR constants.
The static RSA key is in `crates/fetcher-core/src/crypto/rsa.rs`. Optimizer metadata lives in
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

This builds the optional `ui-review` feature and writes 27 PNGs to
`.impeccable/review/usability` covering desktop, narrow, compact and 150% zoom
states, an open menu and the keyboard focus. Add `--offline` if Cargo dependencies are cached. Each preview uses
a temporary settings folder and a 30-second timeout.
The native renderer uses synthetic status, inventory and log lines without
starting a game capture. Screenshots can show local folder paths.
Normal release builds exclude this feature and its synthetic data.
