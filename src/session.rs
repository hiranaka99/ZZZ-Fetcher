//! Capture/export work shared by the desktop worker and command-line entry point.
use crate::{Args, assets, capture, ensure_exportable, export, persist, pipeline::Pipeline};
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub struct RunReport {
    pub out: PathBuf,
    pub discs: usize,
    pub agents: usize,
    pub wengines: usize,
    pub partial: bool,
    pub cancelled: bool,
    pub omitted: usize,
}

pub fn run(args: Args, stop: Arc<AtomicBool>) -> Result<RunReport, String> {
    run_observed(args, stop, |_| {})
}
pub fn run_observed(
    args: Args,
    stop: Arc<AtomicBool>,
    progress: impl FnMut(crate::pipeline::CaptureSnapshot),
) -> Result<RunReport, String> {
    run_inner(args, stop, progress).map_err(|error| error.to_string())
}
fn run_inner(
    args: Args,
    stop: Arc<AtomicBool>,
    progress: impl FnMut(crate::pipeline::CaptureSnapshot),
) -> Result<RunReport, Box<dyn std::error::Error>> {
    let anchor = match &args.anchor {
        Some(s) => Some(capture::parse_anchor(s)?),
        None => None, // use each live packet's receipt timestamp
    };

    let mut pipeline = Pipeline::new(args.region.clone(), args.brute_window);

    // Validate/create recordings before starting the privileged capture source.
    let mut recording = args
        .record
        .as_ref()
        .map(|path| std::fs::File::create_new(path).map(std::io::LineWriter::new))
        .transpose()?;
    let mut source = capture::LiveSource::open()?;
    let options = capture::RunOptions {
        anchor,
        limits: Some(capture::LiveLimits {
            timeout: std::time::Duration::from_secs(args.timeout),
            grace: std::time::Duration::from_secs(args.grace),
        }),
    };
    let end = capture::run_observed(
        &mut pipeline,
        &mut source,
        options,
        recording.as_mut().map(|w| w as &mut dyn std::io::Write),
        || stop.load(Ordering::Relaxed),
        progress,
    );
    let cancelled = matches!(end, capture::CaptureEnd::Cancelled);
    tracing::info!("capture ended: {end:?}");
    let failure = if let capture::CaptureEnd::Failed(error) = end {
        Some(error)
    } else {
        None
    };

    let (discs, agents, wengines) = pipeline.counts();
    tracing::info!("capture: {}", pipeline.progress());
    tracing::info!("KCP: {}", pipeline.reassembly_summary());
    tracing::info!(
        "received command IDs (id:count): {}",
        pipeline.command_summary()
    );
    tracing::info!(
        "processed {} game datagrams / {} KCP messages / {} decoded messages / {} decode failures",
        pipeline.stats.datagrams,
        pipeline.stats.kcp_messages,
        pipeline.stats.decoded_messages,
        pipeline.stats.failed_decodes,
    );
    tracing::info!(
        "captured: {} discs, {} agents, {} wengines",
        discs,
        agents,
        wengines
    );
    if pipeline.session().region().is_some() {
        tracing::info!("region: {}", pipeline.session().region().unwrap_or("?"));
    } else {
        tracing::warn!(
            "no login handshake could be decoded; check capture order and protocol compatibility"
        );
    }

    let (zood, report) =
        export::build_zood(pipeline.inventory(), &assets::IdMaps::load(), &args.source);
    for msg in &report.messages {
        tracing::warn!("{msg}");
    }

    ensure_exportable(&zood)?;
    let partial = !pipeline.complete();
    if partial {
        tracing::warn!("partial capture: at least one inventory response was not received");
    }

    persist::save_json(&args.out, &zood)?;
    tracing::info!("wrote {}", std::path::absolute(&args.out)?.display());

    tracing::info!(
        "Exported {} discs / {} agents / {} wengines to {}. Import it in Zenless Optimizer (Settings -> Upload).",
        zood.discs.len(),
        zood.characters.len(),
        zood.wengines.len(),
        args.out.display()
    );

    if let Some(error) = failure {
        return Err(error.into());
    }
    Ok(RunReport {
        out: std::path::absolute(&args.out)?,
        discs: zood.discs.len(),
        agents: zood.characters.len(),
        wengines: zood.wengines.len(),
        partial,
        cancelled,
        omitted: report.skipped_discs + report.skipped_characters + report.skipped_wengines,
    })
}
