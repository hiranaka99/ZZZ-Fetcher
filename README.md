# ZZZ-Fetcher

Export your **Zenless Zone Zero** Agents, Drive Discs, and W-Engines to
[Zenless Optimizer](https://frzyc.github.io/zenless-optimizer/) in one JSON file.
Equipped items stay linked to their Agents.

**[Download ZZZ-Fetcher for Windows](https://github.com/hiranaka99/ZZZ-Fetcher/releases/latest)** · [Quick start](#export-your-inventory) · [Live Import](#live-import-optional) · [Troubleshooting](#troubleshooting) · [Changelog](CHANGELOG.md)

![ZZZ-Fetcher showing a saved export with sample data for 912 Drive Discs, 34 Agents, and 118 W-Engines](docs/zzz-fetcher.png)

## Export your inventory

You’ll need **Windows 10 or 11** and **administrator access**. Download
`ZZZ-Fetcher.exe` from the [latest release](https://github.com/hiranaka99/ZZZ-Fetcher/releases/latest)
and save it in a folder you can write to. The app runs on its own without installation.

> [!IMPORTANT]
> **Start capture before you log in.** ZZZ-Fetcher needs the login exchange to
> read your inventory. If you’re already playing, return to the login screen first.

1. **Open ZZZ-Fetcher.** Double-click the executable and approve the Windows prompt.
   On first launch, select **Got it** after the walkthrough.
2. **Choose where to save.** Leave **Region** on **Auto-detect**. By default,
   the app saves `zzz_export.json` beside the executable. Use **Browse…** to change it.
3. **Click Start capture.** Wait for **Ready for game login**, then log in to the game.
4. **Wait for the inventory to arrive.** The game sends your inventory during login.
   You can leave the inventory screens closed.
   Once Drive Discs, Agents, and W-Engines all show **Arrived**, the app stops
   automatically and saves your export.
5. **Import the file.** When you see **Export saved**, click **Open export folder**.
   In [Zenless Optimizer](https://frzyc.github.io/zenless-optimizer/), go to
   **Settings → Upload** and select the JSON file.

To skip step 3 next time, tick **More settings → Start capture when the app
opens** and open the app with the game at its login screen. Tick **Close
ZZZ-Fetcher when the game closes** too and the app stops, saves and closes once you quit the
game. To also open it automatically with the game, see
[Start and close with the game](docs/reference.md#start-and-close-with-the-game).

## Live Import (optional)

Tick **Live Import** in the setup panel to stream your inventory to Zenless
Optimizer over `ws://127.0.0.1:23314/ws`. The app remembers your choice.
The [hosted optimizer](https://hiranaka99.github.io/zzz-optimizer/) and local
copies at `http://localhost:4200` and `http://localhost:4300` can connect
without extra settings. For another site, save its address under
**More settings → Extra Zenless Optimizer sites** or pass
`--allow-origin https://optimizer.example` for one launch.

1. **Leave the game at its login screen**, tick **Live Import**, and click **Start capture**.
2. **Open [Zenless Optimizer](https://hiranaka99.github.io/zzz-optimizer/)**
   and enable Live Import (you can connect before or after logging into the game).
3. **Log in to the game.** Drive Discs, Agents, and W-Engines arrive automatically
   without opening inventory screens.
4. **Link your database on the first import.** In Zenless Optimizer, open
   **Settings → Live Import**. If you see **Review required**, check the account
   and database slot. Choose **Back up, link and mirror** when available to
   match gear automatically and remove website-only gear after a local backup.
   The optimizer remembers the link for future logins. On older versions,
   use **Review inventory** for manual matching.
   Check that the status says **Live**. Fetcher can tell
   when a browser connects, but only the optimizer can confirm the database link.
5. **Single-tab coordination.** Only one browser tab across all allowed sites
   holds the active lease at a time; extra tabs wait on standby
   and take over if the active tab disconnects or releases its lease.
6. **Browser disconnects vs. capture gaps.** Closing or refreshing the browser
   leaves capture running so a returning tab resyncs from the latest validated
   snapshot. If game packet loss or a validation error marks Live Import **Out of date**,
   log in to the game again so a new capture session collects a fresh snapshot.
   If it says it **needs an app update** instead, logging in again won't help: see
   [Troubleshooting](#troubleshooting).
7. **Stopping safely saves one backup.** Live Import ignores auto-stop and runs
   until you click **Stop capture**, close the window, or press Ctrl+C. On Stop,
   ZZZ-Fetcher closes the WebSocket listener cleanly and saves **one** ZOD JSON
   backup from the current capture session's last complete, validated snapshot; if no
   valid snapshot arrived in that capture session, any existing export file is left untouched.
8. **Manual JSON fallback.** If an account identity cannot be verified
   (**Unverifiable account**), turn off **Live Import**, run a standard file
   export, and upload the JSON via **Settings → Upload**.

## What to check after import

- **Gear flags** sync from the game on version 3.4, including Drive Disc and W-Engine locks and Drive Disc discard marks. A fresh login can replace local optimizer flags with the in-game values. If a game update makes a flag unreadable, Live Import preserves its local value and the JSON backup uses `false`.
- **Agent Potential levels** sync from the game on version 3.4. If a game update makes them unreadable, Fetcher leaves them out, and Zenless Optimizer keeps the levels you set there.
- **Teams, builds, and preferences** aren’t included in the export.
- **New game content** may be missing until the app’s item data is updated.
  Check the export warnings for skipped items.

## Troubleshooting

| What you see | What to try |
| --- | --- |
| **Login** stays pending | Return to the login screen. Start a new capture and wait for the app’s login prompt before entering the game. |
| **Login** arrived but **Session key** is pending | Open **More settings… → Session key recovery**, widen the search window, and retry with a fresh login. |
| A section says **Not received** | Return to the login screen, start a new capture, then log in again. Stopping early can save a partial export. |
| The app can’t save a file | Choose an existing writable folder with **Browse…**. Check the log destination under **More settings… → Log and export details** too. |
| Live Import says **Out of date** | Return to the login screen and log in again so a new capture session collects a fresh snapshot. |
| Live Import **needs an app update** | The game has an Agent, W-Engine or Drive Disc set this version doesn't know, often right after a game patch. Install the [latest release](https://github.com/hiranaka99/ZZZ-Fetcher/releases/latest), then start a new capture and log in again. If you already have it, wait for the next release. Until then, turn off **Live Import** and run a standard file export, which skips unknown items. |
| Fetcher is connected but gear hasn't updated | Check **Settings → Live Import** in the optimizer. Complete any pending review and select the linked database. Adding a separate copy leaves the old item in place. |
| Live Import says **Unverifiable account** | Turn off **Live Import**, run a standard file export, and upload the JSON via **Settings → Upload**. |

If no inventory arrives, the app leaves any previous export untouched. Use
**Log folder** to find `zzz-fetcher.log` and check what happened during the latest run.

**Game compatibility** — The bundled data targets game version 3.4. The last
confirmed live login was on 3.3. The version in the app header refers to the
bundled data and doesn’t identify your installed game version.

## Privacy and account risk

ZZZ-Fetcher needs administrator access to use Windows Packet Monitor (PktMon).
If Npcap is already installed, Fetcher also uses it to catch incoming game
packets that PktMon can miss. No extra installation is required.
It reads a copy of live game traffic locally. It sends no packets to the game
server, doesn’t read game memory, and doesn’t modify the game client.

ZZZ-Fetcher is an unofficial fan tool with no affiliation with HoYoverse.
Using it may violate the game’s terms of service. Use it at your own risk.
Keep diagnostic recordings private because they can contain sensitive session data.

## More information

[Command-line options](docs/reference.md#command-line) · [How capture works](docs/reference.md#how-capture-works) · [Build and test](docs/reference.md#build-and-test) · [Live Import contract](docs/live-import-contract.md) · [Asset maintenance](assets/README.md)

Inspired by [reliquary-archiver](https://github.com/IceDynamix/reliquary-archiver)
and [zzz_packet_capture](https://github.com/AleXu224/zzz_packet_capture).

[MIT License](LICENSE) · [Third-party notices](THIRD-PARTY-NOTICES.md)
