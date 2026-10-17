# Asset maintenance

`lock.json` pins upstream revisions, URLs, source SHA-256 hashes and bundled
file hashes. Bundled JSON uses LF line endings on every platform.

The protocol pair `datamine.json` / `nap.json` comes from
[zzz_packet_capture](https://github.com/AleXu224/zzz_packet_capture) revision
`b07b81a172d00644b7173b106ac967545537b84b`, targeting game 3.2.
The static client RSA key is maintained separately in `src/crypto/rsa.rs`.

Optimizer IDs and rules are pinned to
[genshin-optimizer](https://github.com/frzyc/genshin-optimizer) revision
`16292c0e2d72983be0e32a0fe50b931b2004640a`, version `1.14.0+zo`.
`characterMap.json` combines optimizer character keys and specialties into one
required metadata record per game ID. Specialties come from the pinned deployed
bundle `index-CR_mKOHl.js`; the extraction logic is checked in.
`optimizer-contract.json` is generated from the pinned optimizer's TypeScript
constants and checked against Rust export rules by the test suite.

Validate the current snapshot offline:

```powershell
python scripts/update_assets.py --check
python scripts/generate_fixture.py --check
```

Reproduce the current snapshot from its pinned sources:

```powershell
python scripts/update_assets.py --refresh
```

For a game/optimizer update, review and change the revisions, source URLs,
bundle URL and version labels in `lock.json`, then run:

```powershell
python scripts/update_assets.py --refresh --accept-new-hashes
python scripts/generate_fixture.py
cargo test --locked
```

Review all generated changes and run the optional live importer check described
in the project README. Refresh downloads and validates the entire snapshot
before replacing bundled files; the lock is written last so an interrupted
refresh is detected by `--check`. Missing metadata, incompatible protocol
layouts, changed extraction shapes and changed source hashes fail explicitly.

The synthetic fixture contains no account data. Its checked-in Python generator
uses independent protobuf, RSA and MT19937-64 implementations plus a .NET Random
reference value. It covers duplicates, fragmentation, short responses and
delayed packets, and represents a valid S-rank level-15 disc.
