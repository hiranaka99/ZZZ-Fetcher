# ZZZ-Fetcher

Captures Zenless Zone Zero game traffic, recovers the keys that protect it, and exports the account's inventory for zenless-optimizer.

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

## Live Import

**Live Import**:
Optional per-run continuous capture mode that streams verified inventory snapshots and incremental changes over `ws://127.0.0.1:23314/ws` to local Zenless Optimizer until Stop, window close, or Ctrl+C, then writes one ZOD backup.
_Avoid_: Background sync, always-on daemon

**Inventory snapshot**:
One complete, cross-checked capture-session state covering Drive Discs, W-Engines, and Agents with zero skipped items, sent to the active optimizer tab once all three sections validate after login.
_Avoid_: Partial dump, raw inventory

**Account link**:
Association between a verified login account identity (`<region>:<uid>`) and a local Zenless Optimizer slot so live updates never cross accounts.
_Avoid_: Global account, unverified profile

**Linked gear**:
Equipped Drive Discs and W-Engines tied to an Agent through `location`, verified against duplicate slots and missing references before any live update or backup is accepted.
_Avoid_: Loose items, unvalidated equips
