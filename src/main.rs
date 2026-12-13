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
mod live_server;
mod logging;
mod persist;
mod pipeline;
#[cfg(windows)]
mod platform;
mod proto;
mod run;
#[cfg(test)]
mod testutil;
mod wire;

use clap::Parser;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tracing_subscriber::util::SubscriberInitExt;

const APP_NAME: &str = "ZZZ-Fetcher";

/// Drive disc / agent / wengine fetcher for Zenless Zone Zero via pktmon.
#[derive(Parser, Debug)]
#[command(name = APP_NAME, version, about, long_about = None)]
struct Cli {
    /// Open the desktop UI with these options prefilled (default without arguments).
    #[arg(long)]
    gui: bool,

    #[command(flatten)]
    options: run::Options,
}

fn main() -> ExitCode {
    // A bare launch (a double-click) opens the window, as `--gui` does.
    let bare = cfg!(windows) && std::env::args_os().len() == 1;
    // Known before parsing: a windowed launch has no console for usage errors.
    #[cfg(windows)]
    let windowed = bare || std::env::args_os().any(|arg| arg == "--gui");
    #[cfg(windows)]
    if !windowed {
        platform::attach_console();
    }
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        #[cfg(windows)]
        Err(error) if windowed => {
            platform::show_error(&error.to_string());
            return ExitCode::FAILURE;
        }
        Err(error) => {
            let _ = error.print();
            return u8::try_from(error.exit_code()).map_or(ExitCode::FAILURE, ExitCode::from);
        }
    };
    if cli.gui || bare {
        run_desktop(cli.options)
    } else {
        run_console(&cli.options)
    }
}

#[cfg(windows)]
fn run_desktop(options: run::Options) -> ExitCode {
    match gui::launch(options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            platform::show_error(&error);
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn run_desktop(_: run::Options) -> ExitCode {
    eprintln!("The desktop UI requires Windows 10/11.");
    ExitCode::FAILURE
}

fn run_console(options: &run::Options) -> ExitCode {
    let log_file = match logging::open_log(&options.log) {
        Ok(file) => file,
        Err(e) => {
            eprintln!("Cannot open log file {}: {e}", options.log.display());
            return ExitCode::FAILURE;
        }
    };
    logging::subscriber(std::io::stderr, std::sync::Mutex::new(log_file)).init();
    tracing::info!(
        "{APP_NAME} {}; log: {}",
        env!("CARGO_PKG_VERSION"),
        std::path::absolute(&options.log)
            .unwrap_or(options.log.clone())
            .display()
    );
    let stop = Arc::new(AtomicBool::new(false));
    let on_ctrl_c = Arc::clone(&stop);
    if let Err(error) = ctrlc::set_handler(move || on_ctrl_c.store(true, Ordering::Relaxed)) {
        tracing::error!("Cannot install Ctrl+C handler: {error}");
        return ExitCode::FAILURE;
    }
    match run::run(options, capture::LiveSource::open, &stop, |_| {}) {
        // A capture error after inventory arrived is already in the log; the
        // export was saved, but the run still did not succeed.
        Ok(report) if report.failure().is_some() => ExitCode::FAILURE,
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_line_is_well_formed() {
        <Cli as clap::CommandFactory>::command().debug_assert();
    }

    #[test]
    fn rejects_invalid_regions_and_windows() {
        assert!(Cli::try_parse_from(["zzz-fetcher", "--region", "invalid"]).is_err());
        assert!(Cli::try_parse_from(["zzz-fetcher", "--brute-window=-1"]).is_err());
        let cli = Cli::try_parse_from(["zzz-fetcher", "--region", "asia", "--gui"]).unwrap();
        assert!(cli.gui);
        assert_eq!(cli.options.region.as_deref(), Some("Asia"));
    }

    #[test]
    fn rejects_removed_file_capture_modes() {
        for flag in ["--etl", "--replay"] {
            assert!(Cli::try_parse_from(["zzz-fetcher", flag, "capture.file"]).is_err());
        }
    }
}
