//! Native capture workspace. Each run owns its worker, stop signal and subscriber.

#[cfg(feature = "ui-review")]
mod review;

use crate::pipeline::{CaptureSnapshot, CaptureStage};
use eframe::egui::{self, Color32, FontFamily, FontId, RichText};
use std::collections::VecDeque;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tracing::Level;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::prelude::*;

const SETTINGS: Color32 = Color32::from_rgb(32, 37, 45);
const TEXT: Color32 = Color32::from_rgb(225, 231, 239);
const MUTED: Color32 = Color32::from_rgb(166, 178, 194);
const FIELD: Color32 = Color32::from_rgb(21, 26, 33);
const ACCENT: Color32 = Color32::from_rgb(40, 91, 145);
const TERMINAL: Color32 = Color32::from_rgb(17, 21, 27);
const ERROR: Color32 = Color32::from_rgb(255, 167, 171);
const WARNING: Color32 = Color32::from_rgb(245, 204, 133);
const SUCCESS: Color32 = Color32::from_rgb(166, 216, 187);
const MAX_LINES: usize = 2000;
const LOG_CHANNEL_SIZE: usize = 512;
const MAX_EVENT_BYTES: usize = 64 * 1024;
const LOG_FONT_SIZE: f32 = 13.0;
const LOG_ROW_HEIGHT: f32 = 20.0;
const SEMIBOLD_FAMILY: &str = "UI Semibold";

fn semibold_font(size: f32) -> FontId {
    static FAMILY: std::sync::LazyLock<FontFamily> =
        std::sync::LazyLock::new(|| FontFamily::Name(SEMIBOLD_FAMILY.into()));
    FontId::new(size, FAMILY.clone())
}

fn field_label(text: impl Into<String>) -> RichText {
    RichText::new(text)
        .font(semibold_font(13.0))
        .extra_letter_spacing(0.1)
}

fn helper_text(text: impl Into<String>) -> RichText {
    RichText::new(text)
        .size(13.0)
        .line_height(Some(18.0))
        .extra_letter_spacing(0.08)
        .color(MUTED)
}

fn body_text(text: impl Into<String>) -> RichText {
    RichText::new(text)
        .size(14.0)
        .line_height(Some(20.0))
        .extra_letter_spacing(0.08)
}

pub fn launch(mut args: crate::Args) -> Result<(), String> {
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
    args.out = absolute_from(&defaults, &args.out);
    args.log = absolute_from(&defaults, &args.log);
    args.record = args.record.map(|path| absolute_from(&cwd, &path));
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../resources/app-icon.png"))
        .map_err(|error| format!("Cannot load the app icon: {error}"))?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(crate::APP_NAME)
            .with_inner_size(review_window_size())
            .with_min_inner_size([760.0, 640.0])
            .with_icon(icon),
        ..Default::default()
    };
    eframe::run_native(
        crate::APP_NAME,
        options,
        Box::new(move |cc| {
            configure_style(&cc.egui_ctx);
            let desktop = Desktop::new(args, cwd);
            #[cfg(feature = "ui-review")]
            let desktop = review::prepare(desktop, &cc.egui_ctx);
            Ok(Box::new(desktop))
        }),
    )
    .map_err(|e| format!("Cannot open the desktop window: {e}"))
}

fn review_window_size() -> [f32; 2] {
    #[cfg(feature = "ui-review")]
    if let Ok(value) = std::env::var("ZZZ_FETCHER_REVIEW_SIZE")
        && let Some((width, height)) = value.split_once('x')
        && let (Ok(width), Ok(height)) = (width.parse::<f32>(), height.parse::<f32>())
        && width.is_finite()
        && height.is_finite()
    {
        return [width.max(760.0), height.max(640.0)];
    }
    [1120.0, 760.0]
}

fn absolute_from(base: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    }
}

fn configure_style(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let windows = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\Windows"));
    for (name, file, family) in [
        ("Windows UI", "segoeui.ttf", FontFamily::Proportional),
        ("Windows log", "consola.ttf", FontFamily::Monospace),
    ] {
        if let Ok(bytes) = std::fs::read(windows.join("Fonts").join(file)) {
            fonts
                .font_data
                .insert(name.into(), Arc::new(egui::FontData::from_owned(bytes)));
            fonts
                .families
                .entry(family)
                .or_default()
                .insert(0, name.into());
        }
    }
    // A separate family selects the real weight; egui's `strong` only changes
    // emphasis color. Keep regular/bundled fallback coverage for missing glyphs.
    let mut semibold = fonts.families[&FontFamily::Proportional].clone();
    if let Ok(bytes) = std::fs::read(windows.join("Fonts").join("seguisb.ttf")) {
        fonts.font_data.insert(
            SEMIBOLD_FAMILY.into(),
            Arc::new(egui::FontData::from_owned(bytes)),
        );
        semibold.insert(0, SEMIBOLD_FAMILY.into());
    }
    fonts
        .families
        .insert(FontFamily::Name(SEMIBOLD_FAMILY.into()), semibold);
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(egui::SystemTheme::Dark));
    ctx.global_style_mut(|style| {
        style
            .text_styles
            .insert(egui::TextStyle::Body, FontId::proportional(14.0));
        style
            .text_styles
            .insert(egui::TextStyle::Button, semibold_font(14.0));
        style
            .text_styles
            .insert(egui::TextStyle::Small, FontId::proportional(13.0));
        style
            .text_styles
            .insert(egui::TextStyle::Heading, semibold_font(18.0));
        style
            .text_styles
            .insert(egui::TextStyle::Monospace, FontId::monospace(LOG_FONT_SIZE));
        style.spacing.item_spacing = egui::vec2(8.0, 7.0);
        style.spacing.button_padding = egui::vec2(10.0, 6.0);
        style.spacing.interact_size.y = 30.0;
        style.visuals = egui::Visuals::dark();
        let visuals = &mut style.visuals;
        visuals.override_text_color = Some(TEXT);
        visuals.weak_text_color = Some(MUTED);
        visuals.panel_fill = SETTINGS;
        visuals.window_fill = FIELD;
        visuals.faint_bg_color = SETTINGS;
        visuals.extreme_bg_color = FIELD;
        visuals.text_edit_bg_color = Some(FIELD);
        visuals.code_bg_color = TERMINAL;
        visuals.warn_fg_color = WARNING;
        visuals.error_fg_color = ERROR;
        visuals.hyperlink_color = Color32::from_rgb(147, 184, 226);
        visuals.window_stroke = egui::Stroke::new(1.0, Color32::from_rgb(52, 62, 76));
        visuals.selection.bg_fill = ACCENT;
        visuals.selection.stroke = egui::Stroke::new(1.0, TEXT);
        visuals.text_cursor.stroke = egui::Stroke::new(1.5, TEXT);
        visuals.collapsing_header_frame = true;
        visuals.disabled_alpha = 0.8;
        for (widget, fill, border) in [
            (
                &mut visuals.widgets.noninteractive,
                SETTINGS,
                Color32::from_rgb(52, 62, 76),
            ),
            (
                &mut visuals.widgets.inactive,
                Color32::from_rgb(72, 84, 101),
                Color32::from_rgb(66, 79, 97),
            ),
            (
                &mut visuals.widgets.hovered,
                Color32::from_rgb(41, 53, 68),
                Color32::from_rgb(113, 140, 172),
            ),
            (
                &mut visuals.widgets.active,
                ACCENT,
                Color32::from_rgb(130, 167, 208),
            ),
            (
                &mut visuals.widgets.open,
                Color32::from_rgb(38, 55, 71),
                Color32::from_rgb(113, 140, 172),
            ),
        ] {
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.bg_stroke = egui::Stroke::new(1.0, border);
            widget.fg_stroke = egui::Stroke::new(1.0, TEXT);
            widget.corner_radius = egui::CornerRadius::same(4);
            widget.expansion = 0.0;
        }
        visuals.widgets.inactive.weak_bg_fill = FIELD;
    });
}

// The display string is not the source of truth until the user edits it. Native
// dialogs can return valid Windows paths that are not representable as UTF-8.
struct PathField {
    path: PathBuf,
    text: String,
}

impl PathField {
    fn new(path: PathBuf) -> Self {
        let text = path.to_string_lossy().into_owned();
        Self { path, text }
    }
    fn set(&mut self, path: PathBuf) {
        self.text = path.to_string_lossy().into_owned();
        self.path = path;
    }
    fn resolved(&self, cwd: &Path) -> PathBuf {
        absolute_from(cwd, &self.path)
    }
    fn edit(&mut self, ui: &mut egui::Ui, label: &str, kind: Picker) {
        self.edit_path(ui, label, kind, false);
    }
    fn compact_edit(&mut self, ui: &mut egui::Ui, label: &str, kind: Picker) {
        self.edit_path(ui, label, kind, true);
    }
    fn edit_path(&mut self, ui: &mut egui::Ui, label: &str, kind: Picker, basename_only: bool) {
        let label_id = ui.label(field_label(label)).id;
        let field_width = ui.available_width();
        let mut basename = self
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        ui.horizontal(|ui| {
            let button_width = ui
                .painter()
                .layout_no_wrap(
                    "Browse…".into(),
                    egui::TextStyle::Button.resolve(ui.style()),
                    TEXT,
                )
                .size()
                .x
                + ui.spacing().button_padding.x * 2.0;
            let width = (field_width - button_width - ui.spacing().item_spacing.x).max(40.0);
            let response = ui.add_sized(
                [width, 30.0],
                egui::TextEdit::singleline(if basename_only {
                    &mut basename
                } else {
                    &mut self.text
                })
                .desired_width(width),
            );
            let response = response.labelled_by(label_id).on_hover_text(&self.text);
            if response.changed() {
                if basename_only {
                    self.path.set_file_name(&basename);
                    self.text = self.path.to_string_lossy().into_owned();
                } else {
                    self.path = PathBuf::from(&self.text);
                }
            }
            if ui.button("Browse…").clicked() {
                let mut dialog = rfd::FileDialog::new().set_title(label);
                if let Some(parent) = self
                    .path
                    .parent()
                    .filter(|path| !path.as_os_str().is_empty())
                {
                    dialog = dialog.set_directory(parent);
                }
                if let Some(name) = self.path.file_name() {
                    dialog = dialog.set_file_name(name.to_string_lossy());
                }
                let chosen = match kind {
                    Picker::Export => dialog.add_filter("Optimizer export", &["json"]).save_file(),
                    Picker::Recording => dialog
                        .add_filter("Datagram recording", &["jsonl"])
                        .save_file(),
                    Picker::Log => dialog.add_filter("Log file", &["log", "txt"]).save_file(),
                };
                if let Some(path) = chosen {
                    self.set(path);
                }
            }
        });
        if !basename_only && let Some(name) = self.path.file_name() {
            ui.scope(|ui| {
                ui.set_max_width(field_width);
                ui.add(egui::Label::new(helper_text(name.to_string_lossy())).truncate())
                    .on_hover_text(&self.text);
            });
        }
    }
}

enum Picker {
    Export,
    Recording,
    Log,
}

struct Settings {
    args: crate::Args,
    out: PathField,
    log: PathField,
    recording: PathField,
    record: bool,
    anchor: String,
    advanced: bool,
}

impl Settings {
    fn new(args: crate::Args) -> Self {
        let advanced = args.anchor.is_some()
            || args.brute_window != crate::pipeline::DEFAULT_BRUTE_WINDOW
            || args.timeout != 600
            || args.grace != 5
            || args.source != env!("CARGO_PKG_NAME")
            || args.record.is_some();
        Self {
            out: PathField::new(args.out.clone()),
            log: PathField::new(args.log.clone()),
            recording: PathField::new(
                args.record
                    .clone()
                    .unwrap_or_else(|| args.out.with_file_name("zzz-capture.jsonl")),
            ),
            record: args.record.is_some(),
            anchor: args.anchor.clone().unwrap_or_default(),
            args,
            advanced,
        }
    }
    fn run_args(&self, cwd: &Path) -> Result<crate::Args, String> {
        let mut args = self.args.clone();
        args.gui = false;
        args.record = self
            .record
            .then(|| self.recording_destination(cwd))
            .transpose()?;
        args.anchor = (!self.anchor.trim().is_empty()).then(|| self.anchor.clone());
        args.out = self.out.resolved(cwd);
        args.log = self.log.resolved(cwd);
        Ok(args)
    }
    fn recording_destination(&self, cwd: &Path) -> Result<PathBuf, String> {
        if self.recording.path.as_os_str().is_empty() {
            return Err("Choose a recording filename.".into());
        }
        let configured = self.recording.resolved(cwd);
        if configured.is_dir() || configured.file_name().is_none() {
            return Err("Choose a recording filename, not a folder.".into());
        }
        let out = self.out.resolved(cwd);
        let log = self.log.resolved(cwd);
        if paths_match(&configured, &out) || paths_match(&configured, &log) {
            return Err("Choose a recording name different from the export and log.".into());
        }
        fresh_recording_path(&configured, &[&out, &log])
    }
    fn reset_advanced(&mut self) {
        self.anchor.clear();
        self.args.brute_window = crate::pipeline::DEFAULT_BRUTE_WINDOW;
        self.args.timeout = 600;
        self.args.grace = 5;
        self.args.source = env!("CARGO_PKG_NAME").into();
        self.record = false;
    }
    fn problem(&self, cwd: &Path) -> Option<String> {
        if let Some(problem) = destination_problem(&self.out, cwd, "Export") {
            return Some(problem);
        }
        if let Some(problem) = destination_problem(&self.log, cwd, "Log") {
            return Some(problem);
        }
        if !self.anchor.trim().is_empty()
            && let Err(e) = crate::capture::parse_anchor(&self.anchor)
        {
            return Some(format!("Anchor time: {e}"));
        }
        let out = self.out.resolved(cwd);
        let log = self.log.resolved(cwd);
        if paths_match(&out, &log) {
            return Some("Export and log must use different files.".into());
        }
        if self.record {
            let recording = match self.recording_destination(cwd) {
                Ok(path) => PathField::new(path),
                Err(error) => return Some(error),
            };
            if let Some(problem) = destination_problem(&recording, cwd, "Recording") {
                return Some(problem);
            }
        }
        None
    }
}

fn fresh_recording_path(base: &Path, reserved: &[&Path]) -> Result<PathBuf, String> {
    if !base.exists() && !reserved.iter().any(|path| paths_match(base, path)) {
        return Ok(base.to_owned());
    }
    let stem = base.file_stem().ok_or("Choose a recording filename.")?;
    for number in 2..=9999 {
        let mut name = stem.to_os_string();
        name.push(format!("-{number}"));
        if let Some(extension) = base.extension() {
            name.push(".");
            name.push(extension);
        }
        let candidate = base.with_file_name(name);
        if !candidate.exists() && !reserved.iter().any(|path| paths_match(&candidate, path)) {
            return Ok(candidate);
        }
    }
    Err("Choose another recording name; this name has too many saved recordings.".into())
}

fn destination_problem(field: &PathField, cwd: &Path, name: &str) -> Option<String> {
    if field.path.as_os_str().is_empty() {
        return Some(format!("Choose a {name} filename."));
    }
    let path = field.resolved(cwd);
    if path.is_dir() || path.file_name().is_none() {
        return Some(format!("{name} needs a filename, not a folder."));
    }
    if !path.parent().is_some_and(Path::is_dir) {
        return Some(format!(
            "{name} folder does not exist. Choose an existing folder."
        ));
    }
    if path
        .metadata()
        .is_ok_and(|metadata| metadata.permissions().readonly())
    {
        return Some(format!(
            "{name} file is read-only. Choose another filename."
        ));
    }
    None
}

fn paths_match(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    let normalize = |path: &Path| {
        std::fs::canonicalize(path)
            .or_else(|_| {
                let parent = std::fs::canonicalize(path.parent().unwrap_or(Path::new(".")))?;
                Ok::<_, io::Error>(parent.join(path.file_name().unwrap_or_default()))
            })
            .unwrap_or_else(|_| path.to_path_buf())
    };
    normalize(left)
        .as_os_str()
        .as_encoded_bytes()
        .eq_ignore_ascii_case(normalize(right).as_os_str().as_encoded_bytes())
}

struct LogEvent {
    text: String,
    level: Level,
}

#[derive(Clone)]
struct UiLog {
    sender: mpsc::SyncSender<LogEvent>,
    dropped: Arc<AtomicUsize>,
    ctx: egui::Context,
}

struct EventWriter {
    sink: UiLog,
    bytes: Vec<u8>,
    level: Level,
    truncated: bool,
}

impl<'a> MakeWriter<'a> for UiLog {
    type Writer = EventWriter;
    fn make_writer(&'a self) -> Self::Writer {
        self.event(Level::INFO)
    }
    fn make_writer_for(&'a self, metadata: &tracing::Metadata<'_>) -> Self::Writer {
        self.event(*metadata.level())
    }
}

impl UiLog {
    fn event(&self, level: Level) -> EventWriter {
        EventWriter {
            sink: self.clone(),
            bytes: Vec::new(),
            level,
            truncated: false,
        }
    }
}

impl Write for EventWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let take = bytes
            .len()
            .min(MAX_EVENT_BYTES.saturating_sub(self.bytes.len()));
        self.bytes.extend_from_slice(&bytes[..take]);
        self.truncated |= take != bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for EventWriter {
    fn drop(&mut self) {
        if self.bytes.is_empty() {
            return;
        }
        let mut text = String::from_utf8_lossy(&self.bytes).into_owned();
        if self.truncated {
            text.push_str(
                "\nWARN Log event shortened in the view; full text is in the log file.\n",
            );
        }
        match self.sink.sender.try_send(LogEvent {
            text,
            level: self.level,
        }) {
            Ok(()) => {}
            Err(mpsc::TrySendError::Full(_)) => {
                self.sink.dropped.fetch_add(1, Ordering::Relaxed);
            }
            Err(mpsc::TrySendError::Disconnected(_)) => {}
        }
        self.sink.ctx.request_repaint();
    }
}

struct CheckedFile {
    file: Mutex<std::fs::File>,
    error: Mutex<Option<String>>,
}
#[derive(Clone)]
struct FileLog(Arc<CheckedFile>);
struct FileWriter<'a> {
    file: std::sync::MutexGuard<'a, std::fs::File>,
    error: &'a Mutex<Option<String>>,
}

impl<'a> MakeWriter<'a> for FileLog {
    type Writer = FileWriter<'a>;
    fn make_writer(&'a self) -> Self::Writer {
        FileWriter {
            file: self.0.file.lock().unwrap_or_else(|e| e.into_inner()),
            error: &self.0.error,
        }
    }
}

impl Write for FileWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let result = self.file.write(bytes);
        if let Err(e) = &result {
            *self.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(e.to_string());
        }
        result
    }
    fn flush(&mut self) -> io::Result<()> {
        let result = self.file.flush();
        if let Err(e) = &result {
            *self.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(e.to_string());
        }
        result
    }
}

struct Completion {
    result: Result<crate::session::RunReport, String>,
    log_error: Option<String>,
}

fn run_worker(
    args: crate::Args,
    stop: Arc<AtomicBool>,
    ui_log: UiLog,
    run_number: usize,
    progress: Arc<Mutex<CaptureSnapshot>>,
) -> Completion {
    let file = match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&args.log)
    {
        Ok(file) => file,
        Err(e) => {
            return Completion {
                result: Err(format!("Cannot open log {}: {e}", args.log.display())),
                log_error: None,
            };
        }
    };
    let file_log = FileLog(Arc::new(CheckedFile {
        file: Mutex::new(file),
        error: Mutex::new(None),
    }));
    let subscriber = tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_target(false)
                .with_writer(file_log.clone()),
        )
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_target(false)
                .with_writer(ui_log),
        );
    let result = tracing::subscriber::with_default(subscriber, || {
        tracing::info!(
            "Session {run_number} started · {} {} · {}",
            crate::APP_NAME,
            env!("CARGO_PKG_VERSION"),
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
        );
        tracing::info!(
            "Log: {}; export: {}",
            args.log.display(),
            args.out.display()
        );
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::session::run_observed(args, stop, |snapshot| {
                *progress.lock().unwrap_or_else(|error| error.into_inner()) = snapshot;
            })
        }));
        let result = match result {
            Ok(result) => result,
            Err(panic) => Err(format!("Worker panicked: {}", panic_text(panic))),
        };
        match &result {
            Ok(report) => tracing::info!(
                "Session {run_number} finished: {} discs, {} agents, {} W-Engines; partial={}, cancelled={}; saved {}",
                report.discs,
                report.agents,
                report.wengines,
                report.partial,
                report.cancelled,
                report.out.display()
            ),
            Err(error) => tracing::error!("Session {run_number} failed: {error}"),
        }
        result
    });
    let sync_error = file_log
        .0
        .file
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .sync_data()
        .err()
        .map(|e| e.to_string());
    let log_error = file_log
        .0
        .error
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .or(sync_error);
    Completion { result, log_error }
}

fn panic_text(panic: Box<dyn std::any::Any + Send>) -> String {
    if let Some(text) = panic.downcast_ref::<String>() {
        text.clone()
    } else if let Some(text) = panic.downcast_ref::<&str>() {
        (*text).into()
    } else {
        "unknown panic payload".into()
    }
}

struct Worker {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
    logs: mpsc::Receiver<LogEvent>,
    completion: mpsc::Receiver<Completion>,
    pending: Option<Completion>,
    disconnected: bool,
    dropped: Arc<AtomicUsize>,
    started: Instant,
    progress: Arc<Mutex<CaptureSnapshot>>,
}

struct LogLine {
    text: String,
    color: Color32,
    width: f32,
}

struct Desktop {
    settings: Settings,
    cwd: PathBuf,
    version_label: String,
    worker: Option<Worker>,
    lines: VecDeque<LogLine>,
    line_width: f32,
    width_dirty: bool,
    trimmed: usize,
    dropped: usize,
    follow: bool,
    jump_tail: bool,
    run_number: usize,
    report: Option<crate::session::RunReport>,
    failure: Option<String>,
    notice: Option<String>,
    log_path: Option<PathBuf>,
    elapsed: Duration,
    close_pending: bool,
    progress: CaptureSnapshot,
}

impl Desktop {
    fn new(args: crate::Args, cwd: PathBuf) -> Self {
        Self {
            settings: Settings::new(args),
            cwd,
            version_label: format!(
                "App {} · Game {}",
                env!("CARGO_PKG_VERSION"),
                crate::assets::game_version()
            ),
            worker: None,
            lines: VecDeque::new(),
            line_width: 0.0,
            width_dirty: false,
            trimmed: 0,
            dropped: 0,
            follow: true,
            jump_tail: false,
            run_number: 0,
            report: None,
            failure: None,
            notice: None,
            log_path: None,
            elapsed: Duration::ZERO,
            close_pending: false,
            progress: CaptureSnapshot::default(),
        }
    }
    fn append(&mut self, ctx: &egui::Context, text: String, color: Color32) {
        let width = ctx.fonts_mut(|fonts| {
            let font = FontId::monospace(LOG_FONT_SIZE);
            text.chars()
                .map(|character| fonts.glyph_width(&font, character))
                .sum()
        });
        self.line_width = self.line_width.max(width);
        self.lines.push_back(LogLine { text, color, width });
        if self.lines.len() > MAX_LINES {
            if let Some(removed) = self.lines.pop_front() {
                self.width_dirty |= removed.width >= self.line_width;
            }
            self.trimmed += 1;
        }
    }
    fn append_event(&mut self, ctx: &egui::Context, event: LogEvent) {
        let color = match event.level {
            Level::ERROR => ERROR,
            Level::WARN => WARNING,
            Level::INFO => TEXT,
            _ => MUTED,
        };
        for line in event.text.lines() {
            self.append(ctx, line.trim_end_matches('\r').to_owned(), color);
        }
    }
    fn start(&mut self, ctx: &egui::Context) {
        if self.worker.is_some() || self.close_pending {
            return;
        }
        if let Some(problem) = self.settings.problem(&self.cwd) {
            self.notice = Some(problem);
            return;
        }
        let args = match self.settings.run_args(&self.cwd) {
            Ok(args) => args,
            Err(error) => {
                self.notice = Some(error);
                return;
            }
        };
        // Clear only the previous result, not the transcript. File existence is
        // never treated as proof that this run wrote a successful export.
        self.report = None;
        self.failure = None;
        self.notice = None;
        self.progress = CaptureSnapshot::default();
        self.run_number += 1;
        self.elapsed = Duration::ZERO;
        self.log_path = Some(self.settings.log.resolved(&self.cwd));
        self.append(
            ctx,
            format!(
                "Session {} · Live capture · {}",
                self.run_number,
                chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
            ),
            MUTED,
        );
        self.follow = true;
        self.jump_tail = true;
        let stop = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicUsize::new(0));
        let (log_tx, logs) = mpsc::sync_channel(LOG_CHANNEL_SIZE);
        // Completion has its own unbounded channel: busy logging cannot lose it.
        let (done_tx, completion) = mpsc::channel();
        let ui_log = UiLog {
            sender: log_tx,
            dropped: dropped.clone(),
            ctx: ctx.clone(),
        };
        let worker_stop = stop.clone();
        let repaint = ctx.clone();
        let run_number = self.run_number;
        let progress = Arc::new(Mutex::new(CaptureSnapshot::default()));
        let worker_progress = progress.clone();
        match thread::Builder::new()
            .name("zzz-fetcher-session".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run_worker(args, worker_stop, ui_log, run_number, worker_progress)
                }));
                let completion = match result {
                    Ok(completion) => completion,
                    Err(panic) => Completion {
                        result: Err(format!("Worker panicked: {}", panic_text(panic))),
                        log_error: None,
                    },
                };
                let _ = done_tx.send(completion);
                repaint.request_repaint();
            }) {
            Ok(thread) => {
                self.worker = Some(Worker {
                    stop,
                    thread,
                    logs,
                    completion,
                    pending: None,
                    disconnected: false,
                    dropped,
                    started: Instant::now(),
                    progress,
                })
            }
            Err(e) => self.fail(ctx, format!("Cannot start the worker: {e}")),
        }
    }
    fn fail(&mut self, ctx: &egui::Context, error: String) {
        self.append(ctx, format!("ERROR {error}"), ERROR);
        self.failure = Some(error);
        self.report = None;
    }
    fn request_stop(&mut self) {
        if let Some(worker) = &self.worker {
            worker.stop.store(true, Ordering::Relaxed);
        }
    }
    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(mut worker) = self.worker.take() {
            self.progress = *worker
                .progress
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            self.elapsed = worker.started.elapsed();
            // A bounded batch prevents a hot producer monopolizing the UI frame.
            let drain_started = Instant::now();
            let mut logs_drained = false;
            for _ in 0..LOG_CHANNEL_SIZE {
                match worker.logs.try_recv() {
                    Ok(event) => self.append_event(ctx, event),
                    Err(_) => {
                        logs_drained = true;
                        break;
                    }
                }
                if drain_started.elapsed() >= Duration::from_millis(8) {
                    break;
                }
            }
            if !logs_drained {
                ctx.request_repaint();
            }
            let dropped = worker.dropped.swap(0, Ordering::Relaxed);
            if dropped != 0 {
                self.dropped += dropped;
                self.append(ctx, format!("WARN {dropped} log events skipped in this view because it could not keep up; the log file retains them."), WARNING);
            }
            if worker.pending.is_none() && !worker.disconnected {
                match worker.completion.try_recv() {
                    Ok(completion) => worker.pending = Some(completion),
                    Err(mpsc::TryRecvError::Disconnected) => worker.disconnected = true,
                    Err(mpsc::TryRecvError::Empty) => {}
                }
            }
            let finished = worker.thread.is_finished();
            if logs_drained && finished {
                // A final event can arrive between observing an empty queue
                // and the thread finishing. Defer joining if that happened.
                if let Ok(event) = worker.logs.try_recv() {
                    self.append_event(ctx, event);
                    logs_drained = false;
                    ctx.request_repaint();
                }
            }
            if finished && logs_drained {
                // All queued log events have been displayed. Join only after
                // that bounded drain so completion follows the final log line.
                let dropped = worker.dropped.swap(0, Ordering::Relaxed);
                if dropped != 0 {
                    self.dropped += dropped;
                    self.append(ctx, format!("WARN {dropped} final log events skipped in this view; consult the saved log."), WARNING);
                }
                let joined = worker.thread.join();
                if let Err(panic) = joined {
                    self.fail(ctx, format!("Worker panicked: {}", panic_text(panic)));
                } else {
                    // It may have sent the result between the first receive and
                    // is_finished. Joining makes this final receive race-free.
                    let completion = worker.pending.or_else(|| worker.completion.try_recv().ok());
                    match completion {
                        Some(completion) => {
                            if let Some(error) = completion.log_error {
                                let message =
                                    format!("The diagnostic log could not be fully saved: {error}");
                                self.append(ctx, format!("ERROR {message}"), ERROR);
                                self.notice = Some(message);
                            }
                            match completion.result {
                                Ok(report) => self.report = Some(report),
                                Err(error) => self.fail(ctx, error),
                            }
                        }
                        None => self.fail(
                            ctx,
                            "Worker disconnected without a result. No new export is confirmed."
                                .into(),
                        ),
                    }
                }
            } else {
                if worker.disconnected && self.failure.is_none() {
                    self.fail(
                        ctx,
                        "Worker result channel disconnected. Waiting for capture cleanup.".into(),
                    );
                    worker.stop.store(true, Ordering::Relaxed);
                }
                self.worker = Some(worker);
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        if ctx.input(|input| input.viewport().close_requested()) && self.worker.is_some() {
            self.close_pending = true;
            self.request_stop();
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        if self.close_pending && self.worker.is_none() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
    fn state(&self) -> (&'static str, Color32) {
        if let Some(worker) = &self.worker {
            if self.close_pending || worker.stop.load(Ordering::Relaxed) {
                ("Stopping safely…", WARNING)
            } else {
                match self.progress.stage {
                    CaptureStage::Starting => ("Starting capture…", TEXT),
                    CaptureStage::WaitingForTraffic | CaptureStage::WaitingForLogin => {
                        ("Ready for game login", TEXT)
                    }
                    CaptureStage::RecoveringKey => ("Reading game login…", TEXT),
                    CaptureStage::CollectingInventory => ("Collecting inventory…", TEXT),
                    CaptureStage::Complete => ("Finishing export…", SUCCESS),
                }
            }
        } else if self.failure.is_some() {
            ("Capture could not finish", ERROR)
        } else if let Some(report) = &self.report {
            if report.partial {
                ("Partial export saved", WARNING)
            } else if report.omitted > 0 || report.cancelled {
                ("Export saved with notes", WARNING)
            } else {
                ("Export saved", SUCCESS)
            }
        } else {
            if self.settings.problem(&self.cwd).is_some() {
                ("Check capture settings", WARNING)
            } else {
                ("Ready to capture", TEXT)
            }
        }
    }

    fn next_step(&self) -> &'static str {
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.stop.load(Ordering::Relaxed))
        {
            "Finishing capture cleanup. Inventory received so far will be saved."
        } else if self.worker.is_some() {
            match self.progress.stage {
                CaptureStage::Starting => "Wait for capture to start before entering the game.",
                CaptureStage::WaitingForTraffic | CaptureStage::WaitingForLogin => {
                    "Log into the game now, then open your inventory screens."
                }
                CaptureStage::RecoveringKey => "Keep the game open while the login is read.",
                CaptureStage::CollectingInventory => {
                    "Open Drive Discs, Agents and W-Engines. Capture stops when all three arrive."
                }
                CaptureStage::Complete => "All inventory sections received. Saving your export…",
            }
        } else if self.report.is_some() {
            "Import the JSON in Zenless Optimizer → Settings → Upload."
        } else if self.failure.is_some() {
            "Check the message below, then start a new capture from the game's login screen."
        } else {
            "Leave the game at its login screen, then choose Start capture."
        }
    }

    fn region_field(&mut self, ui: &mut egui::Ui) {
        let label = ui.label(field_label("Region")).id;
        egui::ComboBox::from_id_salt("region")
            .selected_text(
                self.settings
                    .args
                    .region
                    .as_deref()
                    .unwrap_or("Auto-detect"),
            )
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.settings.args.region, None, "Auto-detect");
                for region in ["Europe", "America", "Asia", "TW,HK,MO"] {
                    ui.selectable_value(
                        &mut self.settings.args.region,
                        Some(region.into()),
                        region,
                    );
                }
            })
            .response
            .labelled_by(label)
            .on_hover_text("Auto-detect selects your region from the game login.");
    }

    fn capture_button(&mut self, ui: &mut egui::Ui, width: f32) {
        let busy = self.worker.is_some();
        let stopping = self
            .worker
            .as_ref()
            .is_some_and(|w| w.stop.load(Ordering::Relaxed));
        let problem = (!busy).then(|| self.settings.problem(&self.cwd)).flatten();
        let label = if stopping {
            "Stopping…"
        } else if busy {
            "Stop capture"
        } else if self.run_number > 0 {
            "Start new capture"
        } else {
            "Start capture"
        };
        let button = egui::Button::new(RichText::new(label).font(semibold_font(14.0)).color(TEXT))
            .min_size(egui::vec2(width.max(80.0), 40.0))
            .fill(if busy { FIELD } else { ACCENT });
        let response = ui
            .add_enabled_ui(
                !stopping && !self.close_pending && (busy || problem.is_none()),
                |ui| ui.add_sized([width.max(80.0), 40.0], button),
            )
            .inner;
        if let Some(problem) = problem {
            response.clone().on_disabled_hover_text(problem);
        }
        if response.clicked() {
            if busy {
                self.request_stop();
            } else {
                self.start(&ui.ctx().clone());
            }
        }
    }

    fn settings_button(&mut self, ui: &mut egui::Ui) {
        let response = ui.add_enabled(
            self.worker.is_none() && !self.close_pending,
            egui::Button::new("More settings…").min_size(egui::vec2(116.0, 32.0)),
        );
        if response.clicked() {
            self.settings.advanced = !self.settings.advanced;
        }
        let mut open = self.settings.advanced;
        egui::Popup::from_response(&response).open_bool(&mut open)
            .width(360.0_f32.min(ui.ctx().content_rect().width() - 32.0))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.heading("Capture settings");
                ui.label(helper_text("The defaults work for normal captures."));
                ui.add_space(8.0);
                ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                egui::ScrollArea::vertical().max_height((ui.ctx().content_rect().height() * 0.42).max(140.0))
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible).show(ui, |ui| {
                    ui.add_enabled_ui(self.worker.is_none(), |ui| {
                        numeric(ui, "Stop after", &mut self.settings.args.timeout);
                        ui.label(helper_text("Maximum capture time. Set 0 for no time limit."));
                        numeric(ui, "Wait after inventory arrives", &mut self.settings.args.grace);
                        ui.add_space(12.0);
                        ui.checkbox(&mut self.settings.record, "Save diagnostic recording");
                        ui.label(helper_text("Only needed for troubleshooting."));
                        if self.settings.record {
                            self.settings.recording.edit(ui, "Recording filename", Picker::Recording);
                            ui.label(helper_text("Previous recordings are kept. A new numbered filename is chosen automatically."));
                            if let Err(error) = self.settings.recording_destination(&self.cwd) {
                                ui.label(helper_text(error).color(ERROR));
                            }
                        }
                        ui.add_space(12.0);
                        ui.collapsing("Session key recovery", |ui| {
                            let label = ui.label(field_label("Login time override (optional)")).id;
                            ui.add(egui::TextEdit::singleline(&mut self.settings.anchor).desired_width(ui.available_width()).hint_text("Use capture time")).labelled_by(label);
                            ui.label(helper_text("Unix seconds, RFC3339, or YYYY-MM-DD HH:MM:SS."));
                            numeric(ui, "Search around login time", &mut self.settings.args.brute_window);
                        });
                        ui.collapsing("Log and export details", |ui| {
                            self.settings.log.edit(ui, "Log file", Picker::Log);
                            let label = ui.label(field_label("Export source name")).id;
                            ui.add(egui::TextEdit::singleline(&mut self.settings.args.source).desired_width(ui.available_width())).labelled_by(label);
                        });
                    });
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Restore defaults").clicked() { self.settings.reset_advanced(); }
                    if ui.button("Done").clicked() { ui.close(); }
                });
            });
        self.settings.advanced = open;
    }

    fn setup(&mut self, ui: &mut egui::Ui, compact: bool) {
        let busy = self.worker.is_some();
        egui::Panel::bottom(if compact {
            "compact_capture_actions"
        } else {
            "capture_actions"
        })
        .resizable(false)
        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
            left: 0,
            right: 0,
            top: 12,
            bottom: 0,
        }))
        .show(ui, |ui| {
            if compact {
                ui.horizontal(|ui| {
                    self.capture_button(ui, (ui.available_width() - 128.0).max(80.0));
                    self.settings_button(ui);
                });
            } else {
                self.capture_button(ui, ui.available_width());
                ui.add_space(4.0);
                self.settings_button(ui);
            }
            if !busy
                && !compact
                && let Some(problem) = self.settings.problem(&self.cwd)
            {
                ui.label(helper_text(problem).color(ERROR));
                if ui.link("Review settings").clicked() {
                    self.settings.advanced = true;
                }
            }
            if self.settings.record && !busy {
                ui.horizontal_wrapped(|ui| {
                    ui.label(helper_text("Diagnostic recording is on."));
                    if ui.link("Turn off").clicked() {
                        self.settings.record = false;
                    }
                });
            }
        });
        if compact {
            egui::ScrollArea::vertical()
                .id_salt("compact_essentials")
                .auto_shrink([false, false])
                .min_scrolled_height(0.0)
                .show(ui, |ui| {
                    ui.add_enabled_ui(!busy && !self.close_pending, |ui| {
                        ui.columns(2, |columns| {
                            self.region_field(&mut columns[0]);
                            self.settings.out.compact_edit(
                                &mut columns[1],
                                "Export filename",
                                Picker::Export,
                            );
                        });
                    });
                });
        } else {
            egui::ScrollArea::vertical().id_salt("setup_scroll").auto_shrink([false, false]).min_scrolled_height(0.0)
                .show(ui, |ui| {
                    ui.heading("Capture");
                    ui.add_space(10.0);
                    ui.label(body_text("Start at the game's login screen."));
                    ui.label(helper_text("Then log in and open Drive Discs, Agents and W-Engines."));
                    ui.add_space(22.0);
                    ui.add_enabled_ui(!busy && !self.close_pending, |ui| {
                        self.region_field(ui);
                        ui.add_space(14.0);
                        self.settings.out.edit(ui, "Save export to", Picker::Export);
                        ui.label(helper_text("Saved only when inventory is available."));
                    });
                    ui.add_space(20.0);
                    ui.collapsing("Already logged in?", |ui| {
                        ui.label(helper_text("Return to the game's login screen before starting a new capture. The login is needed to read inventory."));
                    });
                });
        }
    }
    fn transcript(&mut self, ui: &mut egui::Ui, compact: bool) {
        egui::Panel::top("transcript_header").resizable(false).show_separator_line(false)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin { left: 0, right: 0, top: 0, bottom: 10 }))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.heading("Live output");
                    let (status, color) = self.state();
                    ui.label(field_label(status).color(color));
                    if self.run_number > 0 {
                        let secs = self.elapsed.as_secs();
                        ui.label(helper_text(format!("{}:{:02}", secs / 60, secs % 60)));
                    }
                });
                ui.label(helper_text(self.next_step()));
                if self.worker.is_some() && self.progress.stage != CaptureStage::Starting {
                    ui.horizontal_wrapped(|ui| {
                        for (index, name) in ["Drive Discs", "Agents", "W-Engines"].into_iter().enumerate() {
                            let value = if self.progress.received[index] { self.progress.counts[index].to_string() } else { "waiting".into() };
                            ui.label(field_label(format!("{name}: {value}")).color(if self.progress.received[index] { SUCCESS } else { MUTED }));
                            ui.add_space(8.0);
                        }
                    });
                }
                if let Some(error) = &self.failure {
                    let message = if error.starts_with("No inventory could be exported") {
                        "No inventory was received. Start a new capture before logging into the game."
                    } else { error };
                    ui.add(egui::Label::new(body_text(message).color(ERROR)).wrap());
                }
                if let Some(notice) = &self.notice { ui.add(egui::Label::new(helper_text(notice).color(WARNING)).wrap()); }
                if compact && self.worker.is_none() && let Some(problem) = self.settings.problem(&self.cwd) {
                    ui.label(helper_text(problem).color(ERROR));
                }
                let mut open_error = None;
                if let Some(report) = &self.report {
                    ui.add_space(6.0);
                    ui.label(field_label(format!("{} {}  ·  {} {}  ·  {} {}", report.discs, plural(report.discs, "Drive Disc", "Drive Discs"), report.agents, plural(report.agents, "Agent", "Agents"), report.wengines, plural(report.wengines, "W-Engine", "W-Engines"))).font(semibold_font(14.0)));
                    if report.partial { ui.label(helper_text("Some inventory sections were missing. A new login capture can collect the rest.").color(WARNING)); }
                    if report.cancelled { ui.label(helper_text("Capture stopped. The inventory received so far was saved.").color(WARNING)); }
                    if report.omitted > 0 { ui.label(helper_text(format!("{} {} skipped. See the warnings in the log.", report.omitted, if report.omitted == 1 { "item was" } else { "items were" })).color(WARNING)); }
                    ui.horizontal_wrapped(|ui| {
                        let name = report.out.file_name().unwrap_or_default().to_string_lossy();
                        ui.label(helper_text(format!("Saved: {name}"))).on_hover_text(report.out.display().to_string());
                        if ui.button("Open export folder").clicked() {
                            open_error = crate::platform::open_folder(&report.out).err();
                        }
                    });
                }
                if let Some(error) = open_error { self.notice = Some(error); }
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.add_enabled(!self.lines.is_empty(), egui::Button::new("Copy log")).clicked() {
                        let mut text = String::with_capacity(self.lines.iter().map(|line| line.text.len() + 1).sum());
                        for line in &self.lines { text.push_str(&line.text); text.push('\n'); }
                        ui.ctx().copy_text(text);
                    }
                    if ui.add_enabled(!self.lines.is_empty(), egui::Button::new("Clear view"))
                        .on_hover_text("Clears the displayed lines. Your log file and exports are kept.").clicked() {
                        self.lines.clear(); self.line_width = 0.0; self.width_dirty = false; self.trimmed = 0;
                    }
                    if ui.checkbox(&mut self.follow, "Auto-scroll").changed() && self.follow { self.jump_tail = true; }
                });
                ui.add_space(4.0);
                ui.separator();
            });
        egui::Panel::bottom("transcript_footer").resizable(false)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin { left: 0, right: 0, top: 8, bottom: 0 }))
            .show(ui, |ui| {
                let path = self.log_path.clone().unwrap_or_else(|| self.settings.log.resolved(&self.cwd));
                ui.horizontal(|ui| {
                    if ui.button("Log folder").on_hover_text(path.display().to_string()).clicked()
                        && let Err(error) = crate::platform::open_folder(&path) { self.notice = Some(error); }
                    ui.add(egui::Label::new(helper_text(path.display().to_string())).truncate()).on_hover_text(path.display().to_string());
                });
                if self.trimmed > 0 || self.dropped > 0 {
                    ui.label(helper_text(format!("{} lines shown · {} older lines hidden · {} events skipped in view. Full output is in the log file.", self.lines.len(), self.trimmed, self.dropped)).color(WARNING));
                }
            });
        if self.lines.is_empty() {
            ui.add_space(18.0);
            ui.scope(|ui| {
                ui.set_max_width(560.0);
                ui.label(
                    body_text(if self.worker.is_some() {
                        "Waiting for session output…"
                    } else {
                        "Your capture log will appear here."
                    })
                    .color(MUTED),
                );
                ui.label(helper_text(
                    "Progress and warnings are also saved automatically to the log file.",
                ));
            });
        } else {
            let mut scroll = egui::ScrollArea::both()
                .id_salt("real_transcript")
                .auto_shrink([false, false])
                .min_scrolled_height(0.0)
                .max_height(ui.available_height().max(0.0))
                .stick_to_bottom(self.follow)
                .animated(false);
            if self.jump_tail {
                // Keep the initial offset finite: virtualization chooses rows
                // before the scroll area clamps an out-of-range offset.
                let row_height = ui
                    .text_style_height(&egui::TextStyle::Monospace)
                    .max(LOG_ROW_HEIGHT);
                let content_height = self.lines.len() as f32 * (row_height + 3.0);
                scroll = scroll
                    .vertical_scroll_offset((content_height - ui.available_height()).max(0.0));
                self.jump_tail = false;
            }
            // Width measurement is monospaced; leave a small gutter for font
            // fallback/kerning differences so the final glyph is reachable.
            let width = self.line_width + 24.0;
            let row_height = ui
                .text_style_height(&egui::TextStyle::Monospace)
                .max(LOG_ROW_HEIGHT);
            ui.spacing_mut().item_spacing.y = 3.0;
            scroll.show_rows(ui, row_height, self.lines.len(), |ui, rows| {
                ui.set_min_width(width);
                for row in rows {
                    if let Some(line) = self.lines.get(row) {
                        let (rect, _) = ui.allocate_exact_size(
                            egui::vec2(width.max(ui.available_width()), row_height),
                            egui::Sense::hover(),
                        );
                        // Refresh only visible text through egui's layout cache:
                        // moving across DPI scales or atlas resets stays correct.
                        let galley = ui.painter().layout_no_wrap(
                            line.text.clone(),
                            FontId::monospace(LOG_FONT_SIZE),
                            line.color,
                        );
                        let origin = rect.min
                            + egui::vec2(0.0, ((row_height - galley.size().y) * 0.5).max(0.0));
                        ui.painter().galley(origin, galley, line.color);
                    }
                }
            });
            if self.width_dirty {
                self.line_width = self.lines.iter().map(|line| line.width).fold(0.0, f32::max);
                self.width_dirty = false;
            }
        }
    }
}

fn numeric<Num: egui::emath::Numeric>(ui: &mut egui::Ui, label: &str, value: &mut Num) {
    ui.horizontal(|ui| {
        let label_id = ui.label(field_label(label)).id;
        ui.add(
            egui::DragValue::new(value)
                .range(0.0..=Num::MAX.to_f64())
                .speed(1.0)
                .suffix(" s"),
        )
        .labelled_by(label_id);
    });
}

fn plural<'a>(count: usize, singular: &'a str, multiple: &'a str) -> &'a str {
    if count == 1 { singular } else { multiple }
}

impl eframe::App for Desktop {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll(ctx);
    }
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        #[cfg(feature = "ui-review")]
        review::capture_when_settled(ui.ctx());
        let compact = ui.available_width() < 900.0;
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
                    ui.label(RichText::new(crate::APP_NAME).font(semibold_font(24.0)));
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
                .show(ui, |ui| {
                    self.setup(ui, true);
                });
        } else {
            egui::Panel::left("setup_column")
                .resizable(false)
                .exact_size(310.0)
                .frame(setup_frame)
                .show(ui, |ui| {
                    self.setup(ui, false);
                });
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(TERMINAL).inner_margin(18))
            .show(ui, |ui| {
                self.transcript(ui, compact);
            });
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        // Also covers renderer/application teardown that bypasses a close event.
        // Normal window close never blocks the UI: logic waits for is_finished.
        if let Some(worker) = self.worker.take() {
            worker.stop.store(true, Ordering::Relaxed);
            let _ = worker.thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn diagnostic_recording_rejects_empty_or_folder_destinations() {
        let directory = std::env::temp_dir();
        let mut settings = Settings::new(crate::Args::parse_from(["zzz-fetcher"]));
        settings.record = true;
        settings.recording.set(PathBuf::new());
        assert!(settings.recording_destination(&directory).is_err());
        settings.recording.set(directory.clone());
        assert!(settings.recording_destination(&directory).is_err());
        assert!(settings.run_args(&directory).is_err());
    }

    #[test]
    fn repeated_recordings_keep_existing_files_and_avoid_export_paths() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("zzz-ui-recording-{}-{unique}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let base = directory.join("diagnostic.capture.jsonl");
        let second = directory.join("diagnostic.capture-2.jsonl");
        let reserved = directory.join("diagnostic.capture-3.jsonl");
        std::fs::write(&base, b"previous recording").unwrap();
        std::fs::write(&second, b"another previous recording").unwrap();
        let mut settings = Settings::new(crate::Args::parse_from(["zzz-fetcher"]));
        settings.record = true;
        settings.recording.set(base.clone());
        settings.out.set(reserved.clone());
        settings.log.set(directory.join("capture.log"));
        assert!(settings.problem(&directory).is_none());
        let next = settings.run_args(&directory).unwrap().record.unwrap();
        assert_eq!(next, directory.join("diagnostic.capture-4.jsonl"));
        // The same create_new policy used by the capture still rejects races.
        std::fs::File::create_new(&next).unwrap();
        assert!(std::fs::File::create_new(&next).is_err());
        assert_eq!(
            settings.run_args(&directory).unwrap().record.unwrap(),
            directory.join("diagnostic.capture-5.jsonl")
        );
        assert_eq!(std::fs::read(&base).unwrap(), b"previous recording");
        assert!(!reserved.exists());
        for path in [base, second, next] {
            std::fs::remove_file(path).unwrap();
        }
        std::fs::remove_dir(directory).unwrap();
    }
}
