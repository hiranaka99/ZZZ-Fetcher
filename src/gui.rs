//! Native capture workspace. Each run owns its worker, stop signal and subscriber.

mod board;
mod first_run;
mod game_watch;
mod log_sink;
mod log_view;
mod settings;
mod settings_view;
mod theme;
mod transcript;
mod view;
mod worker;

/// Developer-only renderer previews; these hooks do nothing in a normal build.
#[cfg(feature = "ui-review")]
mod review;
#[cfg(not(feature = "ui-review"))]
mod review {
    use super::Desktop;
    use eframe::egui;

    pub fn window_size() -> Option<[f32; 2]> {
        None
    }
    pub fn prepare(desktop: Desktop, _: &egui::Context) -> Desktop {
        desktop
    }
    pub fn capture_when_settled(_: &egui::Context) {}
}

use crate::pipeline::CaptureSnapshot;
use crate::preferences::Preferences;
use crate::run::{Options, RunReport};
use board::Stop;
use chrono::{DateTime, Local};
use eframe::egui;
use game_watch::GameWatch;
use log_view::LogView;
use settings::{Settings, Validation, absolute_from};
use std::path::{Path, PathBuf};
use std::time::Duration;
use theme::{ERROR, GROUND, MUTED, RAIL};
use worker::{Completion, Worker};

const MIN_WINDOW_SIZE: [f32; 2] = [760.0, 640.0];
const DEFAULT_WINDOW_SIZE: [f32; 2] = [1120.0, 760.0];
/// Below this width the setup rail becomes a strip above the board.
const COMPACT_BELOW: f32 = 900.0;
const HEADER_HEIGHT: f32 = 52.0;
const RAIL_WIDTH: f32 = 272.0;

pub fn launch(mut options: Options) -> Result<(), String> {
    let cwd =
        std::env::current_dir().map_err(|e| format!("Cannot locate the working folder: {e}"))?;
    let plain_launch = std::env::args_os().skip(1).all(|arg| arg == "--gui");
    let defaults = if plain_launch {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| cwd.clone())
    } else {
        cwd.clone()
    };
    options.out = absolute_from(&defaults, &options.out);
    options.log = absolute_from(&defaults, &options.log);
    options.record = options.record.map(|path| absolute_from(&cwd, &path));
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../resources/app-icon.png"))
        .map_err(|error| format!("Cannot load the app icon: {error}"))?;
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(crate::APP_NAME)
            .with_inner_size(review::window_size().unwrap_or(DEFAULT_WINDOW_SIZE))
            .with_min_inner_size(MIN_WINDOW_SIZE)
            .with_icon(icon),
        ..Default::default()
    };
    eframe::run_native(
        crate::APP_NAME,
        native_options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
            let (saved, warning) = Preferences::load();
            let mut desktop = Desktop::new(options, cwd, saved);
            if let Some(warning) = warning {
                desktop.log_error(&warning);
                desktop.notice = Some(warning);
            }
            let desktop = review::prepare(desktop, &cc.egui_ctx);
            Ok(Box::new(desktop))
        }),
    )
    .map_err(|e| format!("Cannot open the desktop window: {e}"))
}

/// The latest run. Exactly one of these holds at any time, so a stale result
/// can never sit beside a running capture.
enum Run {
    /// Nothing has been captured in this window yet.
    Idle,
    Active(Worker),
    /// No export was saved; the message says why.
    Failed(String),
    Saved(RunReport),
}

/// When a stage arrived, for its row on the board.
#[derive(Clone, Copy)]
struct Arrival {
    at: DateTime<Local>,
    /// The egui time of the arrival while its row still glows; `None` for a
    /// row that is not animated.
    lit: Option<f64>,
}

struct Desktop {
    settings: Settings,
    /// Whether a capture could start from `settings`; refreshed once per frame.
    validation: Validation,
    /// The settings view takes the capture's place; a running capture never
    /// gives way to it.
    settings_open: bool,
    /// A text field in the settings view had the focus on the last frame.
    settings_typing: bool,
    cwd: PathBuf,
    version_label: String,
    run: Run,
    run_number: usize,
    run_live_import: bool,
    /// Where Zenless Optimizer may connect from during the active run.
    run_sites: String,
    /// The active run's latest progress and clock; the clock stays on screen
    /// after the run ends.
    progress: CaptureSnapshot,
    elapsed: Duration,
    /// When each stage of the latest run arrived, in board order.
    arrivals: [Option<Arrival>; Stop::ALL.len()],
    /// The walkthrough takes the board's place until it is dismissed.
    walkthrough_open: bool,
    /// The dismissal is already on disk and need not be written again.
    walkthrough_read: bool,
    /// A fixed time for renderer previews; the wall clock otherwise.
    frozen_clock: Option<DateTime<Local>>,
    log: LogView,
    /// The log file of the latest run, which may differ from the form by now.
    log_path: Option<PathBuf>,
    notice: Option<String>,
    close_pending: bool,
    /// A capture starts on the first frame, as the saved settings ask.
    start_pending: bool,
    /// Present while "Close ZZZ-Fetcher when the game closes" is on.
    game_watch: Option<GameWatch>,
}

impl Desktop {
    fn new(options: Options, cwd: PathBuf, preferences: Preferences) -> Self {
        let settings = Settings::new(options).with_preferences(preferences);
        let start_pending = settings.start_on_launch;
        let walkthrough_read = first_run::read();
        let run_live_import = settings.options.live_import;
        Self {
            arrivals: Default::default(),
            walkthrough_open: !walkthrough_read,
            walkthrough_read,
            frozen_clock: None,
            settings_open: false,
            settings_typing: false,
            settings,
            validation: Validation::default(),
            cwd,
            version_label: format!(
                "App {} · Game {}",
                env!("CARGO_PKG_VERSION"),
                crate::assets::game_version()
            ),
            run: Run::Idle,
            run_number: 0,
            run_live_import,
            run_sites: String::new(),
            progress: CaptureSnapshot::default(),
            elapsed: Duration::ZERO,
            log: LogView::default(),
            log_path: None,
            notice: None,
            close_pending: false,
            start_pending,
            game_watch: None,
        }
    }

    fn busy(&self) -> bool {
        matches!(self.run, Run::Active(_))
    }

    fn now(&self) -> DateTime<Local> {
        self.frozen_clock.unwrap_or_else(Local::now)
    }

    /// Close the walkthrough and remember, once, that it has been read.
    fn dismiss_walkthrough(&mut self) {
        self.walkthrough_open = false;
        if !self.walkthrough_read {
            self.walkthrough_read = true;
            first_run::remember();
        }
    }

    /// Stamp `stop` with the current time the first time it is seen arrived.
    fn arrive(&mut self, stop: Stop, time: f64) {
        let at = self.now();
        self.arrivals[stop.index()].get_or_insert(Arrival {
            at,
            lit: Some(time),
        });
    }

    fn start(&mut self, ctx: &egui::Context) {
        if self.busy() || self.close_pending || self.frozen_clock.is_some() {
            return;
        }
        let options = match self.settings.run_options(&self.cwd) {
            Ok(options) => options,
            Err(problem) => {
                self.notice = Some(problem);
                return;
            }
        };
        // The previous result goes; the transcript stays. File existence is
        // never treated as proof that this run wrote a successful export.
        self.notice = None;
        self.settings_open = false;
        self.dismiss_walkthrough();
        self.progress = CaptureSnapshot::default();
        self.arrivals = Default::default();
        self.elapsed = Duration::ZERO;
        self.run_number += 1;
        self.run_live_import = options.live_import;
        self.run_sites = live_import_contract::describe_origins(&options.allow_origins);
        self.log_path = Some(options.log.clone());
        self.log.push(
            format!(
                "Capture {} · {}",
                self.run_number,
                self.now().format("%Y-%m-%d %H:%M:%S")
            ),
            MUTED,
        );
        self.log.follow_tail();
        self.run = match Worker::spawn(ctx, worker::capture(options, self.run_number)) {
            Ok(worker) => Run::Active(worker),
            Err(e) => self.failed(format!("Cannot start the worker: {e}")),
        };
    }

    /// Add an error to the log the way the capture's own events read.
    fn log_error(&mut self, error: &str) {
        let time = log_view::clock_time(self.now());
        self.log.push(format!("{time} ERROR {error}"), ERROR);
    }

    fn failed(&mut self, error: String) -> Run {
        self.log_error(&error);
        Run::Failed(error)
    }

    fn request_stop(&self) {
        if let Run::Active(worker) = &self.run {
            worker.request_stop();
        }
    }

    /// Keep a game watch running exactly while the setting asks for one. A
    /// watch started with the game already running closes the window when
    /// that session of the game exits.
    fn watch_game(&mut self, ctx: &egui::Context) {
        match (self.settings.close_with_game, self.game_watch.is_some()) {
            (true, false) => match GameWatch::spawn(ctx) {
                Ok(watch) => self.game_watch = Some(watch),
                Err(error) => {
                    self.settings.close_with_game = false;
                    self.notice = Some(format!(
                        "Cannot watch for {}, so the app will not close with the game: {error}",
                        game_watch::GAME_EXE
                    ));
                }
            },
            (false, true) => self.game_watch = None,
            _ => {}
        }
    }

    fn finish(&mut self, completion: Completion, time: f64) {
        if let Some(error) = completion.log_error {
            let message = format!("The diagnostic log could not be fully saved: {error}");
            self.log_error(&message);
            self.notice = Some(message);
        }
        self.run = match completion.result {
            Ok(report) => {
                self.arrive(Stop::Export, time);
                self.log
                    .saved(&log_view::clock_time(self.now()), &report, &self.progress);
                Run::Saved(report)
            }
            Err(error) => self.failed(error),
        };
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if std::mem::take(&mut self.start_pending) {
            self.start(ctx);
        }
        let time = ctx.input(|input| input.time);
        match std::mem::replace(&mut self.run, Run::Idle) {
            Run::Active(mut worker) => {
                let (ended, progress) = worker.poll(|event| self.log.push_event(event));
                self.log.note_dropped(worker.take_dropped());
                if self.progress.capture_session > 0
                    && progress.capture_session > self.progress.capture_session
                {
                    self.arrivals = Default::default();
                }
                self.progress = progress;
                if self.frozen_clock.is_none() {
                    self.elapsed = worker.elapsed();
                }
                for stop in Stop::ALL {
                    if view::reached(&self.progress, stop) {
                        self.arrive(stop, time);
                    }
                }
                if ended {
                    // The transcript is complete, so the result follows its
                    // final line, and joining cannot block the frame.
                    self.finish(worker.join(), time);
                } else {
                    self.run = Run::Active(worker);
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
            }
            settled => self.run = settled,
        }
        self.watch_game(ctx);
        // The game closing closes the window the same way the user would.
        if !self.close_pending && self.game_watch.as_ref().is_some_and(GameWatch::exited) {
            self.log.push(
                "Zenless Zone Zero closed · closing ZZZ-Fetcher".to_owned(),
                MUTED,
            );
            self.close_pending = true;
            self.request_stop();
        }
        // Closing during a capture stops it first; the window follows once
        // the worker has cleaned up.
        if ctx.input(|input| input.viewport().close_requested()) && self.busy() {
            self.close_pending = true;
            self.request_stop();
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        if self.close_pending && !self.busy() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.validation = if self.busy() {
            Validation::default()
        } else {
            self.settings.validate(&self.cwd)
        };
        if self.frozen_clock.is_none()
            && let Err(error) = self.settings.save_preferences()
        {
            self.notice = Some(format!("Cannot save settings for the next launch: {error}"));
        }
    }
}

impl eframe::App for Desktop {
    #[cfg(feature = "ui-review")]
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        if self.frozen_clock.is_some() {
            // Capture frame 12 at the same point in the arrival animation on slow renderers.
            input.time = Some(ctx.cumulative_frame_nr() as f64 / 60.0);
        }
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        review::capture_when_settled(ui.ctx());
        self.show(ui);
    }
}

impl Desktop {
    fn show(&mut self, ui: &mut egui::Ui) {
        let compact = ui.available_width() < COMPACT_BELOW;
        egui::Panel::top("product_header")
            .resizable(false)
            .exact_size(HEADER_HEIGHT)
            .frame(egui::Frame::NONE.fill(RAIL).inner_margin(egui::Margin {
                left: 20,
                right: 20,
                top: 11,
                bottom: 11,
            }))
            .show(ui, |ui| self.header(ui));
        if self.settings_open && !self.busy() {
            self.settings_view(ui, compact);
            return;
        }
        if compact {
            // As tall as its content, so the recording note and larger text
            // scales never push a control out of reach.
            egui::Panel::top("capture_strip")
                .resizable(false)
                .frame(egui::Frame::NONE.fill(RAIL).inner_margin(egui::Margin {
                    left: 16,
                    right: 16,
                    top: 8,
                    bottom: 12,
                }))
                .show(ui, |ui| self.strip(ui));
        } else {
            egui::Panel::left("setup_rail")
                .resizable(false)
                .exact_size(RAIL_WIDTH)
                .frame(egui::Frame::NONE.fill(RAIL).inner_margin(18))
                .show(ui, |ui| self.rail(ui));
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(GROUND))
            .show(ui, |ui| self.work_area(ui, compact));
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        // Also covers renderer/application teardown that bypasses a close event.
        // Normal window close never blocks the UI: `poll` waits for the worker.
        if let Run::Active(worker) = std::mem::replace(&mut self.run, Run::Idle) {
            worker.request_stop();
            worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::{LiveHealth, PerSection, Section};
    use crate::pipeline::{CaptureStage, LiveSnapshot};
    use crate::testutil::Flag;
    use std::sync::{Arc, Mutex, atomic::Ordering, mpsc};
    use std::time::Instant;

    pub(super) const TIMEOUT: Duration = Duration::from_secs(5);

    /// For conditions the desktop can only observe by polling.
    #[track_caller]
    pub(super) fn wait_until(description: &str, mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        while !ready() {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {description}"
            );
            std::thread::yield_now();
        }
    }

    pub(super) fn desktop(live_import: bool) -> Desktop {
        let options = Options {
            live_import,
            ..Options::default()
        };
        Desktop::new(options, std::env::temp_dir(), Preferences::default())
    }

    impl Desktop {
        pub(super) fn start_test_run(
            &mut self,
            ctx: &egui::Context,
            initial: CaptureSnapshot,
        ) -> (Arc<Mutex<CaptureSnapshot>>, Flag) {
            self.dismiss_walkthrough();
            let (ready, initialized) = mpsc::channel();
            let cleaned = Flag::default();
            let done = cleaned.clone();
            let worker = Worker::spawn(ctx, move |job| {
                *job.progress.lock().unwrap() = initial;
                ready.send(job.progress).unwrap();
                wait_until("Stop", || job.stop.load(Ordering::Relaxed));
                done.set(true);
                Completion {
                    result: Err("stopped".into()),
                    log_error: None,
                }
            })
            .unwrap();
            self.run = Run::Active(worker);
            let progress = initialized
                .recv_timeout(TIMEOUT)
                .expect("initialize progress");
            self.poll(ctx);
            (progress, cleaned)
        }

        pub(super) fn poll_to_end(&mut self, ctx: &egui::Context) {
            wait_until("capture completion", || {
                self.poll(ctx);
                !self.busy()
            });
        }
    }

    #[test]
    fn both_layouts_offer_help_before_and_after_capture_only() {
        for size in [MIN_WINDOW_SIZE, DEFAULT_WINDOW_SIZE] {
            let ctx = egui::Context::default();
            theme::apply(&ctx);
            ctx.enable_accesskit();
            let check = |desktop: &mut Desktop, disabled, expected| {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size.into())),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| desktop.show(ui));
                let tree = output.platform_output.accesskit_update.take().unwrap();
                output.drop_without_applying_deltas();
                let (_, help) = tree
                    .nodes
                    .iter()
                    .find(|(_, node)| {
                        node.role() == egui::Role::Link && node.label() == Some("How it works")
                    })
                    .expect("walkthrough link");
                assert_eq!(help.is_disabled(), disabled);
                assert!(
                    tree.nodes
                        .iter()
                        .any(|(_, node)| node.value() == Some(expected)),
                    "missing {expected} at {size:?}"
                );
            };
            let mut desktop = desktop(false);
            check(&mut desktop, false, "How a capture works");
            desktop.start_test_run(&ctx, CaptureSnapshot::default());
            check(&mut desktop, true, "Login: Starting");
            desktop.request_stop();
            check(&mut desktop, true, "Stopping safely");
            desktop.poll_to_end(&ctx);
            check(&mut desktop, false, "Capture could not finish");
        }
    }

    #[test]
    fn a_new_login_resets_arrivals_in_file_and_live_import_runs() {
        for live_import in [false, true] {
            let ctx = egui::Context::default();
            let mut desktop = desktop(live_import);
            let live = live_import.then(|| LiveSnapshot {
                endpoint: "ws://127.0.0.1:23314/ws".into(),
                health: LiveHealth::Live,
                active_origin: None,
                standby_clients: 0,
                published_seq: 1,
                has_backup_candidate: true,
            });
            let first = CaptureSnapshot {
                capture_session: 1,
                stage: CaptureStage::Complete,
                sections: PerSection {
                    discs: Some(1),
                    agents: Some(1),
                    wengines: Some(1),
                },
                live: live.clone(),
                pull_history: None,
            };
            let (progress, _) = desktop.start_test_run(&ctx, first);
            let discs = Stop::Section(Section::Discs).index();
            let login = Stop::Login.index();
            assert!(desktop.arrivals[discs].is_some());
            let first_login = desktop.arrivals[login].unwrap().at;
            let second_login = first_login + Duration::from_secs(60);
            desktop.frozen_clock = Some(second_login);
            *progress.lock().unwrap() = CaptureSnapshot {
                capture_session: 2,
                stage: CaptureStage::RecoveringKey,
                sections: PerSection::default(),
                live: live.map(|live| LiveSnapshot {
                    health: LiveHealth::RecoveringKey,
                    published_seq: 0,
                    has_backup_candidate: false,
                    ..live
                }),
                pull_history: None,
            };
            desktop.poll(&ctx);
            assert_eq!(desktop.arrivals[login].unwrap().at, second_login);
            assert!(desktop.arrivals[discs].is_none());
        }
    }

    #[test]
    fn saved_start_on_launch_tries_once_on_the_first_frame() {
        let ctx = egui::Context::default();
        // A port of 0 blocks the run, so the attempt shows why instead of
        // starting a real capture.
        let opts = Options {
            live_port: 0,
            ..Options::default()
        };
        let preferences = Preferences {
            live_import: true,
            start_capture_on_launch: true,
            ..Preferences::default()
        };
        let mut desktop = Desktop::new(opts, std::env::temp_dir(), preferences);
        assert!(desktop.settings.options.live_import);
        assert!(desktop.notice.is_none());
        desktop.poll(&ctx);
        assert!(desktop.notice.is_some());
        assert!(matches!(desktop.run, Run::Idle));

        desktop.notice = None;
        desktop.poll(&ctx);
        assert!(desktop.notice.is_none());
    }

    #[test]
    fn the_game_exiting_stops_the_capture_and_then_closes_the_window() {
        let ctx = egui::Context::default();
        let mut desktop = desktop(false);
        let (_, cleaned) = desktop.start_test_run(&ctx, CaptureSnapshot::default());
        assert!(!desktop.close_pending);

        let watch = game_watch::tests::scripted(vec![Ok(true)]);
        game_watch::tests::wait_for_exit(&watch);
        desktop.settings.close_with_game = true;
        desktop.game_watch = Some(watch);
        desktop.poll(&ctx);
        assert!(desktop.close_pending);
        desktop.poll_to_end(&ctx);
        assert!(cleaned.get());
        // No new capture can start while the window is closing.
        desktop.start(&ctx);
        assert!(!desktop.busy());
    }

    #[test]
    fn the_close_with_game_setting_starts_and_stops_the_watch() {
        let ctx = egui::Context::default();
        let preferences = Preferences {
            close_with_game: true,
            ..Preferences::default()
        };
        let mut desktop = Desktop::new(Options::default(), std::env::temp_dir(), preferences);
        desktop.poll(&ctx);
        assert!(desktop.game_watch.is_some());
        desktop.settings.close_with_game = false;
        desktop.poll(&ctx);
        assert!(desktop.game_watch.is_none());
        assert!(!desktop.close_pending);
    }

    #[test]
    fn dropping_desktop_during_active_run_requests_stop_and_waits_for_cleanup() {
        let ctx = egui::Context::default();
        let mut desktop = desktop(true);
        let (_, cleaned) = desktop.start_test_run(&ctx, CaptureSnapshot::default());
        drop(desktop);
        assert!(cleaned.get());
    }
}
