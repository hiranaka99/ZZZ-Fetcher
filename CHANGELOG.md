# Changelog

## Unreleased

- The window remembers whether **Live Import** was on for future launches.
- New **More settings → Start capture when the app opens** starts a capture as
  soon as the window opens. Both are saved in
  `%APPDATA%\ZZZ-Fetcher\settings.json`.
- Live Import can connect from Zenless Optimizer sites other than
  `localhost:4200` and `:4300`. Add them under **More settings → Extra Zenless
  Optimizer sites**, which is saved in `%APPDATA%\ZZZ-Fetcher\settings.json`
  for future launches, or for one launch with `--allow-origin`. Each site
  must match exactly.
- Updated optimizer metadata to zzz-optimizer fork `d08dbef` (1.15.0+zo with
  3.4 content): agents Sunbringer, Kafka and Robin, the Monument of the Star and
  Bloodwing Nocturne disc sets, and W-Engines Dragonfire Mirage, Requiem
  Araneae and Iridescent Starsong are now exported instead of skipped.

## version 1.4.2

- Maintenance release with no change to capture, export, or the interface.
- Updated dependencies, including the desktop UI toolkit (egui/eframe 0.38) and
  Windows API bindings (windows-sys 0.101).
- Optimizer ID maps and export rules now come from the
  [zzz-optimizer](https://github.com/hiranaka99/zzz-optimizer) fork
  (`cdb8a63`, 1.15.0+zo) instead of upstream genshin-optimizer. The bundled data
  is byte-for-byte the same as 1.4.1.
- Internal restructuring: the protocol assets are checked once in a shared
  crate, and the capture loop is tested end to end with scripted traffic.

## version 1.4.1

- Updated protocol commands, field layouts, and XOR data for game version 3.4
  (upstream revision `f86c1876ae03b2ffe6ccd4b043a944d11c8dfb8d`).
- The optimizer bundle used for agent specialties is now fetched from the
  `gh-pages` commit that built the pinned optimizer, so asset refreshes no longer
  fail after the optimizer redeploys.
- Updated optimizer metadata to Zenless Optimizer 1.15.0+zo (game 3.3 content):
  agents Severian and Phoenix and W-Engines Candlelit Scheme, Incarcerating Grip
  and Plume of Rebirth are now exported instead of skipped. Verified with the
  live importer.
- When a new login replaces an earlier game connection, fragments left over
  from the old connection no longer keep the log saying it is waiting for
  missing KCP fragments, and their buffers are freed.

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
