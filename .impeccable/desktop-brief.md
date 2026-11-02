# Desktop capture surface

Target: src/gui.rs; related: src/main.rs, src/session.rs, src/platform.rs.
Mode: Operate. User now pins live capture only and a fully dark interface. Administrator prompt on app open is unchanged.

## Direction contract

CURRENT REFINEMENT (2026-11-02): The user confirms "Keep the log prominent; simplify controls." Inherit the dark native system. Keep the transcript central, use one stable Start/Stop action, put the login prerequisite before settings, and make diagnostic recording repeatable without overwriting earlier files. Plain-language live status comes from structured capture state, with actual inventory counts and an explicit saved result. At compact widths, use a short essentials strip with optional settings in an anchored popup so logs retain useful height. Code-led refinement of the established surface; no replacement visual world or new raster assets. FINISH: unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance.

THESIS: A usable capture workspace with the real transcript as the primary work area; no ornamental dashboard or fake terminal shell.

OWN-WORLD: Graphite setup and header, darker transcript, dark fields, pale neutral text, and restrained blue primary action. System sans for controls and monospaced log data; aligned labels and understated seams. No bright panels, white inputs, or light dropdowns.

STORY: Open the executable, approve Windows UAC, choose region and export destination, start before game login, watch actual output, stop safely if needed, and open the exported file's folder. No mode selector or saved-file processing.

FIRST VIEWPORT: A 1120×760 native resizable window. Compact dark product header; a 310-point setup column puts the login prerequisite before region and destination, with one stable Start/Stop action and More settings below. Live output occupies the remaining width with status and elapsed time; Copy log, Clear view, and Auto-scroll remain scoped to output. Below 900 logical points, a short region/filename strip and capture actions sit above output. Compact filename editing preserves the selected folder. More settings opens an anchored popup with a resting scrollbar and pinned Restore defaults / Done actions; transcript rows stay clipped above the footer.

FORM: User-pinned dark adaptation of the established native workspace (prior seed c31c8a1c); no new concept round. Restrained graphite fields and subtle blue selection. The user rejects the bright design; gameplay-adjacent operation needs dark surfaces with readable controls. Signature interaction remains timestamped session dividers and persistent text-labeled state. No decorative motion.

TYPOGRAPHY REFINEMENT: Preserve Segoe UI/Consolas and the dark palette. Use real local Segoe UI Semibold for the app title, section headings, controls, and field/status labels, with regular Segoe UI for prose and metadata. Fixed 24/18/14/13 logical-point roles, distinct weight/tone, helper leading 18 and body leading 20. Consolas logs stay 13 points with roomier rows. Preserve every control/copy and keep compact essentials, advanced disclosure, and transcript/footer boundaries usable at Windows DPI scaling.

BRANDING REFINEMENT: Display ZZZ-Fetcher in the window, header, CLI help, and launch diagnostics. Ship ZZZ-Fetcher.exe with one original Z-in-drive-disc icon for Explorer, window, and taskbar; keep internal Cargo package/source/log identifiers stable. Icon uses the existing graphite, blue, and pale-ink palette, crisp at 16–256px, without game artwork or decorative UI changes.

VERSION DISPLAY: Pair App and Game versions in the existing header metadata style. Read Game from embedded assets/lock.json, never a second hardcoded value; explain the protocol target versus installed client in hover text. Preserve compact wrapping and native font/DPI behavior.

FINISH: unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance

## Shipped refinement and evidence (1.3.0, 2026-11-02)

The finished surface keeps the inherited graphite palette, Segoe UI/Consolas
pairing, and original icon. Start capture changes in place to Stop capture and
Stopping, then Start new capture. More settings carries optional capture,
recording, session-key, and log/export controls without occupying the transcript.
Diagnostic recording has a visible Turn off action; repeated desktop captures
select a free numbered filename, and exclusive file creation prevents overwrites. Empty
or folder-only recording destinations are rejected before capture starts.

Typed capture snapshots drive the login/collection/export status and actual
received counts; missing sections say waiting. Current-run saved results show
exported counts, basename, Open export folder, and partial/stopped/skipped-item
notices. Auto-scroll, Copy log, Clear view, and Log folder have explicit scopes.
The compact layout preserves the selected export folder while editing its
filename. DESIGN.md records these behaviors and the observed pale-green success
state without changing the established visual identity.

Evidence checked by the documenter: `src/gui.rs`, `src/gui/review.rs`,
`src/pipeline.rs`, `src/session.rs`, `src/capture/runner.rs`, `Cargo.toml`,
`scripts/preview_ui.ps1`, PRODUCT.md, DESIGN.md, the inherited design sidecar,
and all seven PNGs in `.impeccable/review/usability/`: desktop-idle,
desktop-success (saved with notes), compact-idle, compact-capturing,
compact-settings, compact-error, and desktop-zoom (150%, long invalid
destination). The screenshots come from the native renderer using synthetic
data only. The optional `ui-review` feature is excluded from normal releases;
previews establish UI state/layout evidence, not live-capture compatibility.

The finish reviewer completed a full review and a verdict pass with disposition
**ship** after resolving raw recording-directory validation, compact
settings/control visibility with a resting scrollbar, and DESIGN.md behavior
persistence. Reported validation: 95 tests pass and strict all-feature Clippy
passes. No new shipping raster was introduced by this refinement; the existing
icon provenance remains in `resources/app-icon.ico.json`.

Pre-existing drift is preserved rather than canonized: `.impeccable/design.json`
still contains illustrative 38-point action, separate Stop, and wrapping-path
descriptions from the prior UI; native source and DESIGN.md govern the current
surface. The tool's product platform enum does not recognize Windows desktop;
PRODUCT.md retains the correct native Windows platform. Neither sidecar
regeneration nor platform relabeling belongs to this refinement.
