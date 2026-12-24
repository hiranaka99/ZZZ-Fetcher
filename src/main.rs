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
mod preferences;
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
/// Where players get a newer version; the README links here too.
const RELEASES_URL: &str = "https://github.com/hiranaka99/ZZZ-Fetcher/releases/latest";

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

enum ConsoleNote {
    Info(String),
    Warn(String),
}

impl ConsoleNote {
    #[cfg(test)]
    fn text(&self) -> &str {
        match self {
            Self::Info(s) | Self::Warn(s) => s,
        }
    }

    #[cfg(test)]
    fn is_warn(&self) -> bool {
        matches!(self, Self::Warn(_))
    }
}

#[derive(Default)]
struct ConsoleLiveReporter {
    last: Option<pipeline::LiveSnapshot>,
    /// Where Zenless Optimizer may connect from, for the first note.
    sites: String,
}

impl ConsoleLiveReporter {
    fn observe(&mut self, snapshot: &pipeline::CaptureSnapshot) -> Vec<ConsoleNote> {
        let Some(live) = snapshot.live.as_ref() else {
            return Vec::new();
        };
        let mut notes = Vec::new();
        let prev = self.last.as_ref();

        if prev.is_none() {
            notes.push(ConsoleNote::Info(format!(
                "Live Import listening on {}; open Zenless Optimizer at {} and log into the game (inventory arrives during login without opening screens)",
                live.endpoint, self.sites
            )));
        }

        let prev_origin = prev.and_then(|p| p.active_origin.as_deref());
        let curr_origin = live.active_origin.as_deref();
        let prev_standby = prev.map_or(0, |p| p.standby_clients);
        match (prev_origin, curr_origin) {
            (None, Some(origin)) => notes.push(ConsoleNote::Info(format!(
                "Live Import browser connected: {origin} (standby tabs: {})",
                live.standby_clients
            ))),
            (Some(old), Some(new)) if old != new => notes.push(ConsoleNote::Info(format!(
                "Live Import active browser switched from {old} to {new} (standby tabs: {})",
                live.standby_clients
            ))),
            (Some(old), None) => notes.push(ConsoleNote::Info(format!(
                "Live Import browser disconnected ({old}); capture remains running — reconnect any time to resync"
            ))),
            (Some(_), Some(_)) if prev_standby != live.standby_clients => {
                notes.push(ConsoleNote::Info(format!(
                    "Live Import standby browser tabs: {}",
                    live.standby_clients
                )));
            }
            _ => {}
        }

        let session_or_health_changed = prev
            .is_none_or(|p| p.health != live.health || p.capture_session != live.capture_session);
        if session_or_health_changed {
            use crate::inventory::{LiveHealth, OutOfDateReason};
            match &live.health {
                LiveHealth::WaitingForLogin => {
                    if prev.is_some() {
                        notes.push(ConsoleNote::Info(
                            "Live Import waiting for game login (inventory arrives during login without opening screens)"
                                .to_owned(),
                        ));
                    }
                }
                LiveHealth::RecoveringKey => notes.push(ConsoleNote::Info(format!(
                    "Live Import capture session {}: login received; recovering session key",
                    live.capture_session
                ))),
                LiveHealth::CollectingInventory => notes.push(ConsoleNote::Info(format!(
                    "Live Import capture session {}: collecting initial inventory during login without opening screens",
                    live.capture_session
                ))),
                LiveHealth::Live => notes.push(ConsoleNote::Info(format!(
                    "Inventory ready (capture session {}, seq {}). Check Settings → Live Import in Zenless Optimizer. Link your database once for automatic updates. Ctrl+C saves a ZOD backup.",
                    live.capture_session, live.published_seq
                ))),
                // The capture loop logs the update advice for every kind of run.
                LiveHealth::OutOfDate {
                    reason: OutOfDateReason::UnknownItems,
                    ..
                } => {}
                LiveHealth::OutOfDate { reason, detail, .. } => notes.push(ConsoleNote::Warn(
                    format!(
                        "Live Import out of date ({}: {detail}) — log into the game again to collect a fresh snapshot and restore live sync",
                        reason.label()
                    ),
                )),
                LiveHealth::UnverifiableAccount => notes.push(ConsoleNote::Warn(
                    "Live Import cannot verify the logged-in account (no snapshot will be streamed or backed up). Turn off --live-import and run a standard JSON export if needed."
                        .to_owned(),
                )),
            }
        }

        self.last = Some(live.clone());
        notes
    }
}

fn run_console(options: &run::Options) -> ExitCode {
    // Console runs use the sites saved in the desktop app too.
    let options = &run::Options {
        allow_origins: preferences::merge_origins(
            &options.allow_origins,
            &preferences::Preferences::load().extra_optimizer_sites,
        ),
        ..options.clone()
    };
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
    let mut reporter = ConsoleLiveReporter {
        sites: live_import_contract::describe_origins(&options.allow_origins),
        ..ConsoleLiveReporter::default()
    };
    match run::run(options, capture::LiveSource::open, &stop, |snapshot| {
        for note in reporter.observe(&snapshot) {
            match note {
                ConsoleNote::Info(message) => tracing::info!("{message}"),
                ConsoleNote::Warn(message) => tracing::warn!("{message}"),
            }
        }
    }) {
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

    #[test]
    fn parses_live_import_and_live_port_flags() {
        let defaults = Cli::try_parse_from(["zzz-fetcher"]).unwrap();
        assert!(!defaults.options.live_import);
        assert_eq!(
            defaults.options.live_port,
            live_import_contract::DEFAULT_PORT
        );

        let cli = Cli::try_parse_from([
            "zzz-fetcher",
            "--live-import",
            "--live-port",
            "24000",
            "--gui",
        ])
        .unwrap();
        assert!(cli.gui);
        assert!(cli.options.live_import);
        assert_eq!(cli.options.live_port, 24000);
    }

    #[test]
    fn parses_repeated_allow_origin_flags_into_browser_origins() {
        let cli = Cli::try_parse_from([
            "zzz-fetcher",
            "--allow-origin",
            "https://Optimizer.example/",
            "--allow-origin",
            "http://192.168.1.20:4300,https://other.example:443",
        ])
        .unwrap();
        assert_eq!(
            cli.options.allow_origins,
            [
                "https://optimizer.example",
                "http://192.168.1.20:4300",
                "https://other.example"
            ]
        );
        for bad in ["optimizer.example", "https://optimizer.example/zzz"] {
            assert!(Cli::try_parse_from(["zzz-fetcher", "--allow-origin", bad]).is_err());
        }
    }

    #[test]
    fn console_live_reporter_logs_transitions_and_recovery_without_duplicates_or_uids() {
        use crate::inventory::{LiveHealth, OutOfDateReason};
        use crate::pipeline::{CaptureSnapshot, LiveSnapshot};

        let mut reporter = ConsoleLiveReporter {
            sites: live_import_contract::describe_origins(&["https://optimizer.example".into()]),
            ..ConsoleLiveReporter::default()
        };
        assert!(reporter.observe(&CaptureSnapshot::default()).is_empty());

        let mut snap = CaptureSnapshot {
            live: Some(LiveSnapshot {
                endpoint: "ws://127.0.0.1:23314/ws".into(),
                health: LiveHealth::WaitingForLogin,
                active_origin: None,
                standby_clients: 0,
                capture_session: 0,
                published_seq: 0,
                has_backup_candidate: false,
            }),
            ..CaptureSnapshot::default()
        };

        let first = reporter.observe(&snap);
        assert!(
            first
                .iter()
                .any(|n| n.text().contains("ws://127.0.0.1:23314/ws"))
        );
        assert!(first.iter().any(|n| n.text().contains("without opening")));
        assert!(first.iter().any(|n| {
            n.text()
                .contains("http://localhost:4300 or https://optimizer.example")
        }));
        // Identical snapshot produces no chatter.
        assert!(reporter.observe(&snap).is_empty());

        // Browser connects, then Live arrives.
        let live = snap.live.as_mut().unwrap();
        live.active_origin = Some("http://localhost:4200".into());
        live.standby_clients = 1;
        live.capture_session = 1;
        live.published_seq = 1;
        live.health = LiveHealth::Live;
        live.has_backup_candidate = true;
        let connected = reporter.observe(&snap);
        assert!(
            connected
                .iter()
                .any(|n| n.text().contains("http://localhost:4200"))
        );
        assert!(connected.iter().any(|n| n.text().contains("standby")));
        assert!(connected.iter().any(|n| n.text().contains("Ctrl+C")));
        assert!(
            connected
                .iter()
                .any(|n| n.text().contains("Link your database"))
        );

        // Browser disconnects; capture continues.
        let live = snap.live.as_mut().unwrap();
        live.active_origin = None;
        live.standby_clients = 0;
        let disconnected = reporter.observe(&snap);
        assert!(
            disconnected
                .iter()
                .any(|n| n.text().contains("disconnected") && n.text().contains("running"))
        );

        // OutOfDate warns user to log in again.
        let live = snap.live.as_mut().unwrap();
        live.health = LiveHealth::OutOfDate {
            reason: OutOfDateReason::CaptureLoss,
            detail: "PktMon dropped reads".into(),
            requires_new_login: true,
        };
        let out_of_date = reporter.observe(&snap);
        assert!(out_of_date.iter().any(|n| {
            n.is_warn()
                && n.text().contains("capture packet loss")
                && !n.text().contains("CaptureLoss")
                && n.text().contains("log into the game again")
        }));

        // Unknown items get the capture loop's update advice, not this one.
        let live = snap.live.as_mut().unwrap();
        live.health = LiveHealth::OutOfDate {
            reason: OutOfDateReason::UnknownItems,
            detail: "This version of ZZZ-Fetcher doesn't know Agent 9999 yet".into(),
            requires_new_login: true,
        };
        assert!(reporter.observe(&snap).is_empty());

        // UnverifiableAccount warns user to fall back to standard JSON export.
        let live = snap.live.as_mut().unwrap();
        live.capture_session = 2;
        live.health = LiveHealth::UnverifiableAccount;
        let unverifiable = reporter.observe(&snap);
        assert!(
            unverifiable
                .iter()
                .any(|n| n.is_warn() && n.text().contains("JSON export"))
        );
    }
}
