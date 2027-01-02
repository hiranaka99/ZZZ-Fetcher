# Changelog

## version 2.1.0

- The app now tells you when a newer version is out, with buttons to download it
  and to read what's new. It asks GitHub when it opens and once a day after. You
  replace the file yourself, and can turn the check off in **Settings**.
- Live Import pauses with **Out of date** less often. Windows Packet Monitor
  sometimes skips a packet without reporting it. Fetcher now reads a second copy
  of incoming game packets in another way that is built into Windows, so Npcap is
  no longer needed for that.
- A flood of packets on the game's port can no longer fill the memory on
  Windows 11.
- Fetcher no longer misses the first packets of a login because another program
  uses the game's port or a VPN just connected. Only an extreme flood still can.
- Fetcher ignores replies meant for another device that shares this PC's
  connection. It also stops listening to a server the game no longer writes to.
- Fetcher loads Windows Packet Monitor only from Windows' own folder. Before, a
  file with the same name next to `zzz-fetcher.exe` could run as administrator.
- If Windows ends the capture, Fetcher now stops and says so instead of waiting
  for packets that never come.
- If a login brings no full inventory within 15 seconds, the app now asks you to
  log in again. The game can reconnect without sending it, such as after your PC
  wakes from sleep.

## version 2.0.3

- Fetcher now reads only the game's own traffic. Before, a web page or another
  device on your network could send it a made-up login, which could replace your
  real one and put false gear into an export or Live Import. The game must run
  on this PC as `ZenlessZoneZero.exe`.
- Traffic made to look like many connections or very large messages can no longer
  fill the memory or stall the capture.

## version 2.0.2

- Live Import is less likely to pause and show **Out of date** after a gear
  change. Fetcher now allows up to half a second for a delayed update, such as
  a W-Engine swap, to arrive. It still processes updates that arrive in order
  immediately.
- If you stop capture while an inventory update is still missing, Fetcher now
  marks the inventory as out of date and saves the last verified inventory
  as your backup.

## version 2.0.1

- Fixed captures that read nothing after some logins. The app could settle on a
  wrong session key when several fit the game's first message. It now waits for
  the next message to tell them apart.
- Pulls in your saved file are safer. The app reads that file again just before
  replacing it, so pulls that were added during the capture are kept. A damaged
  file, or one with two different pulls under the same ID, is first copied to
  `<name>-old-pulls.json`.

## version 2.0.0

- With Live Import, the log shows what you change in the game while you play, such
  as **Hugo: Lv. 1 → 10**: levels, promotions, skills, Mindscapes, new and removed
  gear, and who equipped what.
- New look that matches the redesigned Zenless Companion: the same colours, type
  and controls. **Capture**, **How it works** and **Settings** are now
  pages in a menu at the top, and the log runs along the bottom of the window.
- **More settings** is now **Settings**. Every on/off setting is a switch, and what
  it does is written below it instead of shown on hover. **Live Import** is still
  on the capture page.
- The S, A and B ranks and the number of Agents at Lv. 60 now show during a capture,
  not only after it. With Live Import they update as you play.
- With **Save pull history** on, the board has a row for it: how many pulls arrived
  and their ranks, or that the capture is waiting for you to open Search History.
- The app icon has the new colours. The clock in the header is gone; each stage
  still shows when it arrived.
- Zenless Optimizer is now
  [Zenless Companion](https://hiranaka99.github.io/zenless-companion/). The app
  and its guide use the new name and address. The saved file and Live Import are
  unchanged, and earlier versions of the app work with the new site too.

## version 1.9.0

- New **More settings → Save pull history** setting, off by default, or
  `--pull-history` from the command line. Open **Search History** in the game
  during a capture, and the app adds your pulls to the saved file. This is the
  only feature that contacts a server: it asks HoYoverse for your pulls with the
  temporary access key the game receives, which is never saved or logged.
- Pulls already in the saved file stay there, also once HoYoverse no longer lists
  them, and later captures only read the new ones. If replacing the file would
  lose pulls, the app first copies it to `<name>-old-pulls.json`.
- The saved file now also has account data: item and currency counts, Bangboo,
  signal channels with the pulls left until a guaranteed rank, your Inter-Knot
  level and when you obtained each Agent.
- Live Import sends the account data and pull history to Zenless Optimizer
  versions that ask for them. Older versions keep syncing gear as before.

## version 1.8.0

- **More settings** now opens a settings view that fills the window instead of
  a small popup. **Back to capture** or Esc returns, and changes apply as you
  make them. **Restore defaults** now also turns off **Start capture when the
  app opens** and **Close ZZZ-Fetcher when the game closes**.
- Removed **Extra Zenless Optimizer sites** from the settings. Sites saved by an
  earlier version no longer connect. The hosted optimizer and `localhost:4200`
  and `:4300` still do; for any other site, pass `--allow-origin` at each launch.
- Removed **Session key recovery** from the settings. `--anchor` and
  `--brute-window` still work from the command line, including with `--gui`.
- Shorter on-screen text. Each instruction now appears once, and details about a
  setting show when you hover over it. A capture time limit of 0 reads **No limit**.
- The log in the window now follows the capture in plain language: login, item
  counts, Zenless Optimizer connecting or disconnecting, missing sections and the
  saved filename. The log file keeps the full technical trace.
- When the game has an Agent, W-Engine or Drive Disc set this version doesn't
  know, Live Import now names it, asks for an app update and links the latest
  version, instead of advising another login. A standard JSON export still works
  and skips those items.
- If one game update contains contradictory changes to the same item, Live Import
  pauses as **Out of date** instead of guessing, and keeps the last good inventory.
- A complete export is no longer marked as saved with notes only because you
  pressed **Stop capture**.
- The window now says when saved settings can't be read, instead of silently
  using the defaults.
- From the command line, a capture no longer starts if the export, log and
  recording point to the same file. The window already checked this.

## version 1.7.0

- Agent Potential levels now sync from the game on 3.4, in Live Import and in
  the ZOD export. Upgrades made while you play reach the optimizer live.
- Uploading an export no longer resets the Potential levels in Zenless
  Optimizer to 0. If Fetcher can't read a level, it leaves it out and the
  optimizer keeps its own.

## version 1.6.1

- Live Import now always allows the
  [hosted Zenless Optimizer](https://hiranaka99.github.io/zzz-optimizer/)
  (`https://hiranaka99.github.io`), as well as `localhost:4200` and `:4300`, so it
  connects without adding it under **More settings → Extra Zenless Optimizer
  sites**. Help text in the window and on the command line no longer says
  Live Import only works with a local optimizer.

## version 1.6.0

- New **More settings → Close ZZZ-Fetcher when the game closes** closes the app once
  Zenless Zone Zero has run and exited, stopping and saving any capture first,
  just like the close button. It is saved in
  `%APPDATA%\ZZZ-Fetcher\settings.json`. With a script that opens the app when
  the game starts (see `docs/reference.md`), the fetcher starts and closes
  with the game.

## version 1.5.0

- New opt-in **Live Import**: tick **Live Import** (or pass `--live-import`)
  and ZZZ-Fetcher keeps a connected Zenless Optimizer up to date over
  `ws://127.0.0.1:23314/ws` from game login until Stop, instead of uploading a
  file. It verifies the account, streams Drive Disc, W-Engine and Agent changes
  as you play, lets one browser tab hold the connection at a time, pauses as
  **Out of date** after a risky capture gap, and saves one ZOD JSON backup on
  Stop. Requires a Zenless Optimizer build with Live Import support, such as
  the [zzz-optimizer](https://github.com/hiranaka99/zzz-optimizer) fork.
- Live Import removes dismantled Drive Discs and W-Engine copies consumed by
  refinement as they happen on game 3.4.
- Drive Disc and W-Engine locks and Drive Disc discard marks are now read from
  the game on 3.4, in Live Import and in the ZOD export. A flag that can't be
  read still exports as `false`.
- Fixed an intermittent login decoding failure that could leave a capture with
  no usable inventory. After earlier messages fail to decode, a session key
  now needs a second confirming match before it is used.
- Late incoming packets get 150 ms to fill a gap before data is skipped. If
  Npcap is already installed, Fetcher also uses it to catch incoming game
  packets that PktMon misses.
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
- The README now starts with download and a five-step export guide; command-line
  options and build instructions moved to `docs/reference.md`. Added the MIT
  license and third-party notices.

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
