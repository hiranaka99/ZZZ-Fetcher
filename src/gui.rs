//! Native capture workspace. Each run owns its worker, stop signal and subscriber.

mod log_sink;
mod log_view;
mod settings;
mod theme;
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
use crate::session::{Options, RunReport};
use eframe::egui;
use log_view::LogView;
use settings::{Settings, Validation, absolute_from};
use std::path::{Path, PathBuf};
use std::time::Duration;
use theme::{ERROR, MUTED, SETTINGS, TERMINAL, helper_text, semibold_font};
use worker::{Completion, Worker};

const MIN_WINDOW_SIZE: [f32; 2] = [760.0, 640.0];
const DEFAULT_WINDOW_SIZE: [f32; 2] = [1120.0, 760.0];
/// Below this width the setup column moves above the transcript.
const COMPACT_BELOW: f32 = 900.0;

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
            let desktop = review::prepare(Desktop::new(options, cwd), &cc.egui_ctx);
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

struct Desktop {
    settings: Settings,
    /// Whether a capture could start from `settings`; refreshed once per frame.
    validation: Validation,
    advanced_open: bool,
    cwd: PathBuf,
    version_label: String,
    run: Run,
    run_number: usize,
    /// The active run's latest progress and clock; the clock stays on screen
    /// after the run ends.
    progress: CaptureSnapshot,
    elapsed: Duration,
    log: LogView,
    /// The log file of the latest run, which may differ from the form by now.
    log_path: Option<PathBuf>,
    notice: Option<String>,
    close_pending: bool,
}

impl Desktop {
    fn new(options: Options, cwd: PathBuf) -> Self {
        let settings = Settings::new(options);
        Self {
            advanced_open: settings.customized(),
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
            progress: CaptureSnapshot::default(),
            elapsed: Duration::ZERO,
            log: LogView::default(),
            log_path: None,
            notice: None,
            close_pending: false,
        }
    }

    fn busy(&self) -> bool {
        matches!(self.run, Run::Active(_))
    }

    fn start(&mut self, ctx: &egui::Context) {
        if self.busy() || self.close_pending {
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
        self.progress = CaptureSnapshot::default();
        self.elapsed = Duration::ZERO;
        self.run_number += 1;
        self.log_path = Some(options.log.clone());
        self.log.push(
            format!(
                "Session {} · Live capture · {}",
                self.run_number,
                chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
            ),
            MUTED,
        );
        self.log.follow_tail();
        self.run = match Worker::spawn(ctx, worker::capture(options, self.run_number)) {
            Ok(worker) => Run::Active(worker),
            Err(e) => self.failed(format!("Cannot start the worker: {e}")),
        };
    }

    fn failed(&mut self, error: String) -> Run {
        self.log.push(format!("ERROR {error}"), ERROR);
        Run::Failed(error)
    }

    fn request_stop(&self) {
        if let Run::Active(worker) = &self.run {
            worker.request_stop();
        }
    }

    fn finish(&mut self, completion: Completion) {
        if let Some(error) = completion.log_error {
            let message = format!("The diagnostic log could not be fully saved: {error}");
            self.log.push(format!("ERROR {message}"), ERROR);
            self.notice = Some(message);
        }
        self.run = match completion.result {
            Ok(report) => Run::Saved(report),
            Err(error) => self.failed(error),
        };
    }

    fn poll(&mut self, ctx: &egui::Context) {
        match std::mem::replace(&mut self.run, Run::Idle) {
            Run::Active(mut worker) => {
                self.progress = worker.progress();
                self.elapsed = worker.elapsed();
                let ended = worker.drain(|event| self.log.push_event(event));
                self.log.note_dropped(worker.take_dropped());
                if ended {
                    // The transcript is complete, so the result follows its
                    // final line, and joining cannot block the frame.
                    self.finish(worker.join());
                } else {
                    self.run = Run::Active(worker);
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
            }
            settled => self.run = settled,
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
    }
}

impl eframe::App for Desktop {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        review::capture_when_settled(ui.ctx());
        let compact = ui.available_width() < COMPACT_BELOW;
        egui::Panel::top("product_header")
            .resizable(false)
            .exact_size(55.0)
            .frame(egui::Frame::NONE.fill(SETTINGS).inner_margin(egui::Margin {
                left: 20,
                right: 20,
                top: 12,
                bottom: 10,
            }))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new(crate::APP_NAME).font(semibold_font(24.0)));
                    ui.label(helper_text(&self.version_label))
                        .on_hover_text("Game version targeted by the bundled protocol assets; the installed client version is not detected.");
                });
            });
        let setup_frame = egui::Frame::NONE.fill(SETTINGS).inner_margin(16);
        if compact {
            egui::Panel::top("compact_capture_setup")
                .resizable(false)
                .exact_size(if self.settings.record { 190.0 } else { 150.0 })
                .frame(setup_frame)
                .show(ui, |ui| self.setup(ui, true));
        } else {
            egui::Panel::left("setup_column")
                .resizable(false)
                .exact_size(310.0)
                .frame(setup_frame)
                .show(ui, |ui| self.setup(ui, false));
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(TERMINAL).inner_margin(18))
            .show(ui, |ui| self.transcript(ui, compact));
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
