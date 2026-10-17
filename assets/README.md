# Asset sources

The protocol files `datamine.json` and `nap.json` are a matched snapshot from
[AleXu224/zzz_packet_capture](https://github.com/AleXu224/zzz_packet_capture),
commit `b07b81a172d00644b7173b106ac967545537b84b` ("Update to version 3.2",
2026-09-09). Both files must be updated together when the game's protocol changes.
This is the latest available upstream snapshot checked on 2026-10-17; it does
not establish compatibility with later game versions.

The ID maps were refreshed on 2026-10-17 from
[frzyc/genshin-optimizer](https://github.com/frzyc/genshin-optimizer/tree/master/libs/zzz/dm/src/dm):
`character/characterIdMap.json`, `disc/discIdMap.json`, and
`wengine/wengineIdMap.json`.

`tests/fixtures/inventory.json` contains synthetic packets for this protocol
snapshot, generated independently with Python and .NET reference values. It
contains no real account data. The regression test checks the entire decode and
export path, including repeated packets and fragmented inventory responses.
