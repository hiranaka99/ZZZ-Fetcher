# Third-party notices

ZZZ-Fetcher bundles material from the projects below. Unless a section says
otherwise, each is distributed under the MIT License; the full license text is
reproduced once at the end of this file, and the copyright notice of each
project applies to the material taken from it. Pinned revisions are recorded in [`assets/lock.json`](assets/lock.json).

## zzz_packet_capture

- Source: <https://github.com/AleXu224/zzz_packet_capture>
- Copyright (c) 2026 Squizel
- Used for: the protocol pair `assets/datamine.json` and `assets/nap.json`,
  and the static client RSA key in `crates/fetcher-core/src/crypto/rsa.rs`.

## genshin-optimizer / zenless-companion

- Sources: <https://github.com/frzyc/genshin-optimizer> and its fork
  <https://github.com/hiranaka99/zenless-companion>
- Copyright (c) 2020-present, frzyc
- Used for: optimizer metadata derived from the fork,
  `assets/characterMap.json`, `assets/discIdMap.json`,
  `assets/wengineIdMap.json` and `assets/optimizer-contract.json`.

## pktmon

- Source: <https://github.com/emmachase/pktmon>
- Copyright (c) 2025 emmachase
- Used for: the vendored crate in `vendor/pktmon`, which keeps its own
  [`LICENSE`](vendor/pktmon/LICENSE); local patches are listed in
  [`ZZZ-FETCHER-PATCHES.md`](vendor/pktmon/ZZZ-FETCHER-PATCHES.md).

## Fonts and icons

- League Gothic, <https://github.com/theleagueof/league-gothic>, and Libre
  Franklin, <https://github.com/googlefonts/Libre-Franklin>, under the SIL Open
  Font License 1.1: [League Gothic](resources/fonts/LeagueGothic-OFL.txt),
  [Libre Franklin](resources/fonts/LibreFranklin-OFL.txt).
- Lucide, <https://lucide.dev>, under the
  [ISC License](resources/fonts/Lucide-LICENSE.txt). The app holds only the
  icons it uses.

## MIT License

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
