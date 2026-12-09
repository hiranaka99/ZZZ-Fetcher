//! One capture run, from opening the capture source to the saved export.
//! Shared by the console tool and the desktop worker.
mod capture_loop;

use crate::assets::{IdMaps, embedded_pair};
use crate::capture::{self, CaptureError, DatagramSource};
use crate::inventory::PerSection;
use crate::pipeline::{CaptureSessionConfig, CaptureSnapshot, DEFAULT_BRUTE_WINDOW, Pipeline};
use crate::{export, persist};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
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

/// Capture until done, stopped or failed, then export what arrived.
///
/// `open_source` is called only once the recording (if any) has been created,
/// so a bad recording path never starts a privileged capture. Pass
/// `capture::LiveSource::open` for live capture. `progress` receives a
/// snapshot about four times a second.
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
    let source = open_source().map_err(RunError::Start)?;
    let mut source: Box<dyn DatagramSource> = match recording {
        Some(writer) => Box::new(capture::Recording::new(source, writer)),
        None => Box::new(source),
    };
    let limits = capture_loop::Limits {
        timeout: Duration::from_secs(options.timeout),
        grace: Duration::from_secs(options.grace),
    };
    let end = capture_loop::capture(&mut pipeline, source.as_mut(), &limits, stop, progress);
    tracing::info!("capture ended: {end:?}");
    pipeline.log_diagnostics();
    match pipeline.region() {
        Some(region) => tracing::info!("region: {region}"),
        None => tracing::warn!(
            "no login handshake could be decoded; check capture order and protocol compatibility"
        ),
    }
    export(&pipeline, end, &options.out, &options.source)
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

    let save_error = |source| RunError::Save {
        path: out.to_owned(),
        source,
    };
    persist::save_json(out, &zood).map_err(save_error)?;
    let out = std::path::absolute(out).map_err(save_error)?;
    let exported = PerSection {
        discs: zood.discs.len(),
        agents: zood.characters.len(),
        wengines: zood.wengines.len(),
    };
    tracing::info!(
        "Exported {exported} to {}. Import it in Zenless Optimizer (Settings -> Upload).",
        out.display()
    );
    Ok(RunReport {
        out,
        exported,
        breakdown: zood.breakdown(),
        skipped: report.skipped.total(),
        complete,
        end,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::CaptureStage;
    use crate::testutil::{ScriptedSource, datagrams, disconnected, fixture};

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
}
