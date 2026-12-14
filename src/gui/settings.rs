//! The capture form: what the user typed, and whether a run can start from it.
use super::theme::{TEXT, action, helper_text, label_row};
use crate::preferences::Preferences;
use crate::run::Options;
use eframe::egui;
use std::io;
use std::path::{Path, PathBuf};

pub fn absolute_from(base: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    }
}

/// Which kind of file a path field chooses; decides the dialog's file filter.
#[derive(Clone, Copy)]
pub enum Picker {
    Export,
    Recording,
    Log,
}

impl Picker {
    fn filter(self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::Export => ("Optimizer export", &["json"]),
            Self::Recording => ("Datagram recording", &["jsonl"]),
            Self::Log => ("Log file", &["log", "txt"]),
        }
    }
}

// The display string is not the source of truth until the user edits it. Native
// dialogs can return valid Windows paths that are not representable as UTF-8.
pub struct PathField {
    path: PathBuf,
    text: String,
}

impl PathField {
    pub fn new(path: PathBuf) -> Self {
        let text = path.to_string_lossy().into_owned();
        Self { path, text }
    }
    pub fn set(&mut self, path: PathBuf) {
        *self = Self::new(path);
    }
    pub fn resolved(&self, cwd: &Path) -> PathBuf {
        absolute_from(cwd, &self.path)
    }

    /// Edit the filename, with its folder shown underneath. The folder is
    /// changed through Browse.
    pub fn edit_filename(&mut self, ui: &mut egui::Ui, label: &str, kind: Picker, cwd: &Path) {
        let width = ui.available_width();
        let label_id = label_row(ui, label, |_| {});
        self.filename_field(ui, label_id, width, label, kind);
        let width = ui.available_width();
        self.folder_hint(ui, cwd, width);
    }

    /// The same field for a short strip: the folder sits beside the label
    /// instead of taking a line of its own.
    pub fn edit_filename_inline(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        kind: Picker,
        cwd: &Path,
    ) {
        let width = ui.available_width();
        let label_id = label_row(ui, label, |ui| {
            let room = ui.available_width();
            self.folder_hint(ui, cwd, room);
        });
        self.filename_field(ui, label_id, width, label, kind);
    }

    fn filename_field(
        &mut self,
        ui: &mut egui::Ui,
        label_id: egui::Id,
        width: f32,
        title: &str,
        kind: Picker,
    ) {
        let mut name = self
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let browse = with_browse_button(ui, width, |ui, width| {
            let response = ui
                .add_sized(
                    [width, 30.0],
                    egui::TextEdit::singleline(&mut name).desired_width(width),
                )
                .labelled_by(label_id)
                .on_hover_text(&self.text);
            if response.changed() {
                let mut path = std::mem::take(&mut self.path);
                path.set_file_name(&name);
                self.set(path);
            }
        });
        if browse {
            self.browse(title, kind);
        }
    }

    /// The folder the file goes to, cut to `width`. A long path loses its
    /// beginning, not its end: the last folders say where it is.
    fn folder_hint(&self, ui: &mut egui::Ui, cwd: &Path, width: f32) {
        let resolved = self.resolved(cwd);
        let Some(folder) = resolved.parent() else {
            return;
        };
        let full = folder.display().to_string();
        let fits = |text: &str| {
            let galley = egui::WidgetText::from(helper_text(text)).into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Small,
            );
            galley.size().x <= width
        };
        let mut shown = full.clone();
        if !fits(&shown) {
            // The shortest cut that fits; widths grow with length, so bisect.
            let starts: Vec<usize> = full.char_indices().map(|(index, _)| index).collect();
            let (mut low, mut high) = (1, starts.len().saturating_sub(1));
            while low < high {
                let middle = (low + high) / 2;
                if fits(&format!("…{}", &full[starts[middle]..])) {
                    high = middle;
                } else {
                    low = middle + 1;
                }
            }
            shown = format!("…{}", &full[starts[low.min(starts.len() - 1)]..]);
        }
        ui.add(egui::Label::new(helper_text(shown)).truncate())
            .on_hover_text(resolved.display().to_string());
    }

    fn browse(&mut self, title: &str, kind: Picker) {
        let (description, extensions) = kind.filter();
        let mut dialog = rfd::FileDialog::new()
            .set_title(title)
            .add_filter(description, extensions);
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
        if let Some(path) = dialog.save_file() {
            self.set(path);
        }
    }
}

/// Lay out `field` beside a trailing "Browse…" button within `width`.
/// Returns whether the button was clicked.
fn with_browse_button(
    ui: &mut egui::Ui,
    width: f32,
    field: impl FnOnce(&mut egui::Ui, f32),
) -> bool {
    const BROWSE: &str = "Browse…";
    let label = action(BROWSE);
    ui.horizontal(|ui| {
        let button_width = ui
            .painter()
            .layout_no_wrap(BROWSE.into(), super::theme::label_font(14.0), TEXT)
            .size()
            .x
            + ui.spacing().button_padding.x * 2.0;
        field(
            ui,
            (width - button_width - ui.spacing().item_spacing.x).max(40.0),
        );
        ui.button(label).clicked()
    })
    .inner
}

/// Whether a capture can start from the form as it stands.
#[derive(Default)]
pub struct Validation {
    /// The first reason a capture cannot start.
    pub blocking: Option<String>,
    /// That reason is fixed under "More settings", not in the main form.
    pub in_settings: bool,
    /// Why the diagnostic recording cannot be created; shown beside its field.
    pub recording: Option<String>,
}

pub struct Settings {
    /// Region, limits and source name are edited in place. The paths, the
    /// anchor and the recording switch below replace their counterparts here
    /// when a run starts.
    pub options: Options,
    pub out: PathField,
    pub log: PathField,
    pub recording: PathField,
    pub record: bool,
    pub anchor: String,
    /// Extra Live Import origins as typed, separated by commas. Saved for
    /// later launches; `--allow-origin` adds to them for one launch.
    pub allowed_sites: String,
    /// Start a capture as soon as the window opens. Saved for later launches.
    pub start_on_launch: bool,
    /// Close the window once the game has run and exited. Saved for later
    /// launches.
    pub close_with_game: bool,
    /// The preferences last loaded from or written to the saved settings.
    saved: Preferences,
    /// The Live Import switch as last seen, so only a change made in the
    /// window is saved, never one from `--live-import`.
    seen_live_import: bool,
}

/// `options` with everything under "More settings" back at its default.
fn without_advanced(options: &Options) -> Options {
    Options {
        region: options.region.clone(),
        out: options.out.clone(),
        log: options.log.clone(),
        live_import: options.live_import,
        // From `--allow-origin` for this launch; the saved sites are separate.
        allow_origins: options.allow_origins.clone(),
        ..Options::default()
    }
}

/// Parses comma- or space-separated sites into browser origins, without duplicates.
fn parse_sites(text: &str) -> Result<Vec<String>, String> {
    let mut origins: Vec<String> = Vec::new();
    for site in text
        .split([',', ' ', '\t', '\n'])
        .filter(|site| !site.is_empty())
    {
        let origin = live_import_contract::parse_origin(site)
            .map_err(|error| format!("Extra Zenless Optimizer sites: {error}."))?;
        if !origins.contains(&origin) {
            origins.push(origin);
        }
    }
    Ok(origins)
}

impl Settings {
    pub fn new(mut options: Options) -> Self {
        let recording = options.record.take();
        Self {
            allowed_sites: String::new(),
            start_on_launch: false,
            close_with_game: false,
            saved: Preferences::default(),
            seen_live_import: options.live_import,
            out: PathField::new(options.out.clone()),
            log: PathField::new(options.log.clone()),
            record: recording.is_some(),
            recording: PathField::new(
                recording.unwrap_or_else(|| options.out.with_file_name("zzz-capture.jsonl")),
            ),
            anchor: options.anchor.take().unwrap_or_default(),
            options,
        }
    }

    /// Whether anything under "More settings" differs from its default.
    pub fn customized(&self) -> bool {
        self.record || !self.anchor.is_empty() || self.options != without_advanced(&self.options)
    }

    /// Start the form from the saved settings. `--live-import` turns Live
    /// Import on for this launch even when it was saved off.
    #[must_use]
    pub fn with_preferences(mut self, preferences: Preferences) -> Self {
        self.allowed_sites = preferences.extra_optimizer_sites.join(", ");
        self.options.live_import |= preferences.live_import;
        self.seen_live_import = self.options.live_import;
        self.start_on_launch = preferences.start_capture_on_launch;
        self.close_with_game = preferences.close_with_game;
        self.saved = preferences;
        self
    }

    /// The preferences to save, when the form differs from the saved ones.
    /// A sites field that is not a valid list keeps the saved sites. Returning
    /// them marks them saved.
    pub fn preferences_to_save(&mut self) -> Option<Preferences> {
        let mut wanted = self.saved.clone();
        if let Ok(sites) = parse_sites(&self.allowed_sites) {
            wanted.extra_optimizer_sites = sites;
        }
        if self.options.live_import != self.seen_live_import {
            self.seen_live_import = self.options.live_import;
            wanted.live_import = self.options.live_import;
        }
        wanted.start_capture_on_launch = self.start_on_launch;
        wanted.close_with_game = self.close_with_game;
        if wanted == self.saved {
            return None;
        }
        self.saved.clone_from(&wanted);
        Some(wanted)
    }

    pub fn reset_advanced(&mut self) {
        self.options = without_advanced(&self.options);
        self.anchor.clear();
        self.record = false;
    }

    /// The options for a run started now, or the first reason it cannot start.
    pub fn run_options(&self, cwd: &Path) -> Result<Options, String> {
        self.evaluate(cwd).0
    }

    pub fn validate(&self, cwd: &Path) -> Validation {
        let (options, recording) = self.evaluate(cwd);
        Validation {
            // The export file is checked first and is the one destination
            // edited in the main form; every later check lives in settings.
            in_settings: options.is_err()
                && check_destination(&self.out.path, cwd, "Export").is_ok(),
            blocking: options.err(),
            recording,
        }
    }

    /// One pass over the form: the run options or the first problem, and the
    /// recording's own problem if it has one.
    fn evaluate(&self, cwd: &Path) -> (Result<Options, String>, Option<String>) {
        let recording = self
            .record
            .then(|| self.recording_destination(cwd))
            .transpose();
        let options = self.run_options_with(cwd, recording.clone());
        (options, recording.err())
    }

    fn run_options_with(
        &self,
        cwd: &Path,
        recording: Result<Option<PathBuf>, String>,
    ) -> Result<Options, String> {
        let out = self.out.resolved(cwd);
        let log = self.log.resolved(cwd);
        check_destination(&self.out.path, cwd, "Export")?;
        check_destination(&self.log.path, cwd, "Log")?;
        let anchor = self.anchor.trim();
        if !anchor.is_empty() {
            crate::run::parse_anchor(anchor).map_err(|e| format!("Anchor time: {e}"))?;
        }
        if self.options.live_import && self.options.live_port == 0 {
            return Err("Choose a Live Import port between 1 and 65535.".into());
        }
        let allow_origins = crate::preferences::merge_origins(
            &self.options.allow_origins,
            &parse_sites(&self.allowed_sites)?,
        );
        if paths_match(&out, &log) {
            return Err("Export and log must use different files.".into());
        }
        let record = recording?;
        if let Some(recording) = &record {
            check_destination(recording, cwd, "Recording")?;
        }
        Ok(Options {
            record,
            anchor: (!anchor.is_empty()).then(|| anchor.to_owned()),
            out,
            log,
            allow_origins,
            ..self.options.clone()
        })
    }

    /// Where this run's recording goes: the chosen name, or the next free
    /// numbered variant of it, so earlier recordings are never overwritten.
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
}

fn fresh_recording_path(base: &Path, reserved: &[&Path]) -> Result<PathBuf, String> {
    let free = |candidate: &Path| {
        !candidate.exists() && !reserved.iter().any(|path| paths_match(candidate, path))
    };
    if free(base) {
        return Ok(base.to_owned());
    }
    let stem = base.file_stem().ok_or("Choose a recording filename.")?;
    (2..=9999)
        .map(|number| {
            let mut name = stem.to_os_string();
            name.push(format!("-{number}"));
            if let Some(extension) = base.extension() {
                name.push(".");
                name.push(extension);
            }
            base.with_file_name(name)
        })
        .find(|candidate| free(candidate))
        .ok_or_else(|| {
            "Choose another recording name; this name has too many saved recordings.".into()
        })
}

/// A file can be written at `path` (as typed; resolved against `cwd`).
fn check_destination(path: &Path, cwd: &Path, name: &str) -> Result<(), String> {
    if path.as_os_str().is_empty() {
        return Err(format!("{name} needs a filename."));
    }
    let path = absolute_from(cwd, path);
    if path.is_dir() || path.file_name().is_none() {
        return Err(format!("{name} needs a filename, not a folder."));
    }
    if !path.parent().is_some_and(Path::is_dir) {
        return Err(format!(
            "{name} folder does not exist. Choose an existing folder."
        ));
    }
    if path
        .metadata()
        .is_ok_and(|metadata| metadata.permissions().readonly())
    {
        return Err(format!(
            "{name} file is read-only. Choose another filename."
        ));
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_changed_advanced_settings_count_as_customized() {
        let mut settings = Settings::new(Options::default());
        assert!(!settings.customized());
        settings.options.region = Some("Asia".into());
        settings.out.set(PathBuf::from("elsewhere.json"));
        assert!(!settings.customized());
        settings.options.timeout += 1;
        settings.anchor = "1700000000".into();
        settings.record = true;
        assert!(settings.customized());
        settings.reset_advanced();
        assert!(!settings.customized());
        assert_eq!(settings.options.region.as_deref(), Some("Asia"));

        let prefilled = Options {
            record: Some(PathBuf::from("capture.jsonl")),
            ..Options::default()
        };
        assert!(Settings::new(prefilled).customized());
    }

    #[test]
    fn live_import_stays_on_reset_advanced_while_live_port_resets_and_customizes() {
        let mut settings = Settings::new(Options::default());
        settings.options.live_import = true;
        assert!(!settings.customized());

        settings.options.live_port = 24000;
        assert!(settings.customized());

        settings.reset_advanced();
        assert!(!settings.customized());
        assert!(settings.options.live_import);
        assert_eq!(
            settings.options.live_port,
            live_import_contract::DEFAULT_PORT
        );

        let directory = std::env::temp_dir();
        settings.options.live_port = 0;
        let validation = settings.validate(&directory);
        assert!(validation.blocking.is_some());
        assert!(validation.in_settings);
    }

    #[test]
    fn saved_sites_load_save_and_merge_with_launch_flags() {
        let directory = std::env::temp_dir();
        let mut settings = Settings::new(Options {
            allow_origins: vec!["https://flag.example".into()],
            ..Options::default()
        })
        .with_preferences(Preferences {
            extra_optimizer_sites: vec!["https://optimizer.example".into()],
            ..Preferences::default()
        });
        assert_eq!(settings.allowed_sites, "https://optimizer.example");
        assert_eq!(settings.preferences_to_save(), None);
        assert!(!settings.customized());
        assert_eq!(
            settings.run_options(&directory).unwrap().allow_origins,
            ["https://flag.example", "https://optimizer.example"]
        );

        settings.allowed_sites =
            " https://Optimizer.example/, http://192.168.1.20:4300  https://optimizer.example"
                .into();
        assert_eq!(
            settings.run_options(&directory).unwrap().allow_origins,
            [
                "https://flag.example",
                "https://optimizer.example",
                "http://192.168.1.20:4300"
            ]
        );
        assert_eq!(
            settings
                .preferences_to_save()
                .unwrap()
                .extra_optimizer_sites,
            ["https://optimizer.example", "http://192.168.1.20:4300"]
        );
        assert_eq!(settings.preferences_to_save(), None);

        // An invalid list blocks the run and is not saved.
        settings.allowed_sites = "https://optimizer.example/zzz".into();
        assert_eq!(settings.preferences_to_save(), None);
        let validation = settings.validate(&directory);
        assert!(
            validation
                .blocking
                .unwrap()
                .starts_with("Extra Zenless Optimizer sites")
        );
        assert!(validation.in_settings);

        // A saved preference is not an advanced tweak: reset keeps it.
        settings.allowed_sites = "https://optimizer.example".into();
        settings.options.live_port = 24000;
        settings.reset_advanced();
        assert_eq!(settings.allowed_sites, "https://optimizer.example");
        assert!(!settings.customized());

        settings.allowed_sites.clear();
        assert_eq!(
            settings
                .preferences_to_save()
                .unwrap()
                .extra_optimizer_sites,
            Vec::<String>::new()
        );
    }

    #[test]
    fn live_import_and_launch_switches_are_remembered() {
        let saved = Preferences {
            live_import: true,
            start_capture_on_launch: true,
            close_with_game: true,
            ..Preferences::default()
        };
        let mut settings = Settings::new(Options::default()).with_preferences(saved.clone());
        assert!(settings.options.live_import);
        assert!(settings.start_on_launch);
        assert!(settings.close_with_game);
        assert_eq!(settings.preferences_to_save(), None);

        settings.options.live_import = false;
        settings.start_on_launch = false;
        settings.close_with_game = false;
        assert_eq!(settings.preferences_to_save(), Some(Preferences::default()));
        assert_eq!(settings.preferences_to_save(), None);
        // A saved preference is not an advanced tweak.
        assert!(!settings.customized());
    }

    #[test]
    fn live_import_from_the_command_line_is_not_saved_until_changed_in_the_window() {
        let mut settings = Settings::new(Options {
            live_import: true,
            ..Options::default()
        })
        .with_preferences(Preferences::default());
        assert!(settings.options.live_import);
        assert_eq!(settings.preferences_to_save(), None);

        // Saving another preference keeps Live Import saved off.
        settings.allowed_sites = "https://optimizer.example".into();
        assert!(!settings.preferences_to_save().unwrap().live_import);

        settings.options.live_import = false;
        assert_eq!(settings.preferences_to_save(), None);
        settings.options.live_import = true;
        assert!(settings.preferences_to_save().unwrap().live_import);
    }

    #[test]
    fn diagnostic_recording_rejects_empty_or_folder_destinations() {
        let directory = std::env::temp_dir();
        let mut settings = Settings::new(Options::default());
        settings.record = true;
        settings.recording.set(PathBuf::new());
        assert!(settings.recording_destination(&directory).is_err());
        settings.recording.set(directory.clone());
        assert!(settings.recording_destination(&directory).is_err());
        assert!(settings.run_options(&directory).is_err());
        let validation = settings.validate(&directory);
        assert_eq!(validation.blocking, validation.recording);
        assert!(validation.recording.is_some());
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
        let mut settings = Settings::new(Options::default());
        settings.record = true;
        settings.recording.set(base.clone());
        settings.out.set(reserved.clone());
        settings.log.set(directory.join("capture.log"));
        assert!(settings.validate(&directory).blocking.is_none());
        let next = settings.run_options(&directory).unwrap().record.unwrap();
        assert_eq!(next, directory.join("diagnostic.capture-4.jsonl"));
        // The same create_new policy used by the capture still rejects races.
        std::fs::File::create_new(&next).unwrap();
        assert!(std::fs::File::create_new(&next).is_err());
        assert_eq!(
            settings.run_options(&directory).unwrap().record.unwrap(),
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
