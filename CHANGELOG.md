# Changelog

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
