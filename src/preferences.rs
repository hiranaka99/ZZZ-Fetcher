//! Settings the player keeps across launches, in
//! `%APPDATA%\ZZZ-Fetcher\settings.json`: the switches for Live Import and the
//! pull history, whether a capture starts when the window opens, whether the
//! window closes when the game exits, and update notices. Nothing about the player's account or game is stored.
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Preferences {
    /// Live Import was on when the window last changed it.
    pub live_import: bool,
    /// Start a capture as soon as the window opens.
    pub start_capture_on_launch: bool,
    /// Close the window once Zenless Zone Zero has run and exited.
    pub close_with_game: bool,
    /// Ask HoYoverse for the pull history. Never on unless the player chose it.
    pub pull_history: bool,
    /// Ask GitHub for a newer version when the window opens and daily after.
    pub check_for_updates: bool,
    /// The newer version whose notice the player dismissed.
    pub dismissed_update: Option<String>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            live_import: false,
            start_capture_on_launch: false,
            close_with_game: false,
            pull_history: false,
            check_for_updates: true,
            dismissed_update: None,
        }
    }
}

/// Tests and synthetic previews must never touch player settings or walkthrough
/// markers, even on launchers that replace the supplied APPDATA.
pub fn app_data_folder() -> Option<PathBuf> {
    if cfg!(test)
        || (cfg!(feature = "ui-review") && std::env::var_os("ZZZ_FETCHER_REVIEW_STATE").is_some())
    {
        return None;
    }
    let roaming = std::env::var_os("APPDATA").filter(|value| !value.is_empty())?;
    Some(PathBuf::from(roaming).join(crate::APP_NAME))
}

fn path() -> Option<PathBuf> {
    Some(app_data_folder()?.join("settings.json"))
}

impl Preferences {
    /// Loading happens before the run logger exists. Return any warning to
    /// the desktop, which can show it at launch.
    pub fn load() -> (Self, Option<String>) {
        path()
            .map(|path| Self::load_from(&path))
            .unwrap_or_default()
    }

    fn load_from(path: &Path) -> (Self, Option<String>) {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Default::default(),
            Err(error) => {
                return (
                    Self::default(),
                    Some(format!(
                        "Cannot read saved settings {}: {error}",
                        path.display()
                    )),
                );
            }
        };
        match serde_json::from_slice(&bytes) {
            Ok(settings) => (settings, None),
            Err(error) => (
                Self::default(),
                Some(format!(
                    "Ignoring unreadable saved settings {}: {error}",
                    path.display()
                )),
            ),
        }
    }

    /// Write the preferences so the next launch starts with them.
    pub fn save(&self) -> io::Result<()> {
        let path = path().ok_or_else(|| io::Error::other("APPDATA is not set"))?;
        self.save_to(&path)
    }

    fn save_to(&self, path: &Path) -> io::Result<()> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        crate::persist::save_json(path, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_settings_survive_a_round_trip_and_unknown_keys_are_ignored() {
        let dir = std::env::temp_dir().join(format!("zzz-preferences-{}", std::process::id()));
        let path = dir.join("nested").join("settings.json");
        assert_eq!(
            Preferences::load_from(&path),
            (Preferences::default(), None)
        );

        let saved = Preferences {
            live_import: true,
            start_capture_on_launch: true,
            close_with_game: true,
            pull_history: true,
            check_for_updates: false,
            dismissed_update: Some("2.1.0".into()),
        };
        saved.save_to(&path).unwrap();
        assert_eq!(Preferences::load_from(&path), (saved.clone(), None));

        // Sites saved by versions up to 1.7.0 are no longer a setting.
        std::fs::write(
            &path,
            r#"{"extraOptimizerSites":["https://optimizer.example"],"liveImport":true,"startCaptureOnLaunch":true,"closeWithGame":true,"pullHistory":true,"checkForUpdates":false,"dismissedUpdate":"2.1.0","futureSetting":1}"#,
        )
        .unwrap();
        assert_eq!(Preferences::load_from(&path), (saved.clone(), None));
        saved.save_to(&path).unwrap();
        assert!(
            !std::fs::read_to_string(&path)
                .unwrap()
                .contains("extraOptimizerSites")
        );

        // A file from an older version, without the switches, gets the defaults.
        std::fs::write(&path, "{}").unwrap();
        assert_eq!(
            Preferences::load_from(&path),
            (Preferences::default(), None)
        );

        std::fs::write(&path, b"not json").unwrap();
        let (loaded, warning) = Preferences::load_from(&path);
        assert_eq!(loaded, Preferences::default());
        assert!(warning.is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
