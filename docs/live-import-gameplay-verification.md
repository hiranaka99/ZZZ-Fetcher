# Live Import Gameplay Verification Checklist (Issue #38)

Every protocol assumption below was derived structurally from the bundled 3.4 protocol snapshot (`assets/datamine.json` + `assets/nap.json`) and cannot be proven solely from offline fixtures or obfuscated schemas. Verify each item against real gameplay captures in release check #38 before treating Live Import delta coverage as complete.

## 1. Login Account Verification (`PlayerGetTokenScRsp`, cmd `1290` / `GODFBKHDFAL`)

- **Current assumption**:
  - Field `#9` (`GCOLOMFDFLL`, `int32`, `xor_value: 10952`) is the login status/retcode (`0` on success).
  - Field `#5` (`JBIAOKAGEMN`, `uint32`, `xor_value: 515`) is the player's account UID, identified structurally because it shares the exact obfuscated field name `JBIAOKAGEMN` with Drive Disc UID (`LKNNIENMKPN` `#9`, `xor_value: 9567`) and W-Engine UID (`IMFOJFPGCGM` `#10`, `xor_value: 5661`).
  - Verified identity is emitted only when the frame uses `pair.login_command()`, `#5` resolves structurally, status `#9 == 0`, and decoded `uid != 0`. Otherwise the capture session is marked `Unverifiable`.
- **What to verify in real gameplay**:
  - Confirm `#5` decodes to the actual logged-in account UID across regions (`Europe`, `America`, `Asia`, `TW,HK,MO`) and never matches `#10` (`EEHHLLJOONP`, `uint32`, `xor_value: 983`) or `#13` (`ABMBFKFNHMB`, `int64`, `xor_value: 7312`) instead.
  - Confirm account switches (logout/login on a new connection or new server key) produce distinct `VerifiedAccount { region, uid }` identities and retire the previous connection cleanly.
  - Confirm logs and diagnostics never print raw UIDs.

## 2. Initial Login Inventory Delivery Without Opening Screens

- **Current assumption**:
  - Logging into the game delivers all three full responses (`GetEquipDataScRsp` cmd `1336`, `GetWeaponDataScRsp` cmd `5358`, `GetAvatarDataScRsp` cmd `3943`) automatically without opening any inventory screens.
- **What to verify in real gameplay**:
  - Log into the game and remain in the overworld/login landing without opening Drive Discs, W-Engines, or Agents screens.
  - Confirm all three sections arrive, session key recovery buffers/releases any early short responses (e.g. `GetWeaponDataScRsp` when `< 32` bytes), and `LiveTracker` reaches `Live` and emits a complete `Snapshot`.

## 3. Live Play Sync (`PlayerSyncScNotify`, cmd `3283` / `OAJLBEJICNG`)

- **Current assumption**:
  - `cmd 3283` (`OAJLBEJICNG`) is the unique `ScNotify` without an `int32` status field that contains:
    - `#2` (`OKLGPBAGLMD` -> `MCNHNCBOFMK`, non-repeated bag sync) holding `#10` (`GJJAFCPGENE`, repeated `LKNNIENMKPN` Drive Discs) and `#4` (`MNPMIBLEOGD`, repeated `IMFOJFPGCGM` W-Engines).
    - `#10` (`ECLMAELDBAE` -> `KPLLEIEDNMF`, non-repeated agent sync) holding `#11` (`HNOCPDABLNA`, repeated `ONKABMHKBPD` Agents).
  - `map<...>` fields (92 across `cmd 3283`, including `MCNHNCBOFMK` `#2` `map<uint32, LFGBHAPILID>` and `#12` `map<uint32, AAJAIIBICGI>`) are skipped cleanly by `proto::apply_xor`.
- **What to verify in real gameplay**:
  - Confirm Drive Disc drops/leveling/substat rolls, W-Engine drops/leveling/modification/phase refinements, and Agent leveling/promotions/skills/core/mindscape updates arrive on `cmd 3283`.
  - Confirm equipment equips, swaps across agents, and unequips either arrive together in a single `cmd 3283` notify or observe if any action splits across consecutive notifies (which would temporarily violate cross-agent uniqueness in `validate_inventory`).
  - Confirm whether `repeated uint32` fields inside `MCNHNCBOFMK` / `KPLLEIEDNMF` arrive as unpacked varints or proto3 packed `FieldValue::Bytes`.

## 4. Gear removals in `MCNHNCBOFMK`

- **Current assumption**:
  - Verified on 3.4 by dismantling a single Drive Disc and logging in again. Command `3283`, bag `#2`, packed uint32 field `#8` (`NDNFNDCELJO`) contained exactly the one disc UID absent from the next full snapshot. Replay with this mapping produced the same inventory before and after the second login.
  - Verified on 3.4 by refining a W-Engine from Phase 1 to Phase 2 with one duplicate. The same bag update reported the upgraded copy in `#4` and the consumed copy in packed uint32 field `#14` (`AAJFGOLCHOD`). Only the consumed UID was absent at the next login. Replay emitted one delta for both changes and matched the full inventory on login.
  - `protocol-pair` checks the command, bag and field signature independently for each removal list. Unknown mappings stay disabled.
  - `MCNHNCBOFMK` (`cmd 3283` `#2`) exposes seven `repeated uint32` (`xor_value: 0`) candidates, alongside `#13` (`BBNLFICOOAN`, `repeated uint32`) on `KPLLEIEDNMF`:
    - `#5` (`OMIEHJDKPAA`)
    - `#6` (`FLFMKBNGJJP`)
    - `#7` (`JGBKIHBEDMK`) — shares obfuscated field name `JGBKIHBEDMK` with `GetWeaponDataScRsp` (`PFAKBMHJGDD`) `#14`
    - `#8` (`NDNFNDCELJO`)
    - `#9` (`DPLBBHDPPPI`) — shares obfuscated field name `DPLBBHDPPPI` with `GetEquipDataScRsp` (`GLCGODFJDOO`) `#13`
    - `#13` (`DEMCKDFIOKD`)
    - `#14` (`AAJFGOLCHOD`)
- **What to verify in real gameplay**:
  - Verify bulk disc dismantling and confirm that the optimizer removes only the intended copies before the next login.
  - Confirm the optimizer applies both refinement changes before the next login. Check multi-copy refinement and W-Engine dismantling separately. Repeat verification after any relevant schema change.

## 5. Lock, discard and potential fields

- **Current assumption**:
  - `ValidatedDisc::{lock, trash}`, `ValidatedWengine::lock`, and `ValidatedAgent::potential` stay `None` when unknown and are omitted from Live Import payloads instead of defaulting to `false` / `0`.
  - Verified on 3.4 using the full login inventory and consecutive `3283` updates. Replay emitted all six changes. True flags were present as `1` and false flags were absent.
    - Drive Disc (`LKNNIENMKPN`): locking and unlocking changed `#5` (`HHJBKLFJHMH`). Marking and unmarking for discard changed `#12` (`BBGHIHAIFIG`).
    - W-Engine (`IMFOJFPGCGM`): unlocking and relocking changed `#7` (`HHJBKLFJHMH`).
  - Verified on 3.4 by comparing Potential levels in the optimizer with the game and upgrading Vivian, which reached the optimizer live. Agent `potential` is `#370` (`LHLHEENIAHL`) of `ONKABMHKBPD`. It holds a stage ID, not a level: Agent game ID followed by `00` for Lv. 1 through `05` for Lv. 6, and is absent at Lv. 0. Any other value stays unknown.
    - A recorded 3.3 login showed the format in `#795` (`ANNJFKPCGFK`) of `CCLLIEJENHM`: `117105`, `121105` and `138104` for three upgraded Agents, absent for the other 39.
    - Field names change between versions, but the number of messages sharing each name does not. `#370` is the only unmapped Agent `uint32` on 3.4 whose name is shared by the same three message shapes as `#795` on 3.3.
  - Unmapped fields:
    - Both item types still have an unrelated `#13` (`MOJPCHPAJLB`).
    - Agent (`ONKABMHKBPD`): scalar/bool fields (including `#12` `ECCANOFIKHK`, `#51` `FOCHNOPGLAK`, `#137` `KGDJHNAJANF`, `#311` `PLOJMMNCOFH`, `#717` `MBGMGLDCNPF`, `#875` `DJOKAIGMLOC`, plus unmapped uint32 fields)
- **What to verify in real gameplay**:
  - Confirm the optimizer renders each flag change immediately with the updated build. Check the saved ZOD backup after Stop.

## 6. Large-Inventory Response Chunking (`Get*DataScRsp`)

- **Current assumption**:
  - Each `GetEquipDataScRsp` (`1336`), `GetWeaponDataScRsp` (`5358`), and `GetAvatarDataScRsp` (`3943`) response contains the complete section and replaces the section in `Inventory`, rejecting duplicate UIDs within a single response.
  - Note: `GLCGODFJDOO` (`1336`) also contains `repeated uint32` `#6` (`FLHJJEPCDAP`) and `#13` (`DPLBBHDPPPI`); `PFAKBMHJGDD` (`5358`) also contains `repeated uint32` `#8` (`COPEABFGNMK`) and `#14` (`JGBKIHBEDMK`); `KNDJPHOOHOB` (`3943`) contains only `#3` status and `#15` agents.
- **What to verify in real gameplay**:
  - Capture login on an account with a large inventory (e.g. hundreds to 1,000+ Drive Discs and many W-Engines).
  - Confirm whether the server sends one large KCP-fragmented `Get*DataScRsp` message or splits the section across multiple `Get*DataScRsp` messages per login. If multi-message chunking occurs, section replacement per message would drop earlier chunks and must be replaced by explicit chunk accumulation using verified pagination/completion fields.

## 7. Account data

- **Current assumption**, from replaying one 3.4 login recorded on 2026-12-28 (Europe):
  - Items: cmd `7812` `#5` lists `#10` ID and `#9` count. Every ID exists in the game's `ItemTemplateTb`. The player sync's bag repeats the type in `#15` with the new total: a Backup Battery Charge gain of 1 arrived as 52 after a login count of 51.
  - Refill times: the `map` in `#2` of both messages holds the Unix time in `#14`. The Backup Battery Charge time advanced by 1080 seconds with that gain.
  - Bangboo: cmd `9758` `#3`. Fields are matched by the names they share with Agents and W-Engines. Every level fits its promotion.
  - Signal channels: cmd `6836` `#15` → `#2` → `#8`. The six channel IDs exist in `GachaTemplateTb`, and costs name the right tape. `#715` and `#1321` read 90/10 for Agents and 79/9 for W-Engines, which fits guarantees of 90, 80 and 10. Paired reruns show the same values.
  - Items and Bangboo are found by structure, which also resolves on the 3.3 protocol snapshot. Channels and the Inter-Knot level are pinned to 3.4 names and need remapping after a game patch.
- **What to verify in real gameplay**:
  - Compare `pullsUntilS`, `pullsUntilA`, `interKnotLevel` and a few item counts with the game.
  - Pull once while capturing. Cmd `8017` carries the same channel data and is assumed to be the pull's response, so the counters should drop without a new login. Its `#11` list probably holds the results.
  - Use up the last unit of an item. Fetcher assumes the bag reports a count of 0. If the item is listed as removed instead, it stays in the file until the next login.
  - Level a Bangboo and confirm the change arrives in sync `#15` → `#8`.
  - Run Live Import with an optimizer that asks for account data. Items, Bangboo and channels should arrive within seconds of the login, and the pull history once Fetcher has read it.

## 8. Pull history (opt-in)

- **Verified** in a real 3.4 session on 2026-12-28 (Europe, more than a thousand pulls):
  - Cmd `7332` carried a key for `webview_gacha` in `#12` when Search History was opened. The keys for `goods_plat` and an event page, which arrive at login, were ignored.
  - All six channel types were read to the end without duplicate IDs. The oldest pull was 186 days old.
  - For channel types 1, 2, 3 and 5, the pulls since the last S-Rank and A-Rank plus `pullsUntilS` and `pullsUntilA` add up to exactly 90, 90, 80 and 80, and 10. This also confirms those two fields.
  - Record times are in the region's fixed offset (Europe UTC+1). The server's own `region_time_zone` can't be used: with it, all 16 Agents and Bangboo first pulled in that period came out an hour (one: 3599 seconds) after their `obtainedAt`. With the fixed offset they matched to the second or one off.
  - The server holds back about one answer in ten for 2 seconds, and leaves a few without any. Reading one channel at a time took 66 seconds for the 81 pages.
- **What to verify in real gameplay**:
  - Three channels side by side took 20 seconds for 81 requests with a made-up key. Check that a real history arrives as quickly, and that the log has no "asked for fewer requests".
  - Capture twice to the same file. The second history should take a few seconds, the window should give the number of new pulls, and no `-old-pulls` file should appear.
  - Pull times in America (-5) and in Asia and TW,HK,MO (8) use offsets from other trackers. Compare them with `obtainedAt`.
  - Open Search History a second time in the same login and check whether the game receives a new key. If it doesn't, a failed fetch can only be retried after a new login, and the on-screen advice must say so.
