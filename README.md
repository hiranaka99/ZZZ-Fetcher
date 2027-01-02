# ZZZ-Fetcher

Export your **Zenless Zone Zero** Agents, Drive Discs, and W-Engines to
[Zenless Companion](https://hiranaka99.github.io/zenless-companion/) in one JSON file.
Equipped items stay linked to their Agents.

**[Download ZZZ-Fetcher for Windows](https://github.com/hiranaka99/ZZZ-Fetcher/releases/latest)** · [Quick start](#export-your-inventory) · [Live Import](#live-import-optional) · [Troubleshooting](#troubleshooting) · [Changelog](CHANGELOG.md)

## Export your inventory

You’ll need **Windows 10 or 11** and **administrator access**. Download
`ZZZ-Fetcher.exe` from the [latest release](https://github.com/hiranaka99/ZZZ-Fetcher/releases/latest)
and save it in a folder you can write to. The app runs on its own without installation.

> [!IMPORTANT]
> **Start capture before you log in.** ZZZ-Fetcher needs the login exchange to
> read your inventory. If you’re already playing, return to the login screen first.

1. **Open ZZZ-Fetcher.** Double-click the executable and approve the Windows prompt.
   On first launch, read **How it works**, then select **Go to capture**.
2. **Choose where to save.** Leave **Region** on **Auto-detect**. By default,
   the app saves `zzz_export.json` beside the executable. Use **Browse…** to change it.
3. **Click Start capture.** Wait for **Ready for game login**, then log in to the game.
4. **Wait for the inventory to arrive.** The game sends your inventory during login.
   You can leave the inventory screens closed.
   Once Drive Discs, Agents, and W-Engines all show **Arrived**, the app stops
   automatically and saves your export.
5. **Import the file.** When you see **Export saved**, click **Open export folder**.
   In [Zenless Companion](https://hiranaka99.github.io/zenless-companion/), go to
   **Settings → Upload** and select the JSON file.

To skip step 3 next time, turn on **Start capture when the app opens** in the
app’s **Settings** and open the app with the game at its login screen. Turn on **Close
ZZZ-Fetcher when the game closes** too and the app stops, saves and closes once you quit the
game. To also open it automatically with the game, see
[Start and close with the game](docs/reference.md#start-and-close-with-the-game).

## Live Import (optional)

Turn on **Live Import** on the left to stream your inventory to Zenless
Companion over `ws://127.0.0.1:23314/ws`. The app remembers your choice.
The [hosted optimizer](https://hiranaka99.github.io/zenless-companion/) and local
copies at `http://localhost:4200` and `http://localhost:4300` can connect
without extra settings. For another site, open the app with
`--gui --allow-origin https://optimizer.example`.

1. **Leave the game at its login screen**, turn on **Live Import**, and click **Start capture**.
2. **Open [Zenless Companion](https://hiranaka99.github.io/zenless-companion/)**
   and enable Live Import (you can connect before or after logging into the game).
3. **Log in to the game.** Drive Discs, Agents, and W-Engines arrive automatically
   without opening inventory screens.
4. **Link your database on the first import.** In Zenless Companion, open
   **Settings → Live Import**. If you see **Review required**, check the account
   and database slot. To keep unmatched local gear, turn off **Mirror game gear**
   before choosing **Link and sync**. Use **Review inventory** for manual matching.
   **Back up, link and mirror** saves a local backup before removing gear missing
   from the game. With [mirroring](https://github.com/hiranaka99/zenless-companion/blob/master/docs/live-import.md#link-once-and-mirror-game-gear)
   enabled, later updates can also remove local gear. The optimizer remembers
   the account link for future logins.
   Check that the status says **Live**. Fetcher can tell
   when a browser connects, but only the optimizer can confirm the database link.
   While you play, the app’s log lists each change it reads, such as
   **Hugo: Lv. 1 → 10**, with or without a connected browser.
5. **Single-tab coordination.** Only one browser tab across all allowed sites
   holds the active lease at a time; extra tabs wait on standby
   and take over if the active tab disconnects or releases its lease.
6. **Browser disconnects vs. capture gaps.** Closing or refreshing the browser
   leaves capture running. The active tab can resync while Fetcher has a current
   inventory. Reconnecting cannot recover missing game data. If Live Import stays
   **Out of date**, log in to the game again to send all three sections.
   If Fetcher **needs an app update**, see [Troubleshooting](#troubleshooting).
7. **Stop capture to save a backup.** Live Import keeps running until you click
   **Stop capture**, close the window, or press Ctrl+C. Fetcher saves one ZOD JSON
   backup from the current capture session's last complete, validated snapshot.
   If that snapshot is missing or empty, Fetcher leaves any existing export untouched.
8. **Manual JSON fallback.** If an account identity cannot be verified
   (**Unverifiable account**), turn off **Live Import**, run a standard file
   export, and upload the JSON via **Settings → Upload**.

## Pull history (optional)

Turn on **Save pull history** in the app’s **Settings** to add your pulls to the saved file.
It’s off by default, and the app remembers your choice.

1. Start a capture and log in as usual.
2. Once your gear has arrived, open **Signal Search → Search History** in the game.
   The app then reads every channel, and the capture ends when that’s done.

To save without reading them, click **Stop capture**. This option contacts HoYoverse
over the internet; see [Privacy and account risk](#privacy-and-account-risk).
New pulls can take an hour to show up.

HoYoverse only lists pulls from about the last six months. Keep saving to the same
file and older pulls stay in it; later captures then only read the new ones, which
takes a few seconds. Use a separate file for each account. If a capture can’t
continue the pulls in a file, the app first copies that file to
`zzz_export-old-pulls.json`.

## What to check after import

- **Gear flags** sync from the game on version 3.4, including Drive Disc and W-Engine locks and Drive Disc discard marks. A fresh login can replace local optimizer flags with the in-game values. If a game update makes a flag unreadable, Live Import preserves its local value and the JSON backup uses `false`.
- **Agent Potential levels** sync from the game on version 3.4. If a game update makes them unreadable, Fetcher leaves them out, and Zenless Companion keeps the levels you set there.
- **Teams, builds, and preferences** aren’t included in the export.
- **Account data** reaches the optimizer through the file and Live Import: item
  and currency counts, Bangboo, signal channels with their guarantees, and your
  Inter-Knot level. Older optimizer versions ignore it. See the
  [file format](docs/reference.md#account-data-in-the-export).
- **Pull history** is included only if you [turn it on](#pull-history-optional).
- **New game content** may be missing until the app’s item data is updated.
  Check the export warnings for skipped items.

## Troubleshooting

| What you see | What to try |
| --- | --- |
| **Login** stays pending | Return to the login screen. Start a new capture and wait for the app’s login prompt before entering the game. |
| **Login** arrived but **Session key** is pending | Return to the login screen, start a new capture, then log in again. If it keeps happening, open the app with `--gui --brute-window 60` to [widen the key search](docs/reference.md#command-line). |
| The app says **No full inventory yet** | Return to the login screen and log in again. You can leave the capture running. The game doesn't send your inventory when it reconnects by itself, such as after your PC wakes from sleep or a VPN connects. |
| A section says **Not received** | Return to the login screen, start a new capture, then log in again. Stopping early can save a partial export. |
| The app can’t save a file | Choose an existing writable folder with **Browse…**. Check the **Log file** in the app’s **Settings** too. |
| Live Import says **Out of date** | Return to the login screen and log in again so a new capture session collects a fresh snapshot. |
| Live Import **needs an app update** | The game has an Agent, W-Engine or Drive Disc set this version doesn't know, often right after a game patch. Install the [latest release](https://github.com/hiranaka99/ZZZ-Fetcher/releases/latest), then start a new capture and log in again. If you already have it, wait for the next release. Until then, turn off **Live Import** and run a standard file export, which skips unknown items. |
| Fetcher is connected but gear hasn't updated | Check **Settings → Live Import** in the optimizer. Complete any pending review and select the linked database. Adding a separate copy leaves the old item in place. |
| Your **pull history** doesn’t arrive | Open **Signal Search → Search History** after the app has read your login. If nothing happens, log in to the game again and reopen it. |
| Live Import says **Unverifiable account** | Turn off **Live Import**, run a standard file export, and upload the JSON via **Settings → Upload**. |

If no inventory arrives, the app leaves any previous export untouched. Use
**Log folder** to find `zzz-fetcher.log` and check what happened during the latest run.

**Game compatibility** — The Game version in the app header identifies the
bundled data. Your installed game version may differ. See the
[game versions checked with real logins](docs/reference.md#game-updates).

## Updates

When a newer version is out, the app shows a notice. Click **Download** to get it
in your browser, close ZZZ-Fetcher, then replace the old `ZZZ-Fetcher.exe` with the
new one. Your settings are kept. To check yourself, use **Settings → Check for updates**.

## Privacy and account risk

ZZZ-Fetcher needs administrator access to use Windows Packet Monitor (PktMon).
PktMon can miss incoming game packets, so Fetcher also reads them from raw
sockets, which are built into Windows, and from Npcap if it is already installed.
No extra installation is required.
It decodes and records only packets between the game and the servers it contacts,
not those of other programs. See
[how it tells them apart](docs/reference.md#only-the-games-traffic).
It reads a copy of live game traffic locally. It sends no packets to the game
server, doesn’t read game memory, and doesn’t modify the game client.

Two features contact a server. **Check for updates automatically** is on by
default and asks GitHub for the newest version when the app opens, then once a
day. It sends nothing about you or your game, and you can turn it off in
**Settings**. **Save pull history** is off by default. When you turn it on, the
app asks HoYoverse’s website for your pulls, using the temporary access key the
game receives. The key goes only to HoYoverse, and the app never saves or logs it.

ZZZ-Fetcher is an unofficial fan tool with no affiliation with HoYoverse.
Using it may violate the game’s terms of service. Use it at your own risk.
Keep diagnostic recordings private because they can contain sensitive session data.
An export holds your inventory and account data, without your UID or player name.

## More information

[Command-line options](docs/reference.md#command-line) · [How capture works](docs/reference.md#how-capture-works) · [Build and test](docs/reference.md#build-and-test) · [Desktop previews](docs/reference.md#desktop-previews) · [Live Import contract](docs/live-import-contract.md) · [Asset maintenance](assets/README.md)

Inspired by [reliquary-archiver](https://github.com/IceDynamix/reliquary-archiver)
and [zzz_packet_capture](https://github.com/AleXu224/zzz_packet_capture).

[MIT License](LICENSE) · [Third-party notices](THIRD-PARTY-NOTICES.md)
