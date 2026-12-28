# ZZZ-Fetcher

Captures Zenless Zone Zero game traffic, recovers the keys that protect it, and exports the account's inventory for Zenless Companion.

## Capture

**Run**:
One capture from Start to Stop, launched from the window or the console. A run can contain several capture sessions.
_Avoid_: Session, capture (alone)

**Capture session**:
Everything that follows one login: its connection, its session key and the inventory received since. A login on a new connection, or with a new server key, starts a new capture session; nothing from the previous one survives.
_Avoid_: Session (alone), generation

**Connection**:
One game connection between client and server, identified by its KCP conversation and token.
_Avoid_: Stream, conv

**Retired connection**:
A connection whose capture session has been replaced by a later login. Its traffic is ignored.
_Avoid_: Stale connection, old connection

**Recording**:
The game datagrams of one run, saved locally for troubleshooting. The app never reads a recording back.
_Avoid_: Capture file, dump

## Import

**Live Import**:
An optional mode that brings the starting inventory into Zenless Companion and keeps it current as the player makes changes in the game. It lasts until the **Run** ends and requires no file upload.
_Avoid_: Live capture, webhook

**Inventory snapshot**:
The state of one game account's Drive Discs, W-Engines and Agents at a point in a **Capture session**, including progression and equipped gear. The game supplies the initial inventory during login.
_Avoid_: Recording, export file

**Account data**:
What the game says about an account besides its gear and Agents: item counts, Bangboo, signal channels and the Inter-Knot level. Sent beside an **Inventory snapshot**, never as part of it.
_Avoid_: Resources, profile, extras

**Pull history**:
The pulls HoYoverse still lists for an account, as shown under Search History in the game, plus older ones kept from the previous export. An opt-in part of **Account data**, requested from HoYoverse instead of read from game traffic.
_Avoid_: Gacha log, wish history, signal records

**Account link**:
The player's choice of which Zenless Companion database slot receives **Live Import** updates for a particular game account across logins.
_Avoid_: Connection, login

**Linked gear**:
A Drive Disc or W-Engine in the optimizer matched to a specific copy owned by the linked game account. Two copies with identical stats remain distinct.
_Avoid_: Equipped gear

**Unknown item**:
An Agent, W-Engine or Drive Disc set that exists in the game but not in this version's item data. Only an app update adds it, so **Live Import** stays out of date until then, while a standard JSON export skips it.
_Avoid_: Invalid item, damaged item

## Protocol

**Protocol pair**:
What the fetcher knows about one game version's protocol: command IDs, the field numbers it reads, per-field XOR values and region seeds. Its two halves are only valid together and are refreshed as a unit on each game patch.
_Avoid_: Datamine (alone), nap, protocol assets

## Crypto

**Session key**:
The key both sides agree on at login, combining the server's random key with the client's time-seeded random key.
_Avoid_: Session (alone)

**Session pad**:
The XOR pad generated from the session key, used for every message after login.
_Avoid_: Key, session (alone)
