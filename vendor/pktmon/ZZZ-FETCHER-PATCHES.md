# Local pktmon 0.6.2 patch

Upstream: https://github.com/emmachase/pktmon, revision
33d1c0c421ed8610540bae3e34da3c1182cf28a2 (the crates.io 0.6.2 source).
The upstream MIT license is retained in LICENSE.

The app uses `Capture::new_network_interfaces()` to restrict realtime capture
to network-interface sources. Capturing all network components produced dozens
of copies of each game segment and intermittent lost segments during real login
captures. If source selection is unavailable or fails, capture retries a fresh
unrestricted realtime session, then the original legacy backend.

Local changes:

- Add the explicit interface-selection constructor and scope query.
- Add `Capture::new_realtime_network_interfaces()` for Zenless
  Companion's Windows service: interface-only realtime capture or an error, with no fallback. The
  legacy backend stops any capture already running. It skips the console
  shutdown hook, which would close live handles when any user logs off.
- Use Windows `SIZE_T` for source enumeration, correct the data-source union's
  8-byte alignment, and use the Windows `system` calling convention.
- Select non-hidden NIC sources using aligned, bounded RAII storage. An error
  after partial selection drops the session before the unrestricted retry.
- Expose realtime missed-read/write counters through atomics, allowing the app
  to report capture loss even when native callback logs lack a thread subscriber.
- Let at most 64 MiB of realtime packets wait for the app, and count those beyond
  it as missed reads. Before, a flood of packets could fill the memory. The legacy
  backend still has no limit, because it has no counter to report such a loss.
- Avoid mutable context aliases and panic on channel disconnection in the native
  packet callback. Keep callback loss reporting free of synchronous log writes.
- Expose `Capture::ended()`, set when Windows stops the realtime stream or
  reports a fatal stream error, or when the legacy trace ends, so that an app
  can end a capture instead of waiting for packets that never come.
- Load `PktMonApi.dll` from System32 only. The app runs as administrator, often
  from a folder where any program may put a file with that name.
- Enable `async-stream` only with the `tokio` feature that uses it. The app
  uses synchronous capture.

API references:
https://learn.microsoft.com/en-us/windows/win32/pktmon/packetmonitor/nf-packetmonitor-packetmonitorenumdatasources
https://learn.microsoft.com/en-us/windows/win32/pktmon/packetmonitor/nf-packetmonitor-packetmonitoraddsingledatasourcetosession
https://learn.microsoft.com/en-us/windows/win32/pktmon/packetmonitor/nf-packetmonitor-packetmonitorcreaterealtimestream

No account traffic, keys, or exported inventory belongs in this directory.
