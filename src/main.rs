//! zzz-fetcher: drive disc / agent / wengine fetcher for Zenless Zone Zero.
//!
//! Captures game traffic via PktMon (live) or an ETL file, decrypts it with the
//! protocol's session crypto, and exports a ZOD JSON importable by
//! <https://frzyc.github.io/zenless-optimizer/>.

mod assets;
mod capture;
mod crypto;
mod data;
mod export;
mod frame;
mod kcp;
mod pipeline;
mod proto;
mod wire;

use clap::Parser;
use pipeline::Pipeline;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use tracing_subscriber::prelude::*;

/// Drive disc / agent / wengine fetcher for Zenless Zone Zero via pktmon.
#[derive(Parser, Debug)]
#[command(version, about, long_about = None)]
struct Args {
    /// Process an existing PktMon ETL file instead of capturing live.
    #[arg(long, value_name = "FILE")]
    etl: Option<std::path::PathBuf>,

    /// Save game UDP datagrams locally for troubleshooting (file must not exist).
    #[arg(long, value_name = "FILE", conflicts_with_all = ["etl", "replay"])]
    record: Option<std::path::PathBuf>,

    /// Replay a local --record JSONL capture using its original timestamps.
    #[arg(long, value_name = "FILE", conflicts_with = "etl")]
    replay: Option<std::path::PathBuf>,

    /// Append progress and errors to this log file.
    #[arg(long, value_name = "FILE", default_value = "zzz-fetcher.log")]
    log: std::path::PathBuf,

    /// Only accept this region's initial pad (Europe, America, Asia, TW,HK,MO).
    #[arg(long, value_name = "REGION", value_parser = parse_region)]
    region: Option<String>,

    /// Brute-force anchor for session-key derivation (unix seconds, RFC3339,
    /// or `YYYY-MM-DD HH:MM:SS`). Defaults to the capture time.
    #[arg(long, value_name = "TIME")]
    anchor: Option<String>,

    /// Brute-force window around the anchor, in seconds (default 10).
    #[arg(long, value_name = "SECS", default_value_t = pipeline::DEFAULT_BRUTE_WINDOW,
        value_parser = clap::value_parser!(i64).range(0..))]
    brute_window: i64,

    /// Live capture hard timeout in seconds (0 = run until Ctrl+C / completion).
    #[arg(long, value_name = "SECS", default_value_t = 600)]
    timeout: u64,

    /// Seconds to wait after all data is seen before auto-stopping a live capture.
    #[arg(long, value_name = "SECS", default_value_t = 5)]
    grace: u64,

    /// Output file for the ZOD JSON (default: zzz_export.json).
    #[arg(short, long, value_name = "FILE", default_value = "zzz_export.json")]
    out: std::path::PathBuf,

    /// Value written to the `source` field of the export.
    #[arg(long, value_name = "NAME", default_value = env!("CARGO_PKG_NAME"))]
    source: String,
}

fn main() -> std::process::ExitCode {
    let args = Args::parse();
    let log_file = match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&args.log)
    {
        Ok(file) => file,
        Err(e) => {
            eprintln!("Cannot open log file {}: {e}", args.log.display());
            return std::process::ExitCode::FAILURE;
        }
    };
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_target(false)
                .with_writer(std::io::stderr),
        )
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_target(false)
                .with_writer(std::sync::Mutex::new(log_file)),
        )
        .init();
    tracing::info!(
        "zzz-fetcher {}; log: {}",
        env!("CARGO_PKG_VERSION"),
        std::path::absolute(&args.log)
            .unwrap_or(args.log.clone())
            .display()
    );
    match run(args) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    let anchor = match &args.anchor {
        Some(s) => Some(capture::parse_anchor(s)?),
        None => None, // resolved per-mode (packet receipt for live, file mtime for ETL)
    };

    let mut pipeline = Pipeline::new(args.region.clone(), args.brute_window);

    if let Some(path) = &args.replay {
        capture::run_replay(&mut pipeline, path, anchor)?;
    } else if let Some(etl_path) = &args.etl {
        capture::run_etl(&mut pipeline, etl_path, anchor)?;
    } else {
        // Live capture with Ctrl+C handling.
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        install_ctrl_c(&stop)?;

        eprintln!("\n=== zzz-fetcher: live capture (Ctrl+C to stop) ===\n");
        capture::run_live(
            &mut pipeline,
            anchor,
            args.timeout,
            args.grace,
            args.record.as_deref(),
            &|| stop.load(Ordering::Relaxed),
        )?;
    }

    let (discs, agents, wengines) = pipeline.counts();
    tracing::info!("capture: {}", pipeline.progress());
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
    if pipeline.session().region.is_some() {
        tracing::info!(
            "region: {}",
            pipeline.session().region.as_deref().unwrap_or("?")
        );
    } else {
        tracing::warn!(
            "no login handshake could be decoded; check capture order and protocol compatibility"
        );
    }

    let (zood, report) = pipeline.build_export(&assets::IdMaps::load(), &args.source);
    for msg in &report.messages {
        tracing::warn!("{msg}");
    }

    ensure_exportable(&zood)?;
    if !pipeline.complete() {
        tracing::warn!("partial capture: at least one inventory response was not received");
    }

    let json = serde_json::to_string_pretty(&zood)?;
    let mut file = std::fs::File::create(&args.out)?;
    file.write_all(json.as_bytes())?;
    tracing::info!("wrote {}", std::path::absolute(&args.out)?.display());

    eprintln!(
        "\nExported {} discs / {} agents / {} wengines to {}\nImport it in zenless-optimizer (Settings -> Upload).",
        zood.discs.as_ref().map(|v| v.len()).unwrap_or(0),
        zood.characters.as_ref().map(|v| v.len()).unwrap_or(0),
        zood.wengines.as_ref().map(|v| v.len()).unwrap_or(0),
        args.out.display()
    );

    Ok(())
}
fn install_ctrl_c(flag: &std::sync::Arc<AtomicBool>) -> Result<(), ctrlc::Error> {
    ctrlc::set_handler({
        let flag = std::sync::Arc::clone(flag);
        move || {
            flag.store(true, Ordering::Relaxed);
        }
    })
}

fn parse_region(s: &str) -> Result<String, String> {
    assets::Datamine::load()
        .xor_seeds
        .keys()
        .find(|region| region.eq_ignore_ascii_case(s))
        .cloned()
        .ok_or_else(|| format!("unknown region {s:?}; use Europe, America, Asia, or TW,HK,MO"))
}

fn ensure_exportable(zod: &export::Zood) -> Result<(), String> {
    if zod.discs.as_ref().is_none_or(Vec::is_empty)
        && zod.characters.as_ref().is_none_or(Vec::is_empty)
        && zod.wengines.as_ref().is_none_or(Vec::is_empty)
    {
        return Err("No inventory could be exported; the output file was left untouched. See the capture status and log file. If capture started before login, protocol compatibility or session-key recovery needs checking; --record can save a local capture for diagnosis.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_regions_and_windows() {
        assert!(Args::try_parse_from(["zzz-fetcher", "--region", "invalid"]).is_err());
        assert!(Args::try_parse_from(["zzz-fetcher", "--brute-window=-1"]).is_err());
        assert_eq!(parse_region("eUrOpE").unwrap(), "Europe");
    }

    #[test]
    fn failed_capture_cannot_write_empty_export() {
        let (zod, _) = export::build_zood(&[], &[], &[], &assets::IdMaps::load(), "test");
        assert!(ensure_exportable(&zod).is_err());
    }
}
