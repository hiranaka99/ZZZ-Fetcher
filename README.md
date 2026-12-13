# ZZZ-Fetcher

Export your **Zenless Zone Zero** Agents, Drive Discs, and W-Engines to
[Zenless Optimizer](https://frzyc.github.io/zenless-optimizer/) in one JSON file.
Equipped items stay linked to their Agents.

**[Download ZZZ-Fetcher for Windows](https://github.com/hiranaka99/ZZZ-Fetcher/releases/latest)** · [Quick start](#export-your-inventory) · [Troubleshooting](#troubleshooting) · [Changelog](CHANGELOG.md)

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
   You can leave the inventory screens closed even if a row says **Waiting for you**.
   Once Drive Discs, Agents, and W-Engines all show **Arrived**, the app stops
   automatically and saves your export.
5. **Import the file.** When you see **Export saved**, click **Open export folder**.
   In [Zenless Optimizer](https://frzyc.github.io/zenless-optimizer/), go to
   **Settings → Upload** and select the JSON file.

## What to check after import

- **Drive Discs and W-Engines** import unlocked. Drive Discs also lose their trash flags.
- **Agent potential** defaults to 0. Review it in the optimizer.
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

If no inventory arrives, the app leaves any previous export untouched. Use
**Log folder** to find `zzz-fetcher.log` and check what happened during the latest run.

**Game compatibility** — The bundled data targets game version 3.4. The last
confirmed live login was on 3.3. The version in the app header refers to the
bundled data and doesn’t identify your installed game version.

## Privacy and account risk

ZZZ-Fetcher needs administrator access to use Windows Packet Monitor (PktMon).
It reads a copy of live game traffic locally. It sends no packets to the game
server, doesn’t read game memory, and doesn’t modify the game client.

ZZZ-Fetcher is an unofficial fan tool with no affiliation with HoYoverse.
Using it may violate the game’s terms of service. Use it at your own risk.
Keep diagnostic recordings private because they can contain sensitive session data.

## More information

[Command-line options](docs/reference.md#command-line) · [How capture works](docs/reference.md#how-capture-works) · [Build and test](docs/reference.md#build-and-test) · [Asset maintenance](assets/README.md)

Inspired by [reliquary-archiver](https://github.com/IceDynamix/reliquary-archiver)
and [zzz_packet_capture](https://github.com/AleXu224/zzz_packet_capture).

[MIT License](LICENSE) · [Third-party notices](THIRD-PARTY-NOTICES.md)
