//! Remembers that the walkthrough has been read, so it opens by itself once.
//! The marker is an empty file; nothing about the user or the game is stored.
use std::path::PathBuf;

fn marker() -> Option<PathBuf> {
    let roaming = std::env::var_os("APPDATA").filter(|value| !value.is_empty())?;
    Some(
        PathBuf::from(roaming)
            .join(crate::APP_NAME)
            .join("walkthrough-read"),
    )
}

/// Whether the walkthrough was dismissed on an earlier launch.
pub fn read() -> bool {
    marker().is_some_and(|path| path.exists())
}

/// Record the dismissal. If the marker cannot be written the walkthrough
/// simply opens again next time, so the failure is not reported.
pub fn remember() {
    if let Some(path) = marker() {
        if let Some(folder) = path.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        let _ = std::fs::write(path, b"");
    }
}
