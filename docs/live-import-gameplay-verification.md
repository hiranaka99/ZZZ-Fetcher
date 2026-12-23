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
