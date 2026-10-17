# Desktop capture surface

Target: src/gui.rs; related: src/main.rs, src/session.rs, src/platform.rs.
Mode: Operate. User now pins live capture only and a fully dark interface. Administrator prompt on app open is unchanged.

## Direction contract

THESIS: A usable capture workspace with the real transcript as the primary work area; no ornamental dashboard or fake terminal shell.

OWN-WORLD: Graphite setup and header, darker transcript, dark fields, pale neutral text, and restrained blue primary action. System sans for controls and monospaced log data; aligned labels and understated seams. No bright panels, white inputs, or light dropdowns.

STORY: Open the executable, approve Windows UAC, choose region and export destination, start before game login, watch actual output, stop safely if needed, and open the exported file's folder. No mode selector or saved-file processing.

FIRST VIEWPORT: A 1120×760 native resizable window. Compact dark product header; a 310-point setup column with region, destination, advanced settings, instructions, and Start/Stop. Live output occupies the remaining width with status and elapsed time; Copy, Clear, and Follow remain scoped to output. Compact widths stack a denser region/destination setup above output. Filenames remain visible, settings have a resting scrollbar, and transcript rows stay clipped above the footer.

FORM: User-pinned dark adaptation of the established native workspace (prior seed c31c8a1c); no new concept round. Restrained graphite fields and subtle blue selection. The user rejects the bright design; gameplay-adjacent operation needs dark surfaces with readable controls. Signature interaction remains timestamped session dividers and persistent text-labeled state. No decorative motion.

TYPOGRAPHY REFINEMENT: Preserve Segoe UI/Consolas and the dark palette. Use real local Segoe UI Semibold for the app title, section headings, controls, and field/status labels, with regular Segoe UI for prose and metadata. Fixed 24/18/14/13 logical-point roles, distinct weight/tone, helper leading 18 and body leading 20. Consolas logs stay 13 points with roomier rows. Preserve every control/copy and keep compact essentials, advanced disclosure, and transcript/footer boundaries usable at Windows DPI scaling.

BRANDING REFINEMENT: Display ZZZ-Fetcher in the window, header, CLI help, and launch diagnostics. Ship ZZZ-Fetcher.exe with one original Z-in-drive-disc icon for Explorer, window, and taskbar; keep internal Cargo package/source/log identifiers stable. Icon uses the existing graphite, blue, and pale-ink palette, crisp at 16–256px, without game artwork or decorative UI changes.

VERSION DISPLAY: Pair App and Game versions in the existing header metadata style. Read Game from embedded assets/lock.json, never a second hardcoded value; explain the protocol target versus installed client in hover text. Preserve compact wrapping and native font/DPI behavior.

FINISH: unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance
