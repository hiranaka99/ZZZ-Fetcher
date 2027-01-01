//! One capture run, from opening the capture source to the saved export.
//! Shared by the console tool and the desktop worker.
mod capture_loop;

use crate::assets::{IdMaps, embedded_pair};
use crate::capture::{self, CaptureError, DatagramSource};
use crate::inventory::{LiveHealth, LiveTracker, PerSection};
use crate::live_server::LiveServer;
use crate::pipeline::{CaptureSessionConfig, CaptureSnapshot, DEFAULT_BRUTE_WINDOW, Pipeline};
use crate::pull_history::Collector;
use crate::saved_pulls::SavedPulls;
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

    /// File export timeout in seconds (0 disables it). Ignored during Live Import.
    #[arg(long, value_name = "SECS", default_value_t = 600)]
    pub timeout: u64,

    /// Seconds to wait after file export data arrives. Ignored during Live Import.
    #[arg(long, value_name = "SECS", default_value_t = 5)]
    pub grace: u64,

    /// Output file for the ZOD JSON (default: zzz_export.json).
    #[arg(short, long, value_name = "FILE", default_value = "zzz_export.json")]
    pub out: PathBuf,

    /// Value written to the `source` field of the export.
    #[arg(long, value_name = "NAME", default_value = env!("CARGO_PKG_NAME"))]
    pub source: String,

    /// Stream live inventory updates to Zenless Companion over loopback WebSocket until stopped.
    #[arg(long)]
    pub live_import: bool,

    /// Loopback WebSocket port used when `--live-import` is enabled.
    #[arg(long, value_name = "PORT", default_value_t = live_import_contract::DEFAULT_PORT)]
    pub live_port: u16,

    /// Also save the pull history. Open Search History in the game during the
    /// capture; the pulls are then requested from HoYoverse with the temporary
    /// access key the game receives. A file export waits for them.
    #[arg(long)]
    pub pull_history: bool,

    /// Extra Zenless Companion site allowed to connect to Live Import for this
    /// launch, such as https://optimizer.example (repeatable, or separated by
    /// commas).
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

impl Options {
    pub fn validate_destinations(&self) -> Result<(), String> {
        crate::destinations::validate(&self.out, &self.log, self.record.as_deref())
    }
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
    /// Everything asked for arrived and the grace period passed.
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
    Destinations(String),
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
    options
        .validate_destinations()
        .map_err(RunError::Destinations)?;
    // Without an anchor, each datagram's receipt timestamp is used.
    let anchor = options
        .anchor
        .as_deref()
        .map(parse_anchor)
        .transpose()
        .map_err(RunError::Anchor)?;
    let mut pipeline = Pipeline::new(
        CaptureSessionConfig {
            region_filter: options.region.clone(),
            anchor_override: anchor,
            brute_window: options.brute_window,
        },
        options.live_import,
    );
    let saved = SavedPulls::load(&options.out, chrono::Utc::now().timestamp());
    if let Some(saved) = &saved {
        match saved.pull_count() {
            Some(count) => tracing::info!("the previous export has {count} pulls"),
            None => {
                tracing::info!("the pulls in the previous export can't be read by this version")
            }
        }
    }
    pipeline.continue_from(saved);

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
    let source = open_source().map_err(RunError::Start)?;
    let mut source: Box<dyn DatagramSource> = match recording {
        Some(writer) => Box::new(capture::Recording::new(source, writer)),
        None => Box::new(source),
    };
    let mut history = options.pull_history.then(|| {
        pipeline.want_pull_history();
        Collector::new(embedded_pair())
    });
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
        history.as_mut(),
        stop,
        progress,
    );
    tracing::info!("capture ended: {end:?}");
    if let Some(history) = history {
        history.finish();
    }
    pipeline.log_diagnostics();
    match pipeline.region() {
        Some(region) => tracing::info!("region: {region}"),
        None => tracing::warn!(
            name: crate::logging::CAPTURE_RESULT,
            "no login handshake could be decoded; check capture order and protocol compatibility"
        ),
    }
    if let Some(server) = live_server {
        server.shutdown();
    }
    if let Some(tracker) = pipeline.live_tracker() {
        export_live_backup(&pipeline, tracker, end, &options.out, &options.source)
    } else {
        export(&pipeline, end, &options.out, &options.source)
    }
}

/// Save one ZOD backup from the current capture session's last complete,
/// validated inventory, or explain why the output file was left untouched.
fn export_live_backup(
    pipeline: &Pipeline,
    tracker: &LiveTracker,
    end: CaptureEnd,
    out: &Path,
    source: &str,
) -> Result<RunReport, RunError> {
    let Some(validated) = tracker.backup_candidate() else {
        return Err(no_valid_backup_error(tracker, end));
    };
    let mut zood = validated.to_zood(source);
    zood.account_data = pipeline.export_account_data();
    if let Some(items) = tracker.health().unknown_items() {
        tracing::warn!(
            "{}; saving the current capture session's last complete, validated inventory from before that arrived",
            update_notice::cause(items)
        );
    } else if matches!(tracker.health(), LiveHealth::OutOfDate { .. }) {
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

fn no_valid_backup_error(tracker: &LiveTracker, end: CaptureEnd) -> RunError {
    // The inventory did arrive, so a later capture failure is not the reason
    // nothing was saved.
    if let Some(items) = tracker.health().unknown_items() {
        let message = update_notice::no_backup(items);
        return RunError::NoValidBackup(match end {
            CaptureEnd::Failed(error) => format!("Capture stopped early: {error}. {message}"),
            _ => message,
        });
    }
    if let CaptureEnd::Failed(error) = end {
        return RunError::Interrupted(error);
    }
    let message = match tracker.health() {
        LiveHealth::Live => {
            "The verified inventory is empty. No backup was saved and the output file was left untouched."
        }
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
    // The Run's initial history guides fetching, but the file we are about
    // to replace may have appeared or changed while we were capturing.
    if let Some(saved) = SavedPulls::load(out, chrono::Utc::now().timestamp()) {
        let history = zood
            .account_data
            .as_ref()
            .and_then(|data| data.pull_history.as_ref());
        if let Some(copy) = saved
            .keep_file_unless_in(history, out)
            .map_err(save_error)?
        {
            tracing::warn!(
                "Your previous export may contain pulls missing from this one. That file was kept as {}.",
                copy.display()
            );
        }
    }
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
        "Saved {kind} ({exported}) to {}. Import it in Zenless Companion (Settings -> Upload).",
        out.display()
    );
    match &zood.account_data {
        Some(data) => tracing::info!(
            "Account data included: {}",
            crate::account_data::summary(data)
        ),
        None => tracing::info!("No account data arrived; the file holds gear and Agents only"),
    }
    Ok(RunReport {
        out,
        exported,
        breakdown: export::Breakdown::of_export(zood),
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
    let (mut zood, report) = export::build_zood(pipeline.inventory(), IdMaps::get(), source);
    zood.account_data = pipeline.export_account_data();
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
        tracing::warn!(
            name: crate::logging::CAPTURE_RESULT,
            "partial capture: at least one inventory response was not received"
        );
    }
    if let CaptureEnd::Failed(error) = &end {
        tracing::error!("capture stopped early: {error}; saving the inventory received so far");
    }

    save_zood(out, &zood, report.skipped.total(), complete, false, end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::{Poll, TimedDatagram};
    use crate::kcp::ConnectionId;
    use crate::pipeline::{CaptureStage, LiveSnapshot};
    use crate::proto::{FieldValue, UfsField};
    use crate::testutil::{
        ChannelSource, LiveSessionBuilder, LogSink, ScriptedSource, SessionPolls, connect_client,
        datagrams, disconnected, fixture, recv_server_msg,
    };
    use std::net::{SocketAddr, TcpListener};
    use std::sync::{Arc, mpsc};
    use std::thread;
    use std::time::Instant;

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
        assert!(!defaults.live_import && !defaults.pull_history);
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
    fn rejects_recording_alias_before_opening_source_or_recording() {
        let scratch = Scratch::new("aliased-record");
        let mut opts = options(&scratch);
        opts.record = Some(opts.out.clone());
        let error = run::<ScriptedSource>(
            &opts,
            || panic!("capture started"),
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap_err();
        assert!(matches!(error, RunError::Destinations(_)));
        assert!(!opts.out.exists());
    }

    #[test]
    fn a_source_that_cannot_open_releases_the_live_listener() {
        let scratch = Scratch::new("no-source");
        let addr = TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap();
        let opts = Options {
            live_port: addr.port(),
            ..live_options(&scratch)
        };
        let error = run(
            &opts,
            || Err::<ScriptedSource, _>(CaptureError::Backend("run as administrator".into())),
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap_err();
        assert!(matches!(error, RunError::Start(_)), "{error}");
        TcpListener::bind(addr).expect("failed capture startup must release the listener");
    }

    fn live_options(scratch: &Scratch) -> Options {
        Options {
            live_import: true,
            live_port: 0,
            ..options(scratch)
        }
    }

    fn europe_session(conversation: u32, server_key: u64) -> LiveSessionBuilder {
        LiveSessionBuilder::new(
            ConnectionId {
                conversation,
                token: 1,
            },
            "Europe",
            server_key,
            1_750_000_000,
        )
    }

    #[test]
    fn both_kinds_of_saved_file_carry_the_account_data() {
        for live_import in [false, true] {
            let scratch = Scratch::new(&format!("account-data-{live_import}"));
            let options = Options {
                live_import,
                live_port: 0,
                ..options(&scratch)
            };
            let mut session = europe_session(1, 0x1234);
            let level = session.pair.account_data().level.unwrap();
            let player = vec![UfsField {
                number: level.level,
                value: FieldValue::Varint(60),
            }];
            let profile = UfsField {
                number: level.player_field,
                value: FieldValue::Message(player),
            };
            let mut polls: Vec<_> = session.complete_polls(Some(100), 10, 20).into();
            let packet = session.encode_session_msg(level.cmd, &[profile]);
            polls.push(Ok(LiveSessionBuilder::incoming_poll(
                session.anchor,
                packet,
            )));

            run_source(&options, ScriptedSource::new(polls)).unwrap();
            let file = saved(&options.out);
            assert_eq!(file["accountData"]["interKnotLevel"], 60);
            assert_eq!(file["discs"].as_array().unwrap().len(), 1);
        }
    }

    #[test]
    fn a_run_protects_pull_history_that_appears_during_capture() {
        let readable = serde_json::json!({"accountData": {
            "version": 1,
            "pullHistory": {
                "channels": [{"type": 3, "readAt": 99}],
                "pulls": [{"id": "7", "channelType": 3, "itemId": 1011, "rank": 3, "time": 10}]
            }
        }})
        .to_string();
        for (name, previous) in [
            ("readable", readable.as_str()),
            (
                "interrupted",
                r#"{"accountData":{"version":1,"pullHistory":{"pulls":["#,
            ),
        ] {
            let scratch = Scratch::new(&format!("late-{name}"));
            let options = options(&scratch);
            run(
                &options,
                || Ok(ScriptedSource::fixture()),
                &AtomicBool::new(false),
                |snapshot| {
                    if snapshot.stage == CaptureStage::Complete {
                        std::fs::write(&options.out, previous).unwrap();
                    }
                },
            )
            .unwrap();
            assert_eq!(saved(&options.out), fixture().expected);
            let aside = scratch.0.join("export-old-pulls.json");
            assert_eq!(std::fs::read_to_string(aside).unwrap(), previous);
        }
    }

    fn source_with_agent_date(joined: u64) -> ScriptedSource {
        let mut capture_session = europe_session(1, 0x1234);
        let mut polls: Vec<_> = capture_session.complete_polls(Some(100), 10, 20).into();
        let sync = capture_session.pair.player_sync().unwrap();
        let layout = &capture_session.pair.inventory().agents;
        let mut agent = crate::testutil::agent_ufs(layout, 1021, 50, 20, &[10]);
        agent.push(UfsField {
            number: capture_session
                .pair
                .account_data()
                .agent_obtained_at
                .unwrap(),
            value: FieldValue::Varint(joined),
        });
        let message = |number, fields| UfsField {
            number,
            value: FieldValue::Message(fields),
        };
        let agents = message(
            sync.agents_container_field,
            vec![message(sync.agents_field, agent)],
        );
        let packet = capture_session.encode_session_msg(sync.cmd, &[agents]);
        polls.push(Ok(LiveSessionBuilder::incoming_poll(
            capture_session.anchor,
            packet,
        )));
        ScriptedSource::new(polls)
    }

    #[test]
    fn a_live_backup_preserves_a_replacement_with_the_same_pull_id_but_different_data() {
        let scratch = Scratch::new("changed-pull");
        let options = Options {
            live_import: true,
            live_port: 0,
            ..options(&scratch)
        };
        let mut previous = serde_json::json!({"accountData": {
            "version": 1,
            "agents": [{"id": 1021, "obtainedAt": 1_730_000_000}],
            "pullHistory": {
                "channels": [{"type": 2, "readAt": 99}],
                "pulls": [{"id": "7", "channelType": 2, "itemId": 1011, "rank": 3, "time": 10}]
            }
        }});
        std::fs::write(&options.out, previous.to_string()).unwrap();
        previous["accountData"]["pullHistory"]["pulls"][0]["itemId"] = 1021.into();
        let replacement = previous.to_string();
        run(
            &options,
            || Ok(source_with_agent_date(1_730_000_000)),
            &AtomicBool::new(false),
            |snapshot| {
                if snapshot.stage == CaptureStage::Complete {
                    std::fs::write(&options.out, &replacement).unwrap();
                }
            },
        )
        .unwrap();
        let file = saved(&options.out);
        assert_eq!(
            file["accountData"]["pullHistory"]["pulls"][0]["itemId"],
            1011
        );
        let aside = scratch.0.join("export-old-pulls.json");
        assert_eq!(std::fs::read_to_string(aside).unwrap(), replacement);
    }

    #[test]
    fn saved_pulls_stay_with_their_account_and_are_never_overwritten_by_another() {
        const JOINED: u64 = 1_730_000_000;
        for (live_import, pull_history, joined) in [
            (false, false, JOINED),
            (false, true, JOINED),
            (true, false, JOINED),
            (false, false, JOINED + 1),
            (true, false, JOINED + 1),
        ] {
            let scratch = Scratch::new(&format!("pulls-{live_import}-{pull_history}-{joined}"));
            let options = Options {
                live_import,
                pull_history,
                live_port: 0,
                ..options(&scratch)
            };
            let history = serde_json::json!({
                "channels": [{ "type": 2, "readAt": 1_740_000_000 }],
                "pulls": [{ "id": "7", "channelType": 2, "itemId": 1011, "rank": 3,
                            "time": 1_735_000_000 }],
            });
            let previous = serde_json::json!({ "accountData": {
                "version": 1,
                "agents": [{ "id": 1021, "obtainedAt": JOINED }],
                "pullHistory": history,
            }});
            std::fs::write(&options.out, previous.to_string()).unwrap();

            run_source(&options, source_with_agent_date(joined)).unwrap();

            let file = saved(&options.out);
            assert_eq!(file["discs"].as_array().unwrap().len(), 1);
            let aside = scratch.0.join("export-old-pulls.json");
            if joined == JOINED {
                assert_eq!(file["accountData"]["pullHistory"], history);
                assert!(!aside.exists());
            } else {
                assert!(file["accountData"].get("pullHistory").is_none());
                assert_eq!(saved(&aside), previous);
            }
        }
    }

    fn live_addr(endpoint: &str) -> SocketAddr {
        endpoint
            .strip_prefix("ws://")
            .and_then(|s| s.strip_suffix("/ws"))
            .expect("valid ws endpoint")
            .parse()
            .unwrap()
    }

    fn wait_for_progress(
        progress: &mpsc::Receiver<CaptureSnapshot>,
        timeout: Duration,
        matches: impl Fn(&CaptureSnapshot) -> bool,
    ) -> Result<CaptureSnapshot, mpsc::RecvTimeoutError> {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(mpsc::RecvTimeoutError::Timeout);
            }
            let snap = progress.recv_timeout(remaining)?;
            if matches(&snap) {
                return Ok(snap);
            }
        }
    }

    #[test]
    fn progress_heartbeats_do_not_extend_the_deadline() {
        let (tx, rx) = mpsc::channel();
        tx.send(CaptureSnapshot::default()).unwrap();
        tx.send(CaptureSnapshot::default()).unwrap();
        drop(tx);
        let timeout = Duration::from_millis(10);
        let result = wait_for_progress(&rx, timeout, |_| {
            // Let the deadline pass with another heartbeat already queued.
            thread::sleep(timeout);
            false
        });
        assert_eq!(result, Err(mpsc::RecvTimeoutError::Timeout));
        assert!(rx.try_recv().is_ok());
    }

    struct LiveRun {
        input: mpsc::Sender<TimedDatagram>,
        progress: mpsc::Receiver<CaptureSnapshot>,
        stop: Arc<AtomicBool>,
        worker: Option<thread::JoinHandle<Result<RunReport, RunError>>>,
    }

    impl LiveRun {
        fn start(options: &Options) -> Self {
            let options = options.clone();
            let (input, source) = ChannelSource::pair();
            let (tx, progress) = mpsc::channel();
            let stop = Arc::new(AtomicBool::new(false));
            let signal = Arc::clone(&stop);
            let worker = thread::spawn(move || {
                let finished = source.finished();
                let result = run(
                    &options,
                    || Ok(source),
                    &signal,
                    |snap| {
                        let _ = tx.send(snap);
                    },
                );
                assert!(finished.get());
                result
            });
            Self {
                input,
                progress,
                stop,
                worker: Some(worker),
            }
        }

        fn feed_complete(&self, builder: &mut LiveSessionBuilder, uid: u32) {
            for packet in builder.complete_packets(Some(uid), 100, 55) {
                self.feed(builder.anchor, packet);
            }
        }

        fn feed(&self, timestamp: i64, payload: Vec<u8>) {
            self.input
                .send(TimedDatagram {
                    direction: crate::frame::Direction::Incoming,
                    timestamp,
                    payload,
                })
                .unwrap();
        }

        #[track_caller]
        fn wait_for(&self, matches: impl Fn(u64, &LiveSnapshot) -> bool) -> CaptureSnapshot {
            wait_for_progress(&self.progress, Duration::from_secs(3), |snap| {
                snap.live
                    .as_ref()
                    .is_some_and(|live| matches(snap.capture_session, live))
            })
            .expect("waiting for Live Import progress")
        }

        fn is_finished(&self) -> bool {
            self.worker.as_ref().unwrap().is_finished()
        }

        fn request_stop(&self) {
            self.stop.store(true, Ordering::Relaxed);
        }

        fn stop(mut self) -> Result<RunReport, RunError> {
            self.request_stop();
            self.worker.take().unwrap().join().unwrap()
        }
    }

    impl Drop for LiveRun {
        fn drop(&mut self) {
            if let Some(worker) = self.worker.take() {
                self.request_stop();
                let _ = worker.join();
            }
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
            if let Poll::Datagram(d) = poll {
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
        let mut b = europe_session(1, 0x1111_2222_3333_4444);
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

        let scratch = Scratch::new("live-continuous");
        let opts = Options {
            timeout: 1,
            grace: 0,
            ..live_options(&scratch)
        };
        let run = LiveRun::start(&opts);
        let mut b = europe_session(10, 0x1234_5678_9ABC_DEF0);
        run.feed_complete(&mut b, 100042);
        let snap =
            run.wait_for(|_, live| live.health == LiveHealth::Live && live.published_seq == 1);
        assert_eq!(snap.capture_session, 1);
        let live = snap.live.unwrap();
        assert!(live.has_backup_candidate);

        // Must remain running well past grace (0s) and timeout (1s).
        thread::sleep(Duration::from_millis(1200));
        assert!(
            !run.is_finished(),
            "Live Import must not auto-stop on completion or timeout"
        );

        let addr = live_addr(&live.endpoint);
        let origin = "https://hiranaka99.github.io";
        let mut ws = connect_client(addr, "/ws", Some(origin)).unwrap();
        assert!(matches!(recv_server_msg(&mut ws), ServerMessage::Hello(_)));
        let ServerMessage::Lease(lease) = recv_server_msg(&mut ws) else {
            panic!("expected Lease");
        };
        assert_eq!(lease.role, LeaseRole::Active);
        let ServerMessage::Status(status) = recv_server_msg(&mut ws) else {
            panic!("expected Status");
        };
        assert_eq!(status.state, SessionState::Ready);
        let ServerMessage::Snapshot(snapshot) = recv_server_msg(&mut ws) else {
            panic!("expected Snapshot");
        };
        assert_eq!(snapshot.discs.len(), 1);

        run.wait_for(|_, live| live.active_origin.as_deref() == Some(origin));

        // Disconnecting browser must NOT stop capture.
        let _ = ws.close(None);
        drop(ws);
        run.wait_for(|_, live| live.active_origin.is_none());
        assert!(
            !run.is_finished(),
            "closing the browser must leave capture running"
        );

        // Further in-session delta updates the backup candidate.
        run.feed(b.anchor, b.player_sync(&[(101, 31042, 3)], &[], &[]));
        run.wait_for(|_, live| live.published_seq == 2);

        // Stop saves exactly one ZOD backup and releases the listener port.
        let report = run.stop().unwrap();
        assert!(report.live_import);
        assert!(report.cancelled());
        assert!(report.complete);
        assert_eq!(report.exported.discs, 2);
        TcpListener::bind(addr).expect("listener port must be released after Stop");

        let json = saved(&opts.out);
        assert_eq!(json["format"], "ZOD");
        assert_eq!(json["discs"].as_array().unwrap().len(), 2);
        assert_eq!(std::fs::read_dir(&scratch.0).unwrap().count(), 1);
    }

    #[test]
    fn live_import_account_switch_complete_a_to_incomplete_b_leaves_no_a_data_and_keeps_existing_file()
     {
        let scratch = Scratch::new("live-account-switch");
        let opts = live_options(&scratch);
        std::fs::write(&opts.out, "previous backup").unwrap();

        let run = LiveRun::start(&opts);
        let mut a = europe_session(1, 0x1111_2222_3333_4444);
        run.feed_complete(&mut a, 100001);
        run.wait_for(|session, live| session == 1 && live.has_backup_candidate);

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
            run.feed(b.anchor, payload);
        }
        run.wait_for(|session, live| session == 2 && !live.has_backup_candidate);

        let error = run.stop().unwrap_err();
        assert!(matches!(error, RunError::NoValidBackup(_)), "{error}");
        assert_eq!(
            std::fs::read_to_string(&opts.out).unwrap(),
            "previous backup"
        );
    }

    #[test]
    fn verified_empty_inventory_is_live_but_never_promises_or_replaces_a_backup() {
        let scratch = Scratch::new("live-verified-empty");
        let opts = live_options(&scratch);
        std::fs::write(&opts.out, "previous backup").unwrap();

        for later_unknown_item in [false, true] {
            let run = LiveRun::start(&opts);
            let mut b = europe_session(1, 0x1111_2222_3333_4444);
            for payload in [
                b.login(Some(4242), Some(0)),
                b.dummy_probe(),
                b.wengines_rsp(&[]),
                b.discs_rsp(&[]),
                b.agents_rsp(&[]),
            ] {
                run.feed(b.anchor, payload);
            }
            let ready =
                run.wait_for(|_, live| live.health == LiveHealth::Live && live.published_seq == 1);
            assert!(ready.sections.iter().all(|(_, count)| *count == Some(0)));
            assert!(!ready.live.unwrap().has_backup_candidate);

            if later_unknown_item {
                run.feed(b.anchor, b.player_sync(&[], &[], &[(9999, 50, 0, &[])]));
                let stale = run.wait_for(|_, live| live.health.unknown_items().is_some());
                assert!(!stale.live.unwrap().has_backup_candidate);
            }
            let error = run.stop().unwrap_err();
            assert!(matches!(error, RunError::NoValidBackup(_)), "{error}");
            if later_unknown_item {
                assert!(
                    error.to_string().contains(update_notice::RELEASES_URL),
                    "{error}"
                );
            }
            assert_eq!(
                std::fs::read_to_string(&opts.out).unwrap(),
                "previous backup"
            );
        }
    }

    #[test]
    fn ending_during_reordering_marks_the_backup_stale() {
        let scratch = Scratch::new("live-gap-at-end");
        let opts = live_options(&scratch);
        let mut game = europe_session(5, 0x1111_2222_3333_4444);
        let login = game.complete_polls(Some(4242), 100, 55);
        let _missing = game.player_sync(&[(101, 31042, 0)], &[], &[]);
        let next = game.player_sync(&[(102, 31043, 0)], &[], &[]);
        let ack = Poll::Datagram(TimedDatagram {
            direction: crate::frame::Direction::Outgoing,
            timestamp: game.anchor,
            payload: crate::kcp::testutil::ack(game.conn, 0, game.next_sn),
        });
        let later = LiveSessionBuilder::incoming_poll(game.anchor, next);
        let source = ScriptedSource::new(login.into_iter().chain([Ok(ack), Ok(later)]));
        let mut last = None;
        run(
            &opts,
            || Ok(source),
            &AtomicBool::new(false),
            |snap| {
                last = snap.live;
            },
        )
        .unwrap();
        let last = last.unwrap();
        assert!(matches!(last.health, LiveHealth::OutOfDate { .. }));
        assert!(last.has_backup_candidate);
        assert_eq!(saved(&opts.out)["discs"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn live_import_capture_gap_within_same_login_saves_last_good_snapshot() {
        let scratch = Scratch::new("live-gap-same-login");
        let opts = live_options(&scratch);
        let mut b = europe_session(5, 0x1111_2222_3333_4444);
        let steps = b
            .complete_polls(Some(4242), 100, 55)
            .into_iter()
            .chain([Ok(Poll::Idle)]);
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
        let mut b = europe_session(9, 0x1111_2222_3333_4444);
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
        let log = LogSink::default();
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        let result = tracing::subscriber::with_default(subscriber, || run_source(options, source));
        (result, log.text())
    }

    #[test]
    fn unknown_items_ask_for_an_update_while_a_standard_export_skips_them() {
        let scratch = Scratch::new("live-unknown-item");
        let live = live_options(&scratch);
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
        let base_opts = live_options(&scratch);
        std::fs::write(&base_opts.out, "keep-me").unwrap();
        let err = run_source(&base_opts, ScriptedSource::new([])).unwrap_err();
        assert!(matches!(err, RunError::NoValidBackup(_)), "{err}");
        assert_eq!(std::fs::read_to_string(&base_opts.out).unwrap(), "keep-me");

        // Incomplete login
        let mut b = europe_session(7, 0x2222_3333_4444_5555);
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
        let mut b = europe_session(7, 0x2222_3333_4444_5555);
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
        let mut b = europe_session(7, 0x2222_3333_4444_5555);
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
        let occupied = TcpListener::bind(("127.0.0.1", 0)).unwrap();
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

        let scratch = Scratch::new("live-stop-1001");
        let opts = live_options(&scratch);
        let run = LiveRun::start(&opts);
        let mut b = europe_session(8, 0x3333_4444_5555_6666);
        run.feed_complete(&mut b, 9999);
        let snap = run.wait_for(|_, live| live.health == LiveHealth::Live);
        let addr = live_addr(&snap.live.unwrap().endpoint);
        let mut ws = connect_client(addr, "/ws", Some("http://localhost:4300")).unwrap();
        assert!(matches!(recv_server_msg(&mut ws), ServerMessage::Hello(_)));
        assert!(matches!(recv_server_msg(&mut ws), ServerMessage::Lease(_)));
        assert!(matches!(recv_server_msg(&mut ws), ServerMessage::Status(_)));
        assert!(matches!(
            recv_server_msg(&mut ws),
            ServerMessage::Snapshot(_)
        ));

        // Trigger the shared stop signal (Stop button / window close / Ctrl+C).
        run.request_stop();
        let close = loop {
            match ws.read().unwrap() {
                tungstenite::Message::Close(frame) => break frame.expect("close code"),
                tungstenite::Message::Ping(_) | tungstenite::Message::Pong(_) => continue,
                other => panic!("expected 1001 Close frame, got {other:?}"),
            }
        };
        assert_eq!(u16::from(close.code), CLOSE_GOING_AWAY);

        let report = run.stop().unwrap();
        assert!(report.live_import);
        TcpListener::bind(addr).expect("port must be free after Stop");
        assert_eq!(saved(&opts.out)["characters"].as_array().unwrap().len(), 1);
        assert_eq!(std::fs::read_dir(&scratch.0).unwrap().count(), 1);
    }
}
