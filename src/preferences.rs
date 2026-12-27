//! Settings the player keeps across launches, in
//! `%APPDATA%\ZZZ-Fetcher\settings.json`: Live Import's switch and extra
//! Zenless Optimizer sites, whether a capture starts when the window opens,
//! and whether it closes when the game exits. Nothing about the player's account or game is stored.
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Preferences {
    /// Origins allowed to use Live Import besides the built-in sites.
    pub extra_optimizer_sites: Vec<String>,
    /// Live Import was on when the window last changed it.
    pub live_import: bool,
    /// Start a capture as soon as the window opens.
    pub start_capture_on_launch: bool,
    /// Close the window once Zenless Zone Zero has run and exited.
    pub close_with_game: bool,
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
    /// the desktop or console that can show it at launch.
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
        let mut preferences: Self = match serde_json::from_slice(&bytes) {
            Ok(settings) => settings,
            Err(error) => {
                return (
                    Self::default(),
                    Some(format!(
                        "Ignoring unreadable saved settings {}: {error}",
                        path.display()
                    )),
                );
            }
        };
        // A hand-edited file must not widen what the handshake accepts.
        let mut sites = Vec::new();
        let mut warning = None;
        for site in preferences.extra_optimizer_sites {
            if live_import_contract::is_serialized_origin(&site) {
                if !sites.contains(&site) {
                    sites.push(site);
                }
            } else {
                warning =
                    Some("Ignoring invalid Zenless Optimizer sites in saved settings.".into());
            }
        }
        preferences.extra_optimizer_sites = sites;
        (preferences, warning)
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

/// Distinct origins in first-seen order, with launch flags first.
pub fn merge_origins(first: &[String], more: &[String]) -> Vec<String> {
    let mut merged = Vec::new();
    for origin in first.iter().chain(more) {
        if !merged.contains(origin) {
            merged.push(origin.clone());
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_sites_survive_a_round_trip_and_bad_entries_are_dropped() {
        let dir = std::env::temp_dir().join(format!("zzz-preferences-{}", std::process::id()));
        let path = dir.join("nested").join("settings.json");
        assert_eq!(
            Preferences::load_from(&path),
            (Preferences::default(), None)
        );

        let saved = Preferences {
            extra_optimizer_sites: vec!["https://optimizer.example".into()],
            live_import: true,
            start_capture_on_launch: true,
            close_with_game: true,
        };
        saved.save_to(&path).unwrap();
        assert_eq!(Preferences::load_from(&path), (saved.clone(), None));

        std::fs::write(
            &path,
            r#"{"extraOptimizerSites":["https://optimizer.example","https://optimizer.example","https://Bad.example/","*"],"liveImport":true,"startCaptureOnLaunch":true,"closeWithGame":true,"futureSetting":1}"#,
        )
        .unwrap();
        let (loaded, warning) = Preferences::load_from(&path);
        assert_eq!(loaded, saved);
        assert!(warning.is_some());

        // A file from an older version, without the switches, keeps them off.
        std::fs::write(&path, r#"{"extraOptimizerSites":[]}"#).unwrap();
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

    #[test]
    fn merge_keeps_order_without_duplicates() {
        let a = vec![
            "https://a.example".to_owned(),
            "https://a.example".to_owned(),
            "https://b.example".to_owned(),
        ];
        let b = vec![
            "https://b.example".to_owned(),
            "https://c.example".to_owned(),
        ];
        assert_eq!(
            merge_origins(&a, &b),
            [
                "https://a.example",
                "https://b.example",
                "https://c.example"
            ]
        );
    }
}
