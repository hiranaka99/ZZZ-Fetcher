# zzz-fetcher

Drive disc / agent / wengine fetcher for **Zenless Zone Zero**. Captures game
traffic with [PktMon](https://learn.microsoft.com/windows-server/networking/technologies/pktmon),
decrypts it with the protocol's session crypto, and exports a ZOD JSON file
importable by [zenless-optimizer](https://frzyc.github.io/zenless-optimizer/)
(Settings → Upload).

Modeled after [reliquary-archiver](https://github.com/IceDynamix/reliquary-archiver)
(HSR equivalent) and [zzz_packet_capture](https://github.com/AleXu224/zzz_packet_capture).

## how it works

1. **Capture** — PktMon (live stream or an existing `.etl` file), filtered to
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
- **Run as administrator** for live capture
- Start capture **before logging into the game**, so it includes the login
  handshake required for decryption. If already logged in, return to the login
  screen or restart the game after capture starts, then log in and open the
  drive disc / agent screens.

## executable

Download `zzz-fetcher.exe` from the
[latest GitHub release](https://github.com/hiranaka99/ZZZ-Fetcher/releases/latest)
and place it in the project folder. Release binaries are attached to releases
and are excluded from Git history.

To build it from source with Rust and the Visual Studio C++ build tools
installed, run:

```powershell
.\build.ps1
```

Cargo alone puts the executable in `target\release\zzz-fetcher.exe`;
`build.ps1` also copies it into the project folder. All game assets are embedded,
so the executable can be used on its own.

## usage

```powershell
# Live capture: starts PktMon, stops when all three data types are seen
# (plus --grace seconds), or at --timeout. Ctrl+C also stops it.
.\zzz-fetcher.exe

# Process an existing PktMon ETL file instead of capturing live:
pktmon filter add ZZZ -t UDP -p 20501
pktmon start --capture --pkt-size 0 --file-name C:\traces\zzz.etl
# Log into the game while capture is running, then:
pktmon stop
.\zzz-fetcher.exe --etl C:\traces\zzz.etl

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
you logged in. For ETL files, the default anchor is the file's last modified
time, which can be much later than login; set `--anchor` explicitly in that
case. Live capture retains the timestamp of the observed login response.

If no inventory can be exported, the app exits with an error and leaves the
output file untouched. If only part of the inventory was received, it exports
the available items and reports a warning. Run from an administrator PowerShell
window to keep errors and capture statistics visible.

The app prints progress every five seconds and appends plain-text output and
errors to `zzz-fetcher.log` (override with `--log FILE`). Progress distinguishes
receiving game packets, reassembling messages, recovering the login/session
keys, and collecting inventory.

For an idle or failed capture, record game UDP datagrams locally while logging
in (the recording filename must not already exist):

```powershell
.\zzz-fetcher.exe --record zzz-login.capture.jsonl --timeout 90 --brute-window 60
```

The recording can then be replayed without administrator access or another
game login, preserving the original packet times:

```powershell
.\zzz-fetcher.exe --replay zzz-login.capture.jsonl
```

Capture recordings and logs are excluded from Git. A changed login command ID
can be recognized by validating its RSA-encrypted key; an inventory protocol
change may still require updating the bundled assets.

## importing

Open <https://frzyc.github.io/zenless-optimizer/> → Settings → Upload and
select the exported JSON. Discs/wengines equipped on an agent get that
agent's name as their location; unowned items have an empty location.

The export is tested against Zenless Optimizer's live importer (version
`1.14.0+zo`, checked 2026-10-17). Characters include its required `specialty`
field, and unlevelled W-Engines are represented as level 1.

This does not preserve every game or optimizer setting: disc/W-Engine locks
and disc trash flags currently default to `false`, character potential defaults
to `0`, and optimizer teams, builds, and preferences are not captured. Review
these values after import. Compatibility with later optimizer versions needs
rechecking when their import rules change.

## when the game updates

Protocol field numbers, command ids, region seeds and the RSA key live in
`assets/datamine.json` (vendored from zzz_packet_capture); the nap.json XOR
table and the id→key maps (`characterIdMap.json`, `discIdMap.json`,
`wengineIdMap.json`) come from the same source and from
[frzyc/genshin-optimizer](https://github.com/frzyc/genshin-optimizer)
(`libs/zzz/dm/src/dm`). Refresh them when content or protocol changes.
The bundled protocol snapshot targets game version 3.2; see
[asset sources](assets/README.md) for its upstream revision. A synthetic test
capture verifies the decode/export path; a real game login capture is needed
to confirm compatibility with your installed game version.

## build

```powershell
.\build.ps1                 # release build and project-folder executable
cargo test --locked          # unit tests and synthetic capture regression
cargo build --release --locked # target/release/zzz-fetcher.exe only
```
