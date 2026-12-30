# Asset maintenance

`lock.json` pins upstream revisions, URLs, source SHA-256 hashes and bundled
file hashes. Bundled JSON uses LF line endings on every platform. Upstream
copyright and license notices for the bundled data are in
[THIRD-PARTY-NOTICES.md](../THIRD-PARTY-NOTICES.md).

The protocol pair `datamine.json` / `nap.json` comes from
[zzz_packet_capture](https://github.com/AleXu224/zzz_packet_capture) revision
`f86c1876ae03b2ffe6ccd4b043a944d11c8dfb8d`, targeting game 3.4.
The static client RSA key is maintained separately in `crates/fetcher-core/src/crypto/rsa.rs`.
The `protocol-pair` crate (`crates/protocol-pair`) parses the pair and checks
that its halves agree; the app and `cargo xtask update-assets` share that check.

Optimizer IDs and rules are pinned to the
[zenless-companion](https://github.com/hiranaka99/zenless-companion) repository, which
began as a fork of genshin-optimizer, revision `d08dbef5abcfab742f4030602ae56bf1ad8a0319`,
version `1.15.0+zo` (game 3.3 content plus 3.4 additions from the fork). The fork carries new game content ahead
of the upstream release, so items it does not know yet are skipped with warnings.
`characterMap.json` combines optimizer character keys and specialties into one
required metadata record per game ID. Specialties come from each character's
`libs/zzz/stats/Data/Characters/<Key>.json` at the pinned revision; the
`characterStats` source URL holds a `{key}` placeholder and its hash covers the
whole set. Every ID in the character map needs a stats file, so a refresh fails
while new characters are only partly added. The current optimizer derives
specialty from the character key instead of storing it, but exports retain the
field for compatibility with earlier importers.
`optimizer-contract.json` is generated from the pinned optimizer's TypeScript
constants and checked against Rust export rules by the test suite.

Validate the current snapshot offline:

```powershell
cargo xtask update-assets --check
cargo xtask generate-fixture --check
```

Reproduce the current snapshot from its pinned sources:

```powershell
cargo xtask update-assets --refresh
```

For a game/optimizer update, review and change the revisions, source URLs and
version labels in `lock.json`, then run:

```powershell
cargo xtask update-assets --refresh --accept-new-hashes
cargo xtask generate-fixture
cargo test --locked
```

Review all generated changes and run the optional live importer check described
in the project README. Refresh downloads and validates the entire snapshot
before replacing bundled files; the lock is written last so an interrupted
refresh is detected by `--check`. Missing metadata, incompatible protocol
layouts, changed extraction shapes and changed source hashes fail explicitly.

The synthetic fixture contains no account data. Its checked-in `xtask` generator
is independent of the `zzz-fetcher` crate and uses standalone protobuf, RSA and
MT19937-64 implementations plus a .NET Random reference value. It covers
duplicates, fragmentation, short responses and delayed packets, and represents a
valid S-rank level-15 disc.
