//! ZZZ-Fetcher: drive disc / agent / wengine fetcher for Zenless Zone Zero.
//!
//! Captures live game traffic via PktMon, decrypts it with the
//! protocol's session crypto, and exports a ZOD JSON importable by
//! <https://frzyc.github.io/zenless-optimizer/>.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod assets;
mod capture;
mod crypto;
mod data;
mod export;
mod frame;
#[cfg(windows)]
mod gui;
mod inventory;
mod kcp;
mod persist;
mod pipeline;
#[cfg(windows)]
mod platform;
mod proto;
mod session;
mod wire;

use clap::Parser;
use std::sync::atomic::{AtomicBool, Ordering};
use tracing_subscriber::prelude::*;

const APP_NAME: &str = "ZZZ-Fetcher";

/// Drive disc / agent / wengine fetcher for Zenless Zone Zero via pktmon.
#[derive(Parser, Debug, Clone)]
#[command(name = APP_NAME, version, about, long_about = None)]
struct Args {
    /// Open the desktop UI with these options prefilled (default without arguments).
    #[arg(long)]
    gui: bool,

    /// Save game UDP datagrams locally for troubleshooting (file must not exist).
    #[arg(long, value_name = "FILE")]
    record: Option<std::path::PathBuf>,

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
    let desktop = std::env::args_os().len() == 1 || std::env::args_os().any(|arg| arg == "--gui");
    #[cfg(windows)]
    if !desktop {
        platform::attach_console();
    }
    let args = match Args::try_parse() {
        Ok(args) => args,
        Err(error) => {
            #[cfg(windows)]
            if desktop {
                platform::show_error(&error.to_string());
                return std::process::ExitCode::FAILURE;
            }
            let _ = error.print();
            return std::process::ExitCode::from(error.exit_code() as u8);
        }
    };
    #[cfg(windows)]
    if desktop {
        return match gui::launch(args) {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(error) => {
                platform::show_error(&error);
                std::process::ExitCode::FAILURE
            }
        };
    }
    #[cfg(not(windows))]
    if args.gui {
        eprintln!("The desktop UI requires Windows 10/11.");
        return std::process::ExitCode::FAILURE;
    }
    #[cfg(not(windows))]
    let _ = desktop;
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
        "{APP_NAME} {}; log: {}",
        env!("CARGO_PKG_VERSION"),
        std::path::absolute(&args.log)
            .unwrap_or(args.log.clone())
            .display()
    );
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    if let Err(error) = install_ctrl_c(&stop) {
        tracing::error!("Cannot install Ctrl+C handler: {error}");
        return std::process::ExitCode::FAILURE;
    }
    match session::run(args, stop) {
        Ok(_) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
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
    if zod.discs.is_empty() && zod.characters.is_empty() && zod.wengines.is_empty() {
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
    fn rejects_removed_file_capture_modes() {
        for flag in ["--etl", "--replay"] {
            assert!(Args::try_parse_from(["zzz-fetcher", flag, "capture.file"]).is_err());
        }
    }

    #[test]
    fn failed_capture_cannot_write_empty_export() {
        let (zod, _) = export::build_zood(
            &inventory::Inventory::default(),
            &assets::IdMaps::load(),
            "test",
        );
        assert!(ensure_exportable(&zod).is_err());
    }
}
