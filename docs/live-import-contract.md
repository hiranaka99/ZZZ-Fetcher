# Live Import WebSocket Contract (v1)

This document defines the normative **v1** WebSocket wire contract shared between **ZZZ-Fetcher** (server) and **Zenless Companion** (`hiranaka99/zenless-companion`, browser client).

Terminology follows [`GLOSSARY.md`](../GLOSSARY.md):
- **Run**: One Fetcher capture from Start to Stop. May contain multiple capture sessions.
- **Capture session**: Everything following one game login (`captureSession`). A new login starts a new capture session, retires the previous game connection, and clears the previous capture session's inventory and backup candidate.
- **Live Import**: Optional mode that streams verified inventory snapshots and incremental changes over localhost WebSocket during a Run.

---

## 1. Endpoint, Transport, and Origins

- **URL**: `ws://127.0.0.1:23314/ws`
  - **Bind address**: Loopback IPv4 `127.0.0.1` only (never `0.0.0.0` or external interfaces).
  - **Default port**: `23314`.
  - **Path**: Exact `/ws`. Requests to any other path MUST return `HTTP/1.1 404 Not Found`.
- **Allowed browser origins**:
  - `https://hiranaka99.github.io` for the [hosted optimizer](https://hiranaka99.github.io/zenless-companion/). The browser sends the same origin for every page on this host, regardless of path.
  - `http://localhost:4200`
  - `http://localhost:4300`
  - Any extra origins the player adds with `--allow-origin` (for example a self-hosted Zenless Companion). Fetcher normalizes each to the serialized form browsers send: lowercase `http`/`https`, host, non-default port only, no trailing slash, no path.
  - Matching is **exact string equality** (scheme, host, and port; no trailing slash, no path, no wildcards). For example, `http://hiranaka99.github.io`, `https://localhost:4200` and `http://127.0.0.1:4200` are rejected unless configured.
  - Upgrade requests with a missing `Origin` header or any other `Origin` MUST be rejected during the HTTP handshake with **`HTTP/1.1 403 Forbidden`**, disclosing zero account or inventory data.
- **Frame encoding**: UTF-8 JSON text frames only. Binary WebSocket frames are unsupported and MUST be closed with `1003` (`Unsupported Data`).
- **Protocol version**: Every JSON message in both directions MUST include `"protocolVersion": 1` (integer `1`).

---

## 2. Connection Lifecycle and Close Codes

1. Browser tab opens `ws://127.0.0.1:23314/ws` from an allowed origin.
2. Server validates path (`/ws`) and `Origin`, completes WebSocket upgrade, and assigns a unique `clientId`.
3. Server immediately sends:
   1. `hello` (Run and server metadata + `clientId`)
   2. `lease` (whether this tab is `active` or `standby`, plus `activeOrigin` / `activeClientId`)
   3. `status` (current `captureSession`, state, and verified/unverifiable account identity if logged in)
   4. If this tab is `active` **and** `state == "ready"`, server immediately sends `snapshot` with the current validated inventory at `latestSeq`.
   5. Tabs that also want account data ask for it (see [section 7](#7-account-data)).
4. While connected:
   - Only the `active` tab receives `snapshot`, `delta` and `account_data` messages.
   - `standby` tabs receive `hello`, `lease`, `status`, `pong`, and `error` messages, learning which origin holds the active lease via `lease.activeOrigin`.
5. On Run stop (user Stop, window close, or `Ctrl+C`), server closes all connections with WebSocket close code **`1001` (`Going Away`)**.

### WebSocket Close Codes

| Code | Name | Meaning |
| --- | --- | --- |
| `1000` | Normal Closure | Intentional clean disconnect. |
| `1001` | Going Away | Live Import Run ended (Stop, window close, Ctrl+C). |
| `1003` | Unsupported Data | Binary WebSocket frame received where UTF-8 JSON text is required. |
| `4000` | `incompatible_version` | Message carried an integer `protocolVersion != 1`. Server sends fatal `error` (`code: "incompatible_version"`, `closeCode: 4000`) when possible and closes. |
| `4001` | `invalid_message` | Malformed JSON, non-object payload, missing `protocolVersion`, unknown `type`, unknown fields, or contract validation failure. Server sends fatal `error` (`code: "invalid_message"`, `closeCode: 4001`) when possible and closes. |

---

## 3. Verified vs. Unverifiable Account Identity

A `snapshot`, `delta` or `account_data` MUST ONLY be emitted for a **verified account**.

### Verified Account (`status: "verified"`)
```json
{
  "status": "verified",
  "id": "America:10000001",
  "region": "America",
  "uid": 10000001
}
```
- `id` MUST equal `"<region>:<uid>"`.
- `region` MUST be non-empty (e.g., `"America"`, `"Europe"`, `"Asia"`, `"TW,HK,MO"`).
- `uid` MUST be a positive unsigned 32-bit integer (`>= 1`).
- **Privacy rule**: Fetcher MUST NEVER write raw account UIDs to logs or diagnostics. `<region>:<uid>` is exchanged only over the local loopback WebSocket to the local browser optimizer.

### Unverifiable Account (`status: "unverifiable"`)
```json
{
  "status": "unverifiable",
  "reason": "missing_account_uid",
  "message": "Login response did not contain a verified account UID."
}
```
- `reason`: `"missing_account_uid"` | `"fallback_login_command"` | `"protocol_mismatch"`.
- `message`: non-empty explanation without raw account UIDs.
- When account identity cannot be verified, Fetcher sets `status.state = "unverifiable_account"`, never sends `snapshot`, `delta` or `account_data`, and rejects `resync_request` with `error` (`code: "resync_unavailable"`).

---

## 4. Item Schemas, Stable IDs, Unknown Flags, and ZOD Compatibility

The ZOD file format is unchanged. File exports omit Drive Disc IDs and include verified gear flags and Agent Potential levels. Unknown flags fall back to `lock: false` and `trash: false` because the file schema requires those fields. An unknown `potential` is omitted, so an upload keeps the optimizer's existing level.

On game 3.4 a verified gear message omits false booleans. Fetcher sends an explicit `false` for these flags so unlocking or clearing a discard mark reaches the optimizer. If the schema no longer matches, the Live Import message omits the affected flag. The same applies to Agent `potential`: the game omits it at Lv. 0, and Fetcher sends an explicit `0`.

1. **Stable account-scoped IDs** disambiguate identical copies:
   - `LiveDisc.id`: `"disc:<uid>"` (positive base-10 integer without leading zeros, e.g. `"disc:100"`).
   - `LiveWengine.id`: `"wengine:<uid>"` (positive base-10 integer without leading zeros, e.g. `"wengine:55"`).
   - `LiveAgent.id`: `"<AgentKey>"` (MUST equal `LiveAgent.key`, e.g. `"Nekomata"`).
2. **Omitted optional flags mean unknown**:
   - `LiveDisc`: `lock` and `trash` are optional booleans. **Omit when unknown; NEVER default to `false` on the wire.**
   - `LiveWengine`: `lock` is an optional boolean. **Omit when unknown.**
   - `LiveAgent`: `potential` is an optional integer (`0..=6`). **Omit when unknown.**
   - **Optimizer reconciliation rule**: When applying a `snapshot` or `delta` update to an existing item ID, the optimizer MUST preserve its existing local `lock`, `trash`, or `potential` value whenever that field is omitted on the wire. Only when inserting a brand-new item ID not yet in optimizer storage may omitted fields be initialized to local defaults (`false` / `0`). When a field IS explicitly present on the wire, it represents a known value and updates local state.
3. **Equipment `location`**:
   - `""` (empty string) when unequipped.
   - `"<AgentKey>"` (matching a `LiveAgent.key`) when equipped.
   - Within a `snapshot`, every non-empty `location` MUST reference an existing agent in `snapshot.agents`, at most one equipped disc may occupy each `(location, slotKey)` pair, and at most one equipped W-Engine may reference a given `location`.
   - Within a `delta`, `upsert` items MUST not introduce duplicate `(location, slotKey)` discs or multiple W-Engines claiming the same `location`.

### `LiveDisc`
| Field | Type | Required | Rules (pinned to `assets/optimizer-contract.json`) |
| --- | --- | --- | --- |
| `id` | `string` | Yes | `^disc:[1-9][0-9]*$` |
| `setKey` | `string` | Yes | Non-empty trimmed optimizer disc set key (e.g. `"WoodpeckerElectro"`) |
| `slotKey` | `string` | Yes | `"1"` \| `"2"` \| `"3"` \| `"4"` \| `"5"` \| `"6"` |
| `level` | `integer` | Yes | `0..=9` (B), `0..=12` (A), `0..=15` (S) |
| `rarity` | `string` | Yes | `"B"` \| `"A"` \| `"S"` |
| `mainStatKey` | `string` | Yes | Slot `"1"`: `hp`; `"2"`: `atk`; `"3"`: `def`; `"4"`: `hp_`, `atk_`, `def_`, `crit_`, `crit_dmg_`, `anomProf`; `"5"`: `hp_`, `atk_`, `def_`, `pen_`, `electric_dmg_`, `fire_dmg_`, `ice_dmg_`, `physical_dmg_`, `ether_dmg_`, `wind_dmg_`; `"6"`: `hp_`, `atk_`, `def_`, `anomMas_`, `impact_`, `enerRegen_` |
| `location` | `string` | Yes | `""` or trimmed `<AgentKey>` |
| `substats` | `LiveSubstat[]` | Yes | `0..=4` unique substats, none matching `mainStatKey`; total `upgrades` within `[low, low + 1]` where `low = initialRolls(rarity) + floor(level / 3)` (`B=1`, `A=2`, `S=3`); `substats.length >= min(low, 4)`; if `< 4` substats, every `upgrades == 1` |
| `lock` | `boolean` | No | Omit if unknown |
| `trash` | `boolean` | No | Omit if unknown |

Each `LiveSubstat` is `{ "key": <SubstatKey>, "upgrades": <integer 1..=(maxLevel/3 + 1)> }`, where `SubstatKey` is one of `hp`, `atk`, `def`, `hp_`, `atk_`, `def_`, `pen`, `crit_`, `crit_dmg_`, `anomProf`.

### `LiveWengine`
| Field | Type | Required | Rules |
| --- | --- | --- | --- |
| `id` | `string` | Yes | `^wengine:[1-9][0-9]*$` |
| `key` | `string` | Yes | Non-empty trimmed optimizer W-Engine key |
| `level` | `integer` | Yes | `1..=60` |
| `modification` | `integer` | Yes | `0..=5`; `modification * 10 <= level <= modification * 10 + 10` |
| `phase` | `integer` | Yes | `1..=5` |
| `location` | `string` | Yes | `""` or trimmed `<AgentKey>` |
| `lock` | `boolean` | No | Omit if unknown |

### `LiveAgent`
| Field | Type | Required | Rules |
| --- | --- | --- | --- |
| `id` | `string` | Yes | Must equal `key` |
| `key` | `string` | Yes | Non-empty trimmed optimizer agent key |
| `specialty` | `string` | Yes | `"attack"` \| `"stun"` \| `"anomaly"` \| `"support"` \| `"defense"` \| `"rupture"` \| `"armorer"` |
| `level` | `integer` | Yes | `1..=60` |
| `promotion` | `integer` | Yes | `0..=5`; `promotion * 10 <= level <= promotion * 10 + 10` |
| `mindscape` | `integer` | Yes | `0..=6` |
| `core` | `integer` | Yes | `0..=coreCapsByLevel[level - 1]` |
| `basic`, `special`, `dodge`, `chain`, `assist` | `integer` | Yes | `1..=skillCapsByLevel[level - 1]` |
| `potential` | `integer` | No | `0..=6`; omit if unknown |

---

## 5. Capture Sessions, Ordering, Duplicates, Resync, and Stale State

- **`runId`**: Unique non-empty identifier for the Fetcher Run. Stays constant across logins within the Run.
- **`captureSession`**: Monotonic `u64` per Run. `0` before the first login (`state: "waiting_for_login"`), then `1, 2, 3, ...` for each subsequent login.
  - A new login retires the previous game connection, ignores any delayed packets from it, and starts `captureSession + 1` with `seq` resetting to `1`.
  - **Older login protection**: Clients MUST reject/ignore any `status`, `snapshot`, or `delta` whose `captureSession < currentCaptureSession` (for the same `runId`). When `captureSession > currentCaptureSession`, the client MUST clear transient in-session sequence tracking, await the new `snapshot`, and verify `account.id` matches the linked optimizer slot before applying updates.
- **`seq` and `baseSeq`**:
  - Within a `captureSession >= 1`, the initial complete validated inventory `snapshot` has `seq = 1`.
  - Each `delta` increments `seq` by 1 and MUST satisfy `baseSeq >= 1` and `seq == baseSeq + 1`.
  - On late connection, `resync_request`, or lease handover while `state == "ready"`, the server sends a full `snapshot` carrying the capture session's current `seq` (`latestSeq`).
- **Duplicate handling**:
  - `delta` with `seq <= lastAppliedSeq`: duplicate or already superseded; client ignores it without altering state.
  - `snapshot` with `captureSession == currentCaptureSession` and `seq < lastAppliedSeq`: stale snapshot; client ignores it. (`seq == lastAppliedSeq` is idempotent or ignored unless awaiting resync.)
- **Missed updates and resynchronization**:
  - If the active client receives a `delta` with `baseSeq > lastAppliedSeq` (a gap), it MUST NOT apply the out-of-order delta. Instead, it sends `resync_request` (`reason: "sequence_gap"`, `captureSession`, `lastAppliedSeq`) and waits for a fresh `snapshot` from the server.
- **Stale / out-of-date state**:
  - When a capture gap, decode error or validation failure prevents Fetcher from verifying the inventory, it sends `status` with `state: "out_of_date"`, a non-empty `reason` and `message`, and **`requiresNewLogin: true`**.
  - Reconnecting the browser cannot recover missing game data. While out of date, Fetcher replies to the active tab's `resync_request` with `error` (`code: "resync_unavailable"`).
  - Updates resume with a fresh `snapshot` once Fetcher receives all three full inventory sections again and validates them. This can happen in the same `captureSession`. The flag advises the player to log in again to obtain those sections. If the message identifies unknown items, Fetcher needs an app update first.

---

## 6. Single-Tab Lease Across All Origins

Fetcher enforces a **single active tab** across all built-in and player-configured origins:
- The first connected tab becomes `role: "active"`, with `activeOrigin` set to its origin and `activeClientId` set to its `clientId`.
- Any additional tab connecting from any allowed origin receives `lease` with `role: "standby"`, `activeOrigin` identifying the active tab's origin, and `activeClientId` identifying the active tab.
- **Only the `active` tab receives `snapshot`, `delta` and `account_data` messages.** If a standby tab sends `resync_request` or `release_lease`, the server responds with a non-fatal `error` (`code: "not_active_tab"`, `fatal: false`).
- **Handover**: When the active tab disconnects or sends `release_lease`, the server promotes the next queued standby tab (if any):
  1. Demotes the releasing tab (if still connected) with `lease` (`role: "standby"`).
  2. Sends `lease` (`role: "active"`, `activeOrigin`, `activeClientId`) to the promoted tab.
  3. Sends current `status` and, if `state == "ready"`, a fresh `snapshot` (at current `latestSeq`) **before** any subsequent `delta`. A promoted tab that asked for account data then gets all of it.
  4. Broadcasts updated `lease` (`role: "standby"`, new `activeOrigin`, new `activeClientId`) to any remaining standby tabs.

---

## 7. Account Data

Account data is everything Fetcher reads besides gear: items, Bangboo, signal channels, Inter-Knot level, when each Agent was obtained and the opt-in pull history. It joined v1 later, so both sides MUST check that the other knows it. A client or server from before it closes the connection with `4001` on a message it doesn't know.

- **Negotiation**: `account-data` among the dot-separated identifiers in the SemVer build metadata of `hello.serverVersion` (e.g. `"1.9.0+account-data"`) means that the server has it. Only then may a client send `account_data_request`. The server MUST NOT send `account_data` to a client that hasn't asked on that connection.
- **When it is sent**: To the `active` tab, right after its request if there is any, after the `status` and `snapshot` of a handover, and whenever something changes. Fetcher gathers changes for a few seconds. It doesn't wait for the gear: `state` can still be `"capturing_initial_inventory"` or `"out_of_date"`.
- **Order**: It has no `seq` and isn't part of the `snapshot`/`delta` order. Each part that is present is complete and replaces the previous one. `captureSession` follows the same rules as for `status`.
- **Missing parts**: A part that is left out hasn't arrived or hasn't changed. It MUST NOT be read as empty. `pullHistory` is only repeated on a connection when it changed, or when the tab becomes active.
- **`data`** is the `accountData` block of the JSON file (see [the reference](reference.md#account-data-in-the-export)). It is the one part of the contract that is open: readers MUST ignore fields they don't know inside it, so that new parts don't need another negotiation. A part that a reader can't use SHOULD be skipped instead of closing the connection, which would also stop the gear.
- **Pull history** only has the pulls HoYoverse still listed, plus older ones from Fetcher's last file. An optimizer SHOULD keep pulls it already has and join by `id`.

---

## 8. Wire Message Reference

Every message has `"protocolVersion": 1` and `"type": "<message_type>"`. Unknown fields are forbidden (`additionalProperties: false`), except inside `account_data.data`.

### Server -> Client

1. **`hello`**
   - `{ protocolVersion: 1, type: "hello", runId, clientId, serverName, serverVersion, gameVersion, optimizerVersion }`
2. **`lease`**
   - `{ protocolVersion: 1, type: "lease", runId, role: "active" | "standby", activeOrigin?, activeClientId? }`
   - `activeOrigin` and `activeClientId` are REQUIRED when `role == "active"`, and present whenever any tab holds the lease.
3. **`status`**
   - `{ protocolVersion: 1, type: "status", runId, captureSession, state, account?, latestSeq?, reason?, message?, requiresNewLogin? }`
   - `state`: `"waiting_for_login"` | `"capturing_initial_inventory"` | `"ready"` | `"unverifiable_account"` | `"out_of_date"`
   - `reason` (for `out_of_date`): `"packet_loss"` | `"incomplete_initial_inventory"` | `"decode_error"` | `"capture_interrupted"`
4. **`snapshot`** (active tab only, verified account only)
   - `{ protocolVersion: 1, type: "snapshot", runId, captureSession >= 1, seq >= 1, account: VerifiedAccount, discs: LiveDisc[], wengines: LiveWengine[], agents: LiveAgent[] }`
5. **`delta`** (active tab only, verified account only)
   - `{ protocolVersion: 1, type: "delta", runId, captureSession >= 1, baseSeq >= 1, seq == baseSeq + 1, account: VerifiedAccount, discs?: SectionDelta<LiveDisc>, wengines?: SectionDelta<LiveWengine>, agents?: SectionDelta<LiveAgent> }`
   - Where `SectionDelta<T>` is `{ upsert?: T[], remove?: string[] }`, and at least one upsert or removal MUST be present across the message.
6. **`error`**
   - `{ protocolVersion: 1, type: "error", code, message, fatal, closeCode? }`
   - `code`: `"incompatible_version"` | `"invalid_message"` | `"not_active_tab"` | `"resync_unavailable"` | `"internal_error"`
   - `closeCode` is omitted when `fatal == false`.
7. **`pong`**
   - `{ protocolVersion: 1, type: "pong", id? }`
8. **`account_data`** (active tab only, verified account only, on request)
   - `{ protocolVersion: 1, type: "account_data", runId, captureSession >= 1, account: VerifiedAccount, data: AccountData }`

### Client -> Server

1. **`resync_request`**
   - `{ protocolVersion: 1, type: "resync_request", runId?, captureSession?, lastAppliedSeq?, reason }`
   - `reason`: `"sequence_gap"` | `"state_mismatch"` | `"manual"`
   - If `lastAppliedSeq > 0`, `captureSession` (`>= 1`) MUST be provided.
2. **`release_lease`**
   - `{ protocolVersion: 1, type: "release_lease", runId? }`
3. **`ping`**
   - `{ protocolVersion: 1, type: "ping", id? }`
4. **`account_data_request`** (only to a server that lists `account-data`)
   - `{ protocolVersion: 1, type: "account_data_request", runId? }`

---

## 9. Synthetic Scenarios & Verification

Machine-readable Draft 2020-12 JSON Schema lives at [`contracts/live-import/v1/schema.json`](../contracts/live-import/v1/schema.json), with 10 synthetic example fixtures (containing zero real account data, recordings, or keys) under [`contracts/live-import/v1/examples/`](../contracts/live-import/v1/examples/):

1. `01-initial-connection.json` — Tab connects before login (`waiting_for_login`), login occurs, verified initial inventory arrives via `snapshot`.
2. `02-late-connection.json` — Tab connects after initial inventory and deltas already occurred; receives current `status(ready)` and full `snapshot` at `seq: 3` before `delta(baseSeq: 3, seq: 4)`.
3. `03-equipment-swap-and-unequip.json` — Atomic disc and W-Engine swap between agents plus unequip (`location: ""`).
4. `04-upgrade-and-progression.json` — Disc level/substat upgrade, W-Engine modification/phase/level upgrade, and Agent promotion/skill/mindscape progression with omitted unknown flags preserved locally.
5. `05-confirmed-removal.json` — Explicit confirmed removals of salvaged Drive Discs and consumed W-Engine (`remove` IDs).
6. `06-interrupted-capture-and-resync.json` — Browser sequence gap recovered via `resync_request` + fresh `snapshot`, followed by game packet loss transitioning to `out_of_date` (`requiresNewLogin: true`) where `resync_request` returns `resync_unavailable`.
7. `07-new-login-and-account-switch.json` — New login increments `captureSession` (`1 -> 2`), resets `seq` to `1`, and switches verified account identity.
8. `08-competing-tabs-and-handover.json` — Competing tabs across `http://localhost:4200` and `http://localhost:4300`, standby origin visibility, `not_active_tab` rejection, `release_lease`, promotion, and fresh `snapshot` before subsequent `delta`.
9. `09-invalid-messages.json` — Disallowed origins/paths, incompatible versions, malformed envelopes, unverifiable snapshots, optimizer-contract violations, and assignment conflicts.
10. `10-account-data.json` — A tab asks for account data the server offers, gets every part before the gear is complete, and then an update that leaves out the unchanged pull history.

Run automated contract checks:
```powershell
node contracts/live-import/v1/verify.mjs
cargo xtask check-live-contract
cargo xtask check -q
```
