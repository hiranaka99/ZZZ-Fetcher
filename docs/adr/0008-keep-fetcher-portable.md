# Keep Fetcher portable

Capturing needs administrator rights on Windows. Fetcher asks for them each time it opens. Zenless Companion shows web content and stays open for hours, so it should not run as an administrator. It gets game traffic through a small Windows service that its installer sets up instead.

That service lives in the [zenless-companion](https://github.com/hiranaka99/zenless-companion) repository, because only Companion uses it and the two are released together. It builds `fetcher-core`, `fetcher-export` and the patched `pktmon` from a pinned commit of this repository, so traffic is decoded by one implementation. After a game update, Fetcher is updated first and Companion then moves its pin.

Fetcher itself stays a single executable without an installer. It is opened for one capture and closed again, so a prompt is acceptable. In return it works on Windows 10, needs no installation and has every feature.

We built and dropped an installed Fetcher that captured through its own copy of the service. It saved one prompt. Pull history and recordings need the raw packets and the access key, so its service had to hand them to the window, and any program in the player's Windows session could then have asked for them. Companion's service offers validated inventory only.

**Update, 31 December 2026:** Companion dropped its service and installer before release. Its app now asks for administrator rights itself and [reads the traffic through a second copy of its executable](https://github.com/hiranaka99/zenless-companion/pull/175). Nothing is handed to other programs, so it can also offer pull history. `fetcher-history` is a crate of its own for that reason. Fetcher stays portable as described here.

**Update, 1 January 2027:** Both apps now capture through one crate, `fetcher-capture`. Each had its own copy of the filter and the raw sockets before, so every fix had to be made twice. Fetcher also turns on Windows 10 and Npcap support. Companion leaves both off, because its administrator copy must not end another program's capture or load extra libraries. The crate only looks at packet headers. Companion's small administrator copy runs it, and decoding stays with the player's own rights.
