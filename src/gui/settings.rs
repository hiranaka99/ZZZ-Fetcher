//! The capture form: what the user typed, and whether a run can start from it.
use super::theme::{TEXT, action, helper_text, label_row};
use crate::destinations;
use crate::preferences::Preferences;
use crate::run::Options;
use eframe::egui;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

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
    folder: PathBuf,
    filename: String,
    native: Option<OsString>,
}

impl PathField {
    pub fn new(path: PathBuf) -> Self {
        let name = path.file_name().unwrap_or_default();
        Self {
            folder: path.parent().unwrap_or(&path).to_owned(),
            filename: name.to_string_lossy().into_owned(),
            native: name.to_str().is_none().then(|| name.to_owned()),
        }
    }
    pub fn set(&mut self, path: PathBuf) {
        *self = Self::new(path);
    }
    fn valid_filename(&self) -> bool {
        !self.filename.is_empty()
            && !self.filename.contains(['/', '\\', ':'])
            && !self.filename.ends_with(['.', ' '])
    }

    pub fn resolved(&self, cwd: &Path) -> PathBuf {
        if !self.valid_filename() {
            return PathBuf::new();
        }
        let mut path = absolute_from(cwd, &self.folder);
        match &self.native {
            Some(native) => path.push(native),
            None => path.push(&self.filename),
        }
        path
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
        let browse = with_browse_button(ui, width, |ui, width| {
            let response = ui
                .add_sized(
                    [width, 30.0],
                    egui::TextEdit::singleline(&mut self.filename).desired_width(width),
                )
                .labelled_by(label_id)
                .on_hover_text(&self.filename);
            if response.changed() {
                self.native = None;
            }
        });
        if browse {
            self.browse(title, kind);
        }
    }

    /// The folder the file goes to, cut to `width`. A long path loses its
    /// beginning, not its end: the last folders say where it is.
    fn folder_hint(&self, ui: &mut egui::Ui, cwd: &Path, width: f32) {
        let folder = absolute_from(cwd, &self.folder);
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
            .on_hover_ui(|ui| {
                ui.label(if self.valid_filename() {
                    self.resolved(cwd).display().to_string()
                } else {
                    full
                });
            });
    }

    fn browse(&mut self, title: &str, kind: Picker) {
        let (description, extensions) = kind.filter();
        let mut dialog = rfd::FileDialog::new()
            .set_title(title)
            .add_filter(description, extensions);
        if !self.folder.as_os_str().is_empty() {
            dialog = dialog.set_directory(&self.folder);
        }
        if self.valid_filename() {
            dialog = dialog.set_file_name(&self.filename);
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
#[derive(Clone, Default)]
pub struct Validation {
    /// The first reason a capture cannot start.
    pub blocking: Option<String>,
    /// That reason is fixed under "More settings", not in the main form.
    pub in_settings: bool,
    /// Why the diagnostic recording cannot be created; shown beside its field.
    pub recording: Option<String>,
}

#[derive(PartialEq, Eq)]
struct Files {
    out: PathBuf,
    log: PathBuf,
    recording: Option<PathBuf>,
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
    /// Until the player switches it off, a launch-only override stays off disk.
    live_from_cli: bool,
    failed_save: Option<Preferences>,
    parsed_sites: (String, Result<Vec<String>, String>),
    file_check: Option<(Instant, Files, Validation)>,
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
            live_from_cli: options.live_import,
            failed_save: None,
            parsed_sites: (String::new(), Ok(Vec::new())),
            file_check: None,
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
        self.live_from_cli &= !preferences.live_import;
        self.start_on_launch = preferences.start_capture_on_launch;
        self.close_with_game = preferences.close_with_game;
        self.saved = preferences;
        self
    }

    fn refresh_sites(&mut self) {
        if self.parsed_sites.0 != self.allowed_sites {
            self.parsed_sites = (self.allowed_sites.clone(), parse_sites(&self.allowed_sites));
        }
    }

    pub fn save_preferences(&mut self) -> io::Result<()> {
        self.save_with(Preferences::save)
    }

    fn save_with(&mut self, write: impl FnOnce(&Preferences) -> io::Result<()>) -> io::Result<()> {
        self.refresh_sites();
        self.live_from_cli &= self.options.live_import;
        let sites = self
            .parsed_sites
            .1
            .as_ref()
            .unwrap_or(&self.saved.extra_optimizer_sites);
        let live_import = self.options.live_import && !self.live_from_cli;
        if *sites == self.saved.extra_optimizer_sites
            && live_import == self.saved.live_import
            && self.start_on_launch == self.saved.start_capture_on_launch
            && self.close_with_game == self.saved.close_with_game
        {
            self.failed_save = None;
            return Ok(());
        }
        let wanted = Preferences {
            extra_optimizer_sites: sites.clone(),
            live_import,
            start_capture_on_launch: self.start_on_launch,
            close_with_game: self.close_with_game,
        };
        // Retry on a preference change or the next Start, not every frame.
        if self.failed_save.as_ref() == Some(&wanted) {
            return Ok(());
        }
        if let Err(error) = write(&wanted) {
            self.failed_save = Some(wanted);
            return Err(error);
        }
        self.saved = wanted;
        self.failed_save = None;
        Ok(())
    }

    pub fn reset_advanced(&mut self) {
        self.options = without_advanced(&self.options);
        self.anchor.clear();
        self.record = false;
    }

    fn files(&self, cwd: &Path) -> Files {
        Files {
            out: self.out.resolved(cwd),
            log: self.log.resolved(cwd),
            recording: self.record.then(|| self.recording.resolved(cwd)),
        }
    }

    fn check_options(&self) -> Result<&[String], String> {
        let anchor = self.anchor.trim();
        if !anchor.is_empty() {
            crate::run::parse_anchor(anchor).map_err(|e| format!("Anchor time: {e}"))?;
        }
        if self.options.live_import && self.options.live_port == 0 {
            return Err("Choose a Live Import port between 1 and 65535.".into());
        }
        self.parsed_sites.1.as_deref().map_err(Clone::clone)
    }

    /// The preview is advisory. Recheck all paths and choose a free recording
    /// filename again at Start, even if the form has not changed.
    pub fn run_options(&mut self, cwd: &Path) -> Result<Options, String> {
        self.failed_save = None;
        self.file_check = None;
        let files = self.files(cwd);
        let (validation, record) = files.check();
        if let Some(problem) = validation.blocking {
            return Err(problem);
        }
        self.refresh_sites();
        let sites = self.check_options()?;
        let anchor = self.anchor.trim();
        Ok(Options {
            record,
            anchor: (!anchor.is_empty()).then(|| anchor.to_owned()),
            out: files.out,
            log: files.log,
            allow_origins: crate::preferences::merge_origins(&self.options.allow_origins, sites),
            ..self.options.clone()
        })
    }

    pub fn validate(&mut self, cwd: &Path) -> Validation {
        let files = self.files(cwd);
        let mut validation = if let Some((checked, previous, result)) = &self.file_check
            && files == *previous
            && checked.elapsed() < Duration::from_secs(1)
        {
            result.clone()
        } else {
            let result = files.check().0;
            self.file_check = Some((Instant::now(), files, result.clone()));
            result
        };
        self.refresh_sites();
        if validation.blocking.is_none()
            && let Err(problem) = self.check_options()
        {
            validation.in_settings = true;
            validation.blocking = Some(problem);
        }
        validation
    }
}

impl Files {
    fn check(&self) -> (Validation, Option<PathBuf>) {
        let out = check_destination(&self.out, "Export");
        let recording = self
            .recording
            .as_ref()
            .map(|path| {
                destinations::validate_recording(path, &self.out, &self.log)?;
                fresh_recording_path(path, &self.out, &self.log)
            })
            .transpose();
        let in_settings = out.is_ok();
        let blocking = out
            .and_then(|_| check_destination(&self.log, "Log"))
            .and_then(|_| destinations::validate(&self.out, &self.log, None))
            .err()
            .or_else(|| recording.as_ref().err().cloned());
        let validation = Validation {
            in_settings: in_settings && blocking.is_some(),
            blocking,
            recording: recording.as_ref().err().cloned(),
        };
        (validation, recording.ok().flatten())
    }
}

fn fresh_recording_path(base: &Path, out: &Path, log: &Path) -> Result<PathBuf, String> {
    if !base.exists() || base.is_dir() {
        check_destination(base, "Recording")?;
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
        .find(|candidate| {
            !candidate.exists() && destinations::validate_recording(candidate, out, log).is_ok()
        })
        .ok_or_else(|| {
            "Choose another recording name; this name has too many saved recordings.".into()
        })
}

fn check_destination(path: &Path, name: &str) -> Result<(), String> {
    if path.as_os_str().is_empty() {
        return Err(format!("{name} needs a filename."));
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn save(settings: &mut Settings) -> Option<Preferences> {
        let mut saved = None;
        settings
            .save_with(|prefs| {
                saved = Some(prefs.clone());
                Ok(())
            })
            .unwrap();
        saved
    }

    #[test]
    fn only_browse_can_change_the_folder() {
        let directory = std::env::temp_dir();
        let mut settings = Settings::new(Options::default());
        settings.out.set(directory.join("a.json"));
        for invalid in [
            "",
            ".",
            "..",
            r"..\x.json",
            "sub/file.json",
            r"C:\other.json",
            "C:x.json",
        ] {
            settings.out.filename = invalid.into();
            let validation = settings.validate(&directory);
            assert!(validation.blocking.is_some());
            assert!(!validation.in_settings);
            assert!(settings.run_options(&directory).is_err());
        }
        settings.out.filename = "b.json".into();
        assert_eq!(
            settings.run_options(&directory).unwrap().out,
            directory.join("b.json")
        );
        let chosen = directory.join("elsewhere").join("chosen.json");
        settings.out.set(chosen.clone());
        assert_eq!(settings.out.resolved(&directory), chosen);
    }

    #[test]
    fn native_filename_survives_until_edited() {
        use std::os::windows::ffi::OsStringExt;
        let directory = std::env::temp_dir();
        let chosen = directory.join(OsString::from_wide(&[0xD800, 65]));
        let field = PathField::new(chosen.clone());
        assert_eq!(field.resolved(&directory), chosen);
    }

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
        assert_eq!(save(&mut settings), None);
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
            save(&mut settings).unwrap().extra_optimizer_sites,
            ["https://optimizer.example", "http://192.168.1.20:4300"]
        );
        assert_eq!(save(&mut settings), None);

        // An invalid list blocks the run and is not saved.
        settings.allowed_sites = "https://optimizer.example/zzz".into();
        assert_eq!(save(&mut settings), None);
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
            save(&mut settings).unwrap().extra_optimizer_sites,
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
        let mut settings = Settings::new(Options::default()).with_preferences(saved);
        assert!(settings.options.live_import);
        assert!(settings.start_on_launch);
        assert!(settings.close_with_game);
        assert_eq!(save(&mut settings), None);

        settings.options.live_import = false;
        settings.start_on_launch = false;
        settings.close_with_game = false;
        assert_eq!(save(&mut settings), Some(Preferences::default()));
        assert_eq!(save(&mut settings), None);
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
        assert_eq!(save(&mut settings), None);

        // Saving another preference keeps Live Import saved off.
        settings.allowed_sites = "https://optimizer.example".into();
        assert!(!save(&mut settings).unwrap().live_import);

        settings.options.live_import = false;
        assert_eq!(save(&mut settings), None);
        settings.options.live_import = true;
        assert!(save(&mut settings).unwrap().live_import);
    }

    #[test]
    fn failed_write_retries_on_start_or_edit_and_keeps_launch_overrides_off_disk() {
        let mut settings = Settings::new(Options {
            live_import: true,
            ..Options::default()
        });
        settings.start_on_launch = true;
        let fail = |_: &Preferences| Err(io::Error::other("disk full"));
        assert!(settings.save_with(fail).is_err());
        assert_eq!(settings.saved, Preferences::default());
        assert_eq!(save(&mut settings), None);
        settings.run_options(&std::env::temp_dir()).unwrap();
        let saved = save(&mut settings).unwrap();
        assert!(saved.start_capture_on_launch);
        assert!(!saved.live_import);

        settings.options.live_import = false;
        assert_eq!(save(&mut settings), None);
        settings.options.live_import = true;
        assert!(settings.save_with(fail).is_err());
        assert_eq!(settings.saved, saved);
        settings.close_with_game = true;
        let retried = save(&mut settings).unwrap();
        assert!(retried.close_with_game && retried.live_import);
    }

    #[test]
    fn diagnostic_recording_rejects_empty_or_folder_destinations() {
        let directory = std::env::temp_dir();
        let mut settings = Settings::new(Options::default());
        settings.record = true;
        settings.recording.set(PathBuf::new());
        assert!(settings.run_options(&directory).is_err());
        settings.recording.set(directory.clone());
        assert!(settings.run_options(&directory).is_err());
        let validation = settings.validate(&directory);
        assert_eq!(validation.blocking, validation.recording);
        assert!(validation.recording.is_some());
    }

    #[test]
    fn recording_problems_are_shown_beside_the_field() {
        let directory = std::env::temp_dir();
        let mut settings = Settings::new(Options::default());
        settings.record = true;
        for path in [
            settings.out.resolved(&directory),
            settings.log.resolved(&directory),
            directory.join("zzz-missing-folder/capture.jsonl"),
        ] {
            settings.recording.set(path);
            let validation = settings.validate(&directory);
            assert!(validation.recording.is_some());
            assert_eq!(validation.blocking, validation.recording);
            assert!(validation.in_settings);
        }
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
        // Another process takes the suggested path before the next Start.
        std::fs::File::create_new(&next).unwrap();
        assert_eq!(
            settings.run_options(&directory).unwrap().record.unwrap(),
            directory.join("diagnostic.capture-5.jsonl")
        );
        assert_eq!(std::fs::read(&base).unwrap(), b"previous recording");
        assert!(!reserved.exists());
        assert!(settings.validate(&directory).blocking.is_none());
        std::fs::write(&reserved, "previous export").unwrap();
        let original = reserved.metadata().unwrap().permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        std::fs::set_permissions(&reserved, readonly).unwrap();
        let error = settings.run_options(&directory).unwrap_err();
        std::fs::set_permissions(&reserved, original).unwrap();
        assert!(error.contains("read-only"));
        std::fs::remove_file(reserved).unwrap();
        for path in [base, second, next] {
            std::fs::remove_file(path).unwrap();
        }
        std::fs::remove_dir(directory).unwrap();
    }
}
