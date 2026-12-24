//! One capture run, from opening the capture source to the saved export.
//! Shared by the console tool and the desktop worker.
mod capture_loop;

use crate::assets::{IdMaps, embedded_pair};
use crate::capture::{self, CaptureError, DatagramSource};
use crate::inventory::{LiveHealth, PerSection};
use crate::live_server::LiveServer;
use crate::pipeline::{CaptureSessionConfig, CaptureSnapshot, DEFAULT_BRUTE_WINDOW, Pipeline};
use crate::{export, persist, update_notice};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

/// Everything one run needs. The console flags and the desktop form both
/// produce this, and the flag defaults below are the only defaults.
#[derive(clap::Args, Debug, Clone, PartialEq)]
pub struct Options {
    /// Save game UDP datagrams locally for troubleshooting (file must not exist).
    #[arg(long, value_name = "FILE")]
    pub record: Option<PathBuf>,

    /// Append progress and errors to this log file.
    #[arg(long, value_name = "FILE", default_value = "zzz-fetcher.log")]
    pub log: PathBuf,

    /// Only accept this region's initial pad (Europe, America, Asia, TW,HK,MO).
    #[arg(long, value_name = "REGION", value_parser = parse_region)]
    pub region: Option<String>,

    /// Brute-force anchor for session-key derivation (unix seconds, RFC3339,
    /// or `YYYY-MM-DD HH:MM:SS`). Defaults to the capture time.
    #[arg(long, value_name = "TIME")]
    pub anchor: Option<String>,

    /// Brute-force window around the anchor, in seconds (default 10).
    #[arg(long, value_name = "SECS", default_value_t = DEFAULT_BRUTE_WINDOW,
        value_parser = clap::value_parser!(i64).range(0..))]
    pub brute_window: i64,

    /// Live capture hard timeout in seconds (0 = run until Ctrl+C / completion).
    #[arg(long, value_name = "SECS", default_value_t = 600)]
    pub timeout: u64,

    /// Seconds to wait after all data is seen before auto-stopping a live capture.
    #[arg(long, value_name = "SECS", default_value_t = 5)]
    pub grace: u64,

    /// Output file for the ZOD JSON (default: zzz_export.json).
    #[arg(short, long, value_name = "FILE", default_value = "zzz_export.json")]
    pub out: PathBuf,

    /// Value written to the `source` field of the export.
    #[arg(long, value_name = "NAME", default_value = env!("CARGO_PKG_NAME"))]
    pub source: String,

    /// Stream live inventory updates to Zenless Optimizer over loopback WebSocket until stopped.
    #[arg(long)]
    pub live_import: bool,

    /// Loopback WebSocket port used when `--live-import` is enabled.
    #[arg(long, value_name = "PORT", default_value_t = live_import_contract::DEFAULT_PORT)]
    pub live_port: u16,

    /// Extra Zenless Optimizer site allowed to connect to Live Import for this
    /// launch, such as https://optimizer.example (repeatable, or separated by
    /// commas). Adds to the sites saved under More settings.
    /// https://hiranaka99.github.io, http://localhost:4200 and
    /// http://localhost:4300 are always allowed.
    #[arg(
        long = "allow-origin",
        value_name = "ORIGIN",
        value_delimiter = ',',
        value_parser = live_import_contract::parse_origin
    )]
    pub allow_origins: Vec<String>,
}

impl Default for Options {
    /// What the console tool uses when no flag is given.
    fn default() -> Self {
        #[derive(clap::Parser)]
        struct NoFlags {
            #[command(flatten)]
            options: Options,
        }
        <NoFlags as clap::Parser>::parse_from([env!("CARGO_PKG_NAME")]).options
    }
}

/// Regions the bundled protocol pair can decode, in display order.
pub fn regions() -> impl Iterator<Item = &'static str> {
    embedded_pair().regions().map(|(region, _)| region)
}

fn parse_region(s: &str) -> Result<String, String> {
    regions()
        .find(|region| region.eq_ignore_ascii_case(s))
        .map(str::to_owned)
        .ok_or_else(|| {
            let known: Vec<_> = regions().collect();
            format!("unknown region {s:?}; use one of: {}", known.join(" | "))
        })
}

/// Parse a user-supplied anchor: unix seconds or RFC3339 / `YYYY-MM-DD HH:MM:SS` (local).
pub fn parse_anchor(s: &str) -> Result<i64, String> {
    if let Ok(unix) = s.parse::<i64>() {
        return Ok(unix);
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
        return Ok(dt.timestamp());
    }
    for fmt in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S"] {
        if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(s, fmt) {
            return match naive.and_local_timezone(chrono::Local) {
                chrono::LocalResult::Single(dt) => Ok(dt.timestamp()),
                _ => Err(format!("ambiguous local time: {s}")),
            };
        }
    }
    Err(format!(
        "cannot parse anchor time: {s} (use unix seconds, RFC3339, or YYYY-MM-DD HH:MM:SS)"
    ))
}

/// Why the capture of a run ended.
#[derive(Debug)]
pub enum CaptureEnd {
    /// Every inventory section arrived and the grace period passed.
    Completed,
    Cancelled,
    TimedOut,
    /// The source had nothing more to deliver.
    SourceEnded,
    Failed(CaptureError),
}

/// Why a run produced no export.
#[derive(Debug, thiserror::Error)]
pub enum RunError {
    #[error("{0}")]
    Anchor(String),
    #[error("cannot create recording {}: {source}", .path.display())]
    Recording { path: PathBuf, source: io::Error },
    #[error(transparent)]
    Start(CaptureError),
    /// The capture broke before any inventory arrived.
    #[error("capture stopped before any inventory was received: {0}")]
    Interrupted(CaptureError),
    /// The capture ran, but no inventory response could be decoded.
    #[error(
        "No inventory could be exported; the output file was left untouched. See the capture status and log file. If capture started before login, protocol compatibility or session-key recovery needs checking; --record can save a local capture for diagnosis."
    )]
    NothingCaptured,
    #[error("cannot save export {}: {source}", .path.display())]
    Save { path: PathBuf, source: io::Error },
    #[error("{0}")]
    LiveServer(String),
    #[error("{0}")]
    NoValidBackup(String),
}

/// A saved export and how the capture behind it went.
#[derive(Debug)]
pub struct RunReport {
    pub out: PathBuf,
    pub exported: PerSection<usize>,
    /// What the exported items are made of.
    pub breakdown: export::Breakdown,
    /// Items the optimizer contract rejected; the log says why.
    pub skipped: usize,
    /// Every inventory section was received.
    pub complete: bool,
    /// Whether this run used Live Import mode.
    pub live_import: bool,
    pub end: CaptureEnd,
}

impl RunReport {
    /// The capture error that cut the run short, if one did. The export holds
    /// whatever had arrived by then.
    pub fn failure(&self) -> Option<&CaptureError> {
        match &self.end {
            CaptureEnd::Failed(error) => Some(error),
            _ => None,
        }
    }
    pub fn cancelled(&self) -> bool {
        matches!(self.end, CaptureEnd::Cancelled)
    }
}

static NEXT_RUN_ID: AtomicU64 = AtomicU64::new(1);

fn next_run_id() -> String {
    let seq = NEXT_RUN_ID.fetch_add(1, Ordering::Relaxed);
    format!(
        "run-{}-{seq}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_millis()
    )
}

/// Capture until done, stopped or failed, then export what arrived.
///
/// `open_source` is called only once the recording (if any) and Live Import
/// server (if enabled) are ready, so a bad recording path or busy port never
/// starts a privileged capture. Pass `capture::LiveSource::open` for live
/// capture. `progress` receives a snapshot about four times a second.
pub fn run<S: DatagramSource + 'static>(
    options: &Options,
    open_source: impl FnOnce() -> Result<S, CaptureError>,
    stop: &AtomicBool,
    progress: impl FnMut(CaptureSnapshot),
) -> Result<RunReport, RunError> {
    // Without an anchor, each datagram's receipt timestamp is used.
    let anchor = options
        .anchor
        .as_deref()
        .map(parse_anchor)
        .transpose()
        .map_err(RunError::Anchor)?;
    let mut pipeline = Pipeline::new(CaptureSessionConfig {
        region_filter: options.region.clone(),
        anchor_override: anchor,
        brute_window: options.brute_window,
    });

    let recording = options
        .record
        .as_ref()
        .map(|path| {
            std::fs::File::create_new(path)
                .map(io::LineWriter::new)
                .map_err(|source| RunError::Recording {
                    path: path.clone(),
                    source,
                })
        })
        .transpose()?;
    let live_server = if options.live_import {
        Some(
            LiveServer::bind_with_origins(
                options.live_port,
                next_run_id(),
                options.allow_origins.clone(),
            )
            .map_err(|err| RunError::LiveServer(err.to_string()))?,
        )
    } else {
        None
    };
    let source = match open_source() {
        Ok(source) => source,
        Err(error) => {
            if let Some(server) = live_server {
                server.shutdown();
            }
            return Err(RunError::Start(error));
        }
    };
    let mut source: Box<dyn DatagramSource> = match recording {
        Some(writer) => Box::new(capture::Recording::new(source, writer)),
        None => Box::new(source),
    };
    let limits = capture_loop::Limits {
        timeout: Duration::from_secs(options.timeout),
        grace: Duration::from_secs(options.grace),
        auto_stop: !options.live_import,
    };
    let end = capture_loop::capture(
        &mut pipeline,
        source.as_mut(),
        &limits,
        live_server.as_ref(),
        stop,
        progress,
    );
    tracing::info!("capture ended: {end:?}");
    pipeline.log_diagnostics();
    match pipeline.region() {
        Some(region) => tracing::info!("region: {region}"),
        None => tracing::warn!(
            "no login handshake could be decoded; check capture order and protocol compatibility"
        ),
    }
    if let Some(server) = live_server {
        server.shutdown();
        export_live_backup(&pipeline, end, &options.out, &options.source)
    } else {
        export(&pipeline, end, &options.out, &options.source)
    }
}

/// Save one ZOD backup from the current capture session's last complete,
/// validated inventory, or explain why the output file was left untouched.
fn export_live_backup(
    pipeline: &Pipeline,
    end: CaptureEnd,
    out: &Path,
    source: &str,
) -> Result<RunReport, RunError> {
    let Some(validated) = pipeline.last_good_inventory() else {
        return Err(no_valid_backup_error(pipeline, end));
    };
    let zood = validated.to_zood(source);
    if zood.is_empty() {
        return Err(no_valid_backup_error(pipeline, end));
    }
    if let Some(items) = pipeline.live_health().unknown_items() {
        tracing::warn!(
            "{}; saving the current capture session's last complete, validated inventory from before that arrived",
            update_notice::cause(items)
        );
    } else if matches!(pipeline.live_health(), LiveHealth::OutOfDate { .. }) {
        tracing::warn!(
            "capture had a gap after the last validated snapshot; saving the current capture session's last complete, validated inventory"
        );
    }
    if let CaptureEnd::Failed(error) = &end {
        tracing::error!(
            "capture stopped early: {error}; saving the last complete, validated inventory received so far"
        );
    }
    save_zood(out, &zood, 0, true, true, end)
}

fn no_valid_backup_error(pipeline: &Pipeline, end: CaptureEnd) -> RunError {
    // The inventory did arrive, so a later capture failure is not the reason
    // nothing was saved.
    if let Some(items) = pipeline.live_health().unknown_items() {
        let message = update_notice::no_backup(items);
        return RunError::NoValidBackup(match end {
            CaptureEnd::Failed(error) => format!("Capture stopped early: {error}. {message}"),
            _ => message,
        });
    }
    if let CaptureEnd::Failed(error) = end {
        return RunError::Interrupted(error);
    }
    let message = match pipeline.live_health() {
        LiveHealth::UnverifiableAccount => {
            "Live Import could not verify the account identity, so no Live Import backup was saved and the output file was left untouched. Turn off Live Import and run a standard JSON export if needed."
        }
        LiveHealth::OutOfDate { .. } => {
            "The current capture session has no complete, validated inventory snapshot; the output file was left untouched. Log into the game again or run a standard JSON export."
        }
        _ => {
            "No complete, validated inventory snapshot was received for the current capture session; the output file was left untouched."
        }
    };
    RunError::NoValidBackup(message.to_owned())
}

fn save_zood(
    out: &Path,
    zood: &export::Zood,
    skipped: usize,
    complete: bool,
    live_import: bool,
    end: CaptureEnd,
) -> Result<RunReport, RunError> {
    let save_error = |source| RunError::Save {
        path: out.to_owned(),
        source,
    };
    persist::save_json(out, zood).map_err(save_error)?;
    let out = std::path::absolute(out).map_err(save_error)?;
    let exported = PerSection {
        discs: zood.discs.len(),
        agents: zood.characters.len(),
        wengines: zood.wengines.len(),
    };
    let kind = if live_import {
        "Live Import backup"
    } else {
        "export"
    };
    tracing::info!(
        "Saved {kind} ({exported}) to {}. Import it in Zenless Optimizer (Settings -> Upload).",
        out.display()
    );
    Ok(RunReport {
        out,
        exported,
        breakdown: zood.breakdown(),
        skipped,
        complete,
        live_import,
        end,
    })
}

/// Save whatever the capture collected, or say precisely why there is nothing
/// to save. An empty export never replaces an existing file.
fn export(
    pipeline: &Pipeline,
    end: CaptureEnd,
    out: &Path,
    source: &str,
) -> Result<RunReport, RunError> {
    let (zood, report) = export::build_zood(pipeline.inventory(), IdMaps::get(), source);
    for message in &report.messages {
        tracing::warn!("{message}");
    }
    if zood.is_empty() {
        // A broken capture explains an empty export better than "nothing arrived".
        return Err(match end {
            CaptureEnd::Failed(error) => RunError::Interrupted(error),
            _ => RunError::NothingCaptured,
        });
    }
    let complete = pipeline.complete();
    if !complete {
        tracing::warn!("partial capture: at least one inventory response was not received");
    }
    if let CaptureEnd::Failed(error) = &end {
        tracing::error!("capture stopped early: {error}; saving the inventory received so far");
    }

    save_zood(out, &zood, report.skipped.total(), complete, false, end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kcp::ConnectionId;
    use crate::pipeline::CaptureStage;
    use crate::testutil::{
        ChannelSource, LiveSessionBuilder, ScriptedSource, datagrams, disconnected, fixture,
    };

    /// A fresh directory that is removed again when the test ends.
    struct Scratch(PathBuf);
    impl Scratch {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("zzz-run-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Options that save the export into `scratch`.
    fn options(scratch: &Scratch) -> Options {
        Options {
            out: scratch.0.join("export.json"),
            source: "fixture".into(),
            ..Options::default()
        }
    }

    /// Run `source` to its end without stopping.
    fn run_source(options: &Options, source: ScriptedSource) -> Result<RunReport, RunError> {
        run(options, || Ok(source), &AtomicBool::new(false), |_| {})
    }

    fn saved(path: &Path) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    #[test]
    fn parses_unix_anchor() {
        assert_eq!(parse_anchor("1700000000").unwrap(), 1_700_000_000);
    }

    #[test]
    fn parses_rfc3339_anchor() {
        let a = parse_anchor("2023-11-14T22:13:20Z").unwrap();
        assert_eq!(a, 1_700_000_000);
    }

    #[test]
    fn rejects_garbage_anchor() {
        assert!(parse_anchor("not-a-time").is_err());
    }

    #[test]
    fn flag_defaults_are_the_only_defaults() {
        let defaults = Options::default();
        assert_eq!((defaults.timeout, defaults.grace), (600, 5));
        assert_eq!(defaults.brute_window, DEFAULT_BRUTE_WINDOW);
        assert_eq!(defaults.source, env!("CARGO_PKG_NAME"));
        assert_eq!(
            (defaults.record, defaults.anchor, defaults.region),
            (None, None, None)
        );
        assert!(!defaults.live_import);
        assert_eq!(defaults.live_port, live_import_contract::DEFAULT_PORT);
    }

    #[test]
    fn regions_come_from_the_bundled_seeds() {
        assert_eq!(parse_region("eUrOpE").unwrap(), "Europe");
        let error = parse_region("invalid").unwrap_err();
        for region in regions() {
            assert!(error.contains(region), "{error}");
        }
    }

    #[test]
    fn a_fixture_capture_saves_the_expected_export() {
        let scratch = Scratch::new("fixture");
        let mut snapshots = Vec::new();
        let report = run(
            &options(&scratch),
            || Ok(ScriptedSource::fixture()),
            &AtomicBool::new(false),
            |snapshot| snapshots.push(snapshot),
        )
        .unwrap();
        assert!(matches!(report.end, CaptureEnd::SourceEnded));
        assert!(report.complete && report.failure().is_none());
        assert_eq!((report.exported.total(), report.skipped), (3, 0));
        assert_eq!(saved(&report.out), fixture().expected);

        assert_eq!(snapshots[0].stage, CaptureStage::WaitingForTraffic);
        let last = snapshots.last().unwrap();
        assert_eq!(last.stage, CaptureStage::Complete);
        assert!(last.sections.iter().all(|(_, count)| *count == Some(1)));
    }

    #[test]
    fn an_empty_capture_is_never_saved_over_a_previous_export() {
        let scratch = Scratch::new("empty");
        let options = options(&scratch);
        std::fs::write(&options.out, "previous export").unwrap();
        let source = ScriptedSource::new([]);
        let finished = source.finished();

        let error = run_source(&options, source).unwrap_err();
        assert!(matches!(error, RunError::NothingCaptured), "{error}");
        assert!(finished.get());
        assert_eq!(
            std::fs::read_to_string(&options.out).unwrap(),
            "previous export"
        );
    }

    #[test]
    fn a_disconnect_before_any_inventory_names_the_disconnect() {
        let scratch = Scratch::new("interrupted");
        let source = ScriptedSource::new([Err(disconnected())]);
        let finished = source.finished();

        let error = run_source(&options(&scratch), source).unwrap_err();
        assert!(matches!(error, RunError::Interrupted(_)), "{error}");
        assert!(error.to_string().contains("disconnected"), "{error}");
        assert!(finished.get());
    }

    #[test]
    fn a_disconnect_after_inventory_arrived_still_saves_the_export() {
        let scratch = Scratch::new("partial");
        let fixture = fixture();
        let steps = datagrams(&fixture)
            .into_iter()
            .map(Ok)
            .chain([Err(disconnected())]);

        let report = run_source(&options(&scratch), ScriptedSource::new(steps)).unwrap();
        assert!(report.failure().is_some());
        assert!(report.complete && !report.cancelled());
        assert_eq!((report.exported.total(), report.skipped), (3, 0));
        assert_eq!(saved(&report.out), fixture.expected);
    }

    #[test]
    fn a_stopped_run_still_finishes_its_source() {
        let scratch = Scratch::new("stopped");
        let source = ScriptedSource::fixture();
        let finished = source.finished();

        let error = run(
            &options(&scratch),
            || Ok(source),
            &AtomicBool::new(true),
            |_| {},
        )
        .unwrap_err();
        assert!(matches!(error, RunError::NothingCaptured), "{error}");
        assert!(finished.get());
    }

    #[test]
    fn a_cleanup_failure_never_masks_the_failure_that_ended_the_capture() {
        let scratch = Scratch::new("cleanup-after-failure");
        let source = ScriptedSource::new([Err(disconnected())]).failing_finish("cleanup failure");

        let error = run_source(&options(&scratch), source).unwrap_err();
        assert!(error.to_string().contains("disconnected"), "{error}");
    }

    #[test]
    fn a_cleanup_failure_after_a_clean_end_is_the_reported_failure() {
        let scratch = Scratch::new("cleanup-after-end");
        let source = ScriptedSource::new([]).failing_finish("cleanup failure");

        let error = run_source(&options(&scratch), source).unwrap_err();
        assert!(matches!(error, RunError::Interrupted(_)), "{error}");
        assert!(error.to_string().contains("cleanup failure"), "{error}");
    }

    #[test]
    fn a_recording_holds_every_datagram_the_run_received() {
        let scratch = Scratch::new("recording");
        let record = scratch.0.join("recording.jsonl");
        let options = Options {
            record: Some(record.clone()),
            ..options(&scratch)
        };

        let report = run_source(&options, ScriptedSource::fixture()).unwrap();
        assert!(report.complete);
        let recorded = std::fs::read_to_string(&record).unwrap();
        assert_eq!(recorded.lines().count(), fixture().datagrams.len());
    }

    #[test]
    fn an_existing_recording_is_kept_and_the_capture_never_opens() {
        let scratch = Scratch::new("existing-recording");
        let record = scratch.0.join("recording.jsonl");
        std::fs::write(&record, "earlier recording").unwrap();
        let options = Options {
            record: Some(record.clone()),
            ..options(&scratch)
        };
        let mut opened = false;

        let error = run(
            &options,
            || {
                opened = true;
                Ok(ScriptedSource::fixture())
            },
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap_err();
        assert!(matches!(error, RunError::Recording { .. }), "{error}");
        assert!(!opened);
        assert_eq!(
            std::fs::read_to_string(&record).unwrap(),
            "earlier recording"
        );
    }

    #[test]
    fn a_source_that_cannot_open_is_a_start_error() {
        let scratch = Scratch::new("no-source");
        let error = run(
            &options(&scratch),
            || Err::<ScriptedSource, _>(CaptureError::Backend("run as administrator".into())),
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap_err();
        assert!(matches!(error, RunError::Start(_)), "{error}");
    }

    fn connect_live_ws(
        endpoint: &str,
        origin: &str,
    ) -> tungstenite::WebSocket<std::net::TcpStream> {
        let addr_str = endpoint
            .strip_prefix("ws://")
            .and_then(|s| s.strip_suffix("/ws"))
            .expect("valid ws endpoint");
        let addr: std::net::SocketAddr = addr_str.parse().unwrap();
        let stream = std::net::TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let req = tungstenite::http::Request::builder()
            .method("GET")
            .uri(endpoint)
            .header("Host", addr_str)
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header(
                "Sec-WebSocket-Key",
                tungstenite::handshake::client::generate_key(),
            )
            .header("Origin", origin)
            .body(())
            .unwrap();
        tungstenite::client(req, stream).unwrap().0
    }

    fn recv_live_msg(
        ws: &mut tungstenite::WebSocket<std::net::TcpStream>,
    ) -> live_import_contract::ServerMessage {
        loop {
            match ws.read().unwrap() {
                tungstenite::Message::Text(text) => {
                    return live_import_contract::parse_and_validate_server_message(text.as_str())
                        .unwrap();
                }
                tungstenite::Message::Ping(_) | tungstenite::Message::Pong(_) => continue,
                other => panic!("unexpected ws frame: {other:?}"),
            }
        }
    }

    fn feed_verified_complete(
        tx: &std::sync::mpsc::Sender<crate::capture::TimedDatagram>,
        builder: &mut LiveSessionBuilder,
        uid: u32,
        disc_uid: u32,
        wengine_uid: u32,
    ) {
        use crate::capture::TimedDatagram;
        use crate::frame::Direction;
        for payload in [
            builder.login(Some(uid), Some(0)),
            builder.dummy_probe(),
            builder.wengines_rsp(&[(wengine_uid, 12001, 50)]),
            builder.discs_rsp(&[(disc_uid, 31041, 0)]),
            builder.agents_rsp(&[(1021, 50, wengine_uid, &[disc_uid])]),
        ] {
            tx.send(TimedDatagram {
                direction: Direction::Incoming,
                timestamp: builder.anchor,
                payload,
            })
            .unwrap();
        }
    }

    #[test]
    fn ordinary_file_mode_auto_stops_allows_partial_and_has_no_live_listener() {
        let scratch = Scratch::new("ordinary-auto-stop");
        let (tx, source) = ChannelSource::pair();
        let finished = source.finished();
        let mut opts = options(&scratch);
        opts.live_import = false;
        opts.grace = 0;
        opts.timeout = 30;

        for poll in datagrams(&fixture()) {
            if let crate::capture::Poll::Datagram(d) = poll {
                tx.send(d).unwrap();
            }
        }
        // Keep `tx` alive without sending End: ordinary mode must still auto-stop.
        let mut snapshots = Vec::new();
        let report = run(
            &opts,
            || Ok(source),
            &AtomicBool::new(false),
            |snap| snapshots.push(snap),
        )
        .unwrap();
        drop(tx);
        assert!(matches!(report.end, CaptureEnd::Completed));
        assert!(!report.live_import);
        assert!(report.complete);
        assert!(finished.get());
        assert!(snapshots.iter().all(|s| s.live.is_none()));

        // Partial inventory (login + discs only) is still exported in ordinary mode.
        let partial_opts = Options {
            out: scratch.0.join("partial.json"),
            live_import: false,
            ..options(&scratch)
        };
        let mut b = LiveSessionBuilder::new(
            ConnectionId {
                conversation: 1,
                token: 1,
            },
            "Europe",
            0x1111_2222_3333_4444,
            1_750_000_000,
        );
        let anchor = b.anchor;
        let partial_source = ScriptedSource::new([
            Ok(LiveSessionBuilder::incoming_poll(
                anchor,
                b.login(Some(1001), Some(0)),
            )),
            Ok(LiveSessionBuilder::incoming_poll(anchor, b.dummy_probe())),
            Ok(LiveSessionBuilder::incoming_poll(
                anchor,
                b.discs_rsp(&[(100, 31041, 0)]),
            )),
        ]);
        let partial = run_source(&partial_opts, partial_source).unwrap();
        assert!(!partial.live_import);
        assert!(!partial.complete);
        assert_eq!(partial.exported.discs, 1);
        assert_eq!(partial.exported.agents, 0);
    }

    #[test]
    fn live_import_runs_continuously_survives_browser_disconnect_and_saves_backup_on_stop() {
        use live_import_contract::{LeaseRole, ServerMessage, SessionState};
        use std::sync::Arc;
        use std::sync::atomic::Ordering;

        let scratch = Scratch::new("live-continuous");
        let opts = Options {
            live_import: true,
            live_port: 0,
            timeout: 1,
            grace: 0,
            ..options(&scratch)
        };
        let (tx, source) = ChannelSource::pair();
        let finished = source.finished();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_worker = Arc::clone(&stop);
        let (snap_tx, snap_rx) = std::sync::mpsc::channel();
        let run_opts = opts.clone();

        let handle = std::thread::spawn(move || {
            run(
                &run_opts,
                || Ok(source),
                &stop_worker,
                move |snap| {
                    let _ = snap_tx.send(snap);
                },
            )
        });

        let mut b = LiveSessionBuilder::new(
            ConnectionId {
                conversation: 10,
                token: 1,
            },
            "Europe",
            0x1234_5678_9ABC_DEF0,
            1_750_000_000,
        );
        feed_verified_complete(&tx, &mut b, 100042, 100, 55);

        let live_snap = loop {
            let snap = snap_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            if let Some(live) = snap.live
                && live.health == LiveHealth::Live
                && live.published_seq == 1
            {
                break live;
            }
        };
        assert_eq!(live_snap.capture_session, 1);
        assert!(live_snap.has_backup_candidate);

        // Must remain running well past grace (0s) and timeout (1s).
        std::thread::sleep(Duration::from_millis(1200));
        assert!(
            !handle.is_finished(),
            "Live Import must not auto-stop on completion or timeout"
        );

        let mut ws = connect_live_ws(&live_snap.endpoint, "https://hiranaka99.github.io");
        assert!(matches!(recv_live_msg(&mut ws), ServerMessage::Hello(_)));
        let ServerMessage::Lease(lease) = recv_live_msg(&mut ws) else {
            panic!("expected Lease");
        };
        assert_eq!(lease.role, LeaseRole::Active);
        let ServerMessage::Status(status) = recv_live_msg(&mut ws) else {
            panic!("expected Status");
        };
        assert_eq!(status.state, SessionState::Ready);
        let ServerMessage::Snapshot(snapshot) = recv_live_msg(&mut ws) else {
            panic!("expected Snapshot");
        };
        assert_eq!(snapshot.discs.len(), 1);

        loop {
            let snap = snap_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            if snap.live.as_ref().and_then(|l| l.active_origin.as_deref())
                == Some("https://hiranaka99.github.io")
            {
                break;
            }
        }

        // Disconnecting browser must NOT stop capture.
        let _ = ws.close(None);
        drop(ws);
        loop {
            let snap = snap_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            if snap
                .live
                .as_ref()
                .is_some_and(|l| l.active_origin.is_none())
            {
                break;
            }
        }
        assert!(
            !handle.is_finished(),
            "closing the browser must leave capture running"
        );

        // Further in-session delta updates the backup candidate.
        tx.send(crate::capture::TimedDatagram {
            direction: crate::frame::Direction::Incoming,
            timestamp: b.anchor,
            payload: b.player_sync(&[(101, 31042, 3)], &[], &[]),
        })
        .unwrap();
        loop {
            let snap = snap_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            if let Some(live) = snap.live
                && live.published_seq == 2
            {
                break;
            }
        }

        // Stop saves exactly one ZOD backup and releases the listener port.
        stop.store(true, Ordering::Relaxed);
        let report = handle.join().unwrap().unwrap();
        assert!(report.live_import);
        assert!(report.cancelled());
        assert!(report.complete);
        assert_eq!(report.exported.discs, 2);
        assert!(finished.get());

        let addr_str = live_snap
            .endpoint
            .strip_prefix("ws://")
            .and_then(|s| s.strip_suffix("/ws"))
            .unwrap();
        std::net::TcpListener::bind(addr_str).expect("listener port must be released after Stop");

        let json = saved(&opts.out);
        assert_eq!(json["format"], "ZOD");
        assert_eq!(json["discs"].as_array().unwrap().len(), 2);
        assert_eq!(std::fs::read_dir(&scratch.0).unwrap().count(), 1);
    }

    #[test]
    fn live_import_account_switch_complete_a_to_incomplete_b_leaves_no_a_data_and_keeps_existing_file()
     {
        use std::sync::Arc;
        use std::sync::atomic::Ordering;

        let scratch = Scratch::new("live-account-switch");
        let opts = Options {
            live_import: true,
            live_port: 0,
            ..options(&scratch)
        };
        std::fs::write(&opts.out, "previous backup").unwrap();

        let (tx, source) = ChannelSource::pair();
        let finished = source.finished();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_worker = Arc::clone(&stop);
        let (snap_tx, snap_rx) = std::sync::mpsc::channel();
        let run_opts = opts.clone();

        let handle = std::thread::spawn(move || {
            run(
                &run_opts,
                || Ok(source),
                &stop_worker,
                move |snap| {
                    let _ = snap_tx.send(snap);
                },
            )
        });

        let mut a = LiveSessionBuilder::new(
            ConnectionId {
                conversation: 1,
                token: 1,
            },
            "Europe",
            0x1111_2222_3333_4444,
            1_750_000_000,
        );
        feed_verified_complete(&tx, &mut a, 100001, 100, 55);
        loop {
            let snap = snap_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            if snap
                .live
                .as_ref()
                .is_some_and(|l| l.capture_session == 1 && l.has_backup_candidate)
            {
                break;
            }
        }

        // Switch to incomplete account B (login + wengines only, missing discs & agents).
        let mut b = LiveSessionBuilder::new(
            ConnectionId {
                conversation: 2,
                token: 2,
            },
            "Asia",
            0x5555_6666_7777_8888,
            1_750_000_000,
        );
        for payload in [
            b.login(Some(200002), Some(0)),
            b.dummy_probe(),
            b.wengines_rsp(&[(99, 12001, 60)]),
        ] {
            tx.send(crate::capture::TimedDatagram {
                direction: crate::frame::Direction::Incoming,
                timestamp: b.anchor,
                payload,
            })
            .unwrap();
        }
        loop {
            let snap = snap_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            if snap
                .live
                .as_ref()
                .is_some_and(|l| l.capture_session == 2 && !l.has_backup_candidate)
            {
                break;
            }
        }

        stop.store(true, Ordering::Relaxed);
        let error = handle.join().unwrap().unwrap_err();
        assert!(matches!(error, RunError::NoValidBackup(_)), "{error}");
        assert!(finished.get());
        assert_eq!(
            std::fs::read_to_string(&opts.out).unwrap(),
            "previous backup"
        );
    }

    #[test]
    fn live_import_capture_gap_within_same_login_saves_last_good_snapshot() {
        let scratch = Scratch::new("live-gap-same-login");
        let opts = Options {
            live_import: true,
            live_port: 0,
            ..options(&scratch)
        };
        let mut b = LiveSessionBuilder::new(
            ConnectionId {
                conversation: 5,
                token: 1,
            },
            "Europe",
            0x1111_2222_3333_4444,
            1_750_000_000,
        );
        let steps = b
            .complete_polls(Some(4242), 100, 55)
            .into_iter()
            .chain([Ok(crate::capture::Poll::Idle)]);
        let source = ScriptedSource::new(steps).with_loss_after(
            6,
            "PktMon capture buffer loss: 1 missed read / 0 missed write",
        );

        let mut snapshots = Vec::new();
        let report = run(
            &opts,
            || Ok(source),
            &AtomicBool::new(false),
            |snap| snapshots.push(snap),
        )
        .unwrap();
        assert!(report.live_import);
        assert!(report.complete);
        assert_eq!(
            report.exported,
            PerSection {
                discs: 1,
                agents: 1,
                wengines: 1,
            }
        );
        assert!(snapshots.iter().any(|s| matches!(
            s.live.as_ref().map(|l| &l.health),
            Some(LiveHealth::OutOfDate { .. })
        )));
        assert_eq!(saved(&opts.out)["discs"].as_array().unwrap().len(), 1);
    }

    /// Items delivered on top of a valid inventory, each with its uid (an
    /// Agent has none), game id and level.
    #[derive(Clone, Copy, Default)]
    struct Extra<'a> {
        discs: &'a [(u32, u32, u32)],
        wengines: &'a [(u32, u32, u32)],
        agents: &'a [(u32, u32, u32, &'a [u32])],
    }

    /// Run a login with `login` items, then `play` items during play, then
    /// `end`. Returns the result with everything written to the log.
    fn run_login(
        options: &Options,
        login: Extra<'_>,
        play: Option<Extra<'_>>,
        end: Option<CaptureError>,
    ) -> (Result<RunReport, RunError>, String) {
        #[derive(Clone, Default)]
        struct Log(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
        impl io::Write for Log {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let mut b = LiveSessionBuilder::new(
            ConnectionId {
                conversation: 9,
                token: 1,
            },
            "Europe",
            0x1111_2222_3333_4444,
            1_750_000_000,
        );
        let mut packets = vec![
            b.login(Some(4242), Some(0)),
            b.dummy_probe(),
            b.wengines_rsp(&[&[(55, 12001, 50)], login.wengines].concat()),
            b.discs_rsp(&[&[(100, 31041, 0)], login.discs].concat()),
            b.agents_rsp(&[&[(1021, 50, 55, &[100][..])], login.agents].concat()),
        ];
        packets.extend(play.map(|play| b.player_sync(play.discs, play.wengines, play.agents)));
        let anchor = b.anchor;
        let source = ScriptedSource::new(
            packets
                .into_iter()
                .map(|packet| Ok(LiveSessionBuilder::incoming_poll(anchor, packet)))
                .chain(end.map(Err)),
        );
        let log = Log::default();
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        let result = tracing::subscriber::with_default(subscriber, || run_source(options, source));
        let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
        (result, log)
    }

    #[test]
    fn unknown_items_ask_for_an_update_while_a_standard_export_skips_them() {
        let scratch = Scratch::new("live-unknown-item");
        let live = Options {
            live_import: true,
            live_port: 0,
            ..options(&scratch)
        };
        let new_agent = Extra {
            agents: &[(9999, 50, 0, &[])],
            ..Extra::default()
        };
        let cases = [
            ("Agent 9999", new_agent),
            (
                "W-Engine 14999",
                Extra {
                    wengines: &[(56, 14999, 50)],
                    ..Extra::default()
                },
            ),
            (
                "Drive Disc set 39900",
                Extra {
                    discs: &[(101, 39941, 0)],
                    ..Extra::default()
                },
            ),
        ];
        for (name, extra) in cases {
            let cause = format!("This version of ZZZ-Fetcher doesn't know {name} yet");
            let update = format!(
                "Update ZZZ-Fetcher; logging in again won't help. Get the latest version ({}).",
                update_notice::RELEASES_URL
            );
            let warning = format!(
                "WARN {}: Live Import needs an app update: {cause}. {update}",
                "zzz_fetcher::run::capture_loop"
            );

            // At login there is nothing to save.
            std::fs::write(&live.out, "keep-me").unwrap();
            let (result, log) = run_login(&live, extra, None, None);
            let error = result.unwrap_err().to_string();
            assert!(error.starts_with(&format!("{cause}, so no")), "{error}");
            assert!(error.contains(&update), "{error}");
            assert!(log.contains(&warning), "{log}");
            assert!(!format!("{error}{log}").contains("Log into the game again"));
            assert_eq!(std::fs::read_to_string(&live.out).unwrap(), "keep-me");

            // During play the inventory from before the item is saved on Stop.
            let (result, log) = run_login(&live, Extra::default(), Some(extra), None);
            assert_eq!(result.unwrap().exported.total(), 3);
            assert!(log.contains(&warning), "{log}");
            assert!(log.contains("from before that arrived"), "{log}");
            assert!(!log.contains("capture had a gap"), "{log}");

            // The advice's fallback is real: a standard export of the same
            // login works.
            let file = Options {
                live_import: false,
                ..live.clone()
            };
            let (result, log) = run_login(&file, extra, None, None);
            let report = result.unwrap();
            assert!(report.complete);
            assert_eq!((report.exported.total(), report.skipped), (3, 1));
            assert!(!log.contains("Live Import"), "{log}");
        }

        // A capture that then fails still explains why nothing was saved.
        std::fs::write(&live.out, "keep-me").unwrap();
        let (result, _) = run_login(&live, new_agent, None, Some(disconnected()));
        let error = result.unwrap_err().to_string();
        assert!(error.starts_with("Capture stopped early: "), "{error}");
        assert!(error.contains("doesn't know Agent 9999 yet"), "{error}");

        // Damaged at login: a fresh login is still the way out.
        let damaged = Extra {
            agents: &[(1011, 61, 0, &[])],
            ..Extra::default()
        };
        let (result, log) = run_login(&live, damaged, None, None);
        let error = result.unwrap_err().to_string();
        assert!(error.contains("Log into the game again"), "{error}");
        assert!(!log.contains("Update ZZZ-Fetcher"), "{log}");
        assert_eq!(std::fs::read_to_string(&live.out).unwrap(), "keep-me");
    }

    #[test]
    fn live_import_preserves_existing_file_on_empty_incomplete_unverifiable_and_failed_write() {
        // Empty capture
        let scratch = Scratch::new("live-preserves");
        let base_opts = Options {
            live_import: true,
            live_port: 0,
            ..options(&scratch)
        };
        std::fs::write(&base_opts.out, "keep-me").unwrap();
        let err = run_source(&base_opts, ScriptedSource::new([])).unwrap_err();
        assert!(matches!(err, RunError::NoValidBackup(_)), "{err}");
        assert_eq!(std::fs::read_to_string(&base_opts.out).unwrap(), "keep-me");

        // Incomplete login
        let mut b = LiveSessionBuilder::new(
            ConnectionId {
                conversation: 7,
                token: 1,
            },
            "Europe",
            0x2222_3333_4444_5555,
            1_750_000_000,
        );
        let anchor = b.anchor;
        let err = run_source(
            &base_opts,
            ScriptedSource::new([
                Ok(LiveSessionBuilder::incoming_poll(
                    anchor,
                    b.login(Some(777), Some(0)),
                )),
                Ok(LiveSessionBuilder::incoming_poll(anchor, b.dummy_probe())),
                Ok(LiveSessionBuilder::incoming_poll(
                    anchor,
                    b.discs_rsp(&[(100, 31041, 0)]),
                )),
            ]),
        )
        .unwrap_err();
        assert!(matches!(err, RunError::NoValidBackup(_)), "{err}");
        assert_eq!(std::fs::read_to_string(&base_opts.out).unwrap(), "keep-me");

        // Unverifiable account (fixture lacks UID)
        let err = run_source(&base_opts, ScriptedSource::fixture()).unwrap_err();
        assert!(matches!(err, RunError::NoValidBackup(_)), "{err}");
        assert_eq!(std::fs::read_to_string(&base_opts.out).unwrap(), "keep-me");

        // Capture error before snapshot
        let err = run_source(&base_opts, ScriptedSource::new([Err(disconnected())])).unwrap_err();
        assert!(matches!(err, RunError::Interrupted(_)), "{err}");
        assert_eq!(std::fs::read_to_string(&base_opts.out).unwrap(), "keep-me");

        // Failed write: nonexistent parent directory
        let missing_dir_opts = Options {
            out: scratch.0.join("missing-subdir").join("export.json"),
            ..base_opts.clone()
        };
        let err = run_source(
            &missing_dir_opts,
            ScriptedSource::new(b.complete_polls(Some(777), 100, 55)),
        )
        .unwrap_err();
        assert!(matches!(err, RunError::Save { .. }), "{err}");

        // Failed write: read-only existing file stays untouched
        let ro_path = scratch.0.join("readonly.json");
        std::fs::write(&ro_path, "readonly backup").unwrap();
        let mut perms = std::fs::metadata(&ro_path).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&ro_path, perms).unwrap();
        let ro_opts = Options {
            out: ro_path.clone(),
            ..base_opts.clone()
        };
        let ro_res = run_source(
            &ro_opts,
            ScriptedSource::new(b.complete_polls(Some(777), 100, 55)),
        );
        let mut writable = std::fs::metadata(&ro_path).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        writable.set_readonly(false);
        std::fs::set_permissions(&ro_path, writable).unwrap();
        assert!(matches!(ro_res, Err(RunError::Save { .. })), "{ro_res:?}");
        assert_eq!(
            std::fs::read_to_string(&ro_path).unwrap(),
            "readonly backup"
        );

        // Busy WebSocket port fails with RunError::LiveServer before opening source.
        let occupied = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let busy_port = occupied.local_addr().unwrap().port();
        let mut opened = false;
        let busy_opts = Options {
            live_port: busy_port,
            ..base_opts
        };
        let err = run(
            &busy_opts,
            || {
                opened = true;
                Ok(ScriptedSource::new([]))
            },
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap_err();
        assert!(matches!(err, RunError::LiveServer(_)), "{err}");
        assert!(!opened);
    }

    #[test]
    fn live_import_stop_closes_client_with_1001_releases_listener_and_writes_one_zod() {
        use live_import_contract::{CLOSE_GOING_AWAY, ServerMessage};
        use std::sync::Arc;
        use std::sync::atomic::Ordering;

        let scratch = Scratch::new("live-stop-1001");
        let opts = Options {
            live_import: true,
            live_port: 0,
            ..options(&scratch)
        };
        let (tx, source) = ChannelSource::pair();
        let finished = source.finished();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_worker = Arc::clone(&stop);
        let (snap_tx, snap_rx) = std::sync::mpsc::channel();
        let run_opts = opts.clone();

        let handle = std::thread::spawn(move || {
            run(
                &run_opts,
                || Ok(source),
                &stop_worker,
                move |snap| {
                    let _ = snap_tx.send(snap);
                },
            )
        });

        let mut b = LiveSessionBuilder::new(
            ConnectionId {
                conversation: 8,
                token: 1,
            },
            "Europe",
            0x3333_4444_5555_6666,
            1_750_000_000,
        );
        feed_verified_complete(&tx, &mut b, 9999, 100, 55);
        let endpoint = loop {
            let snap = snap_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            if let Some(live) = snap.live
                && live.health == LiveHealth::Live
            {
                break live.endpoint;
            }
        };

        let mut ws = connect_live_ws(&endpoint, "http://localhost:4300");
        assert!(matches!(recv_live_msg(&mut ws), ServerMessage::Hello(_)));
        assert!(matches!(recv_live_msg(&mut ws), ServerMessage::Lease(_)));
        assert!(matches!(recv_live_msg(&mut ws), ServerMessage::Status(_)));
        assert!(matches!(recv_live_msg(&mut ws), ServerMessage::Snapshot(_)));

        // Trigger the shared stop signal (Stop button / window close / Ctrl+C).
        stop.store(true, Ordering::Relaxed);
        let close = loop {
            match ws.read().unwrap() {
                tungstenite::Message::Close(frame) => break frame.expect("close code"),
                tungstenite::Message::Ping(_) | tungstenite::Message::Pong(_) => continue,
                other => panic!("expected 1001 Close frame, got {other:?}"),
            }
        };
        assert_eq!(u16::from(close.code), CLOSE_GOING_AWAY);

        let report = handle.join().unwrap().unwrap();
        assert!(report.live_import);
        assert!(finished.get());
        let addr_str = endpoint
            .strip_prefix("ws://")
            .and_then(|s| s.strip_suffix("/ws"))
            .unwrap();
        std::net::TcpListener::bind(addr_str).expect("port must be free after Stop");
        assert_eq!(saved(&opts.out)["characters"].as_array().unwrap().len(), 1);
        assert_eq!(std::fs::read_dir(&scratch.0).unwrap().count(), 1);
    }
}
