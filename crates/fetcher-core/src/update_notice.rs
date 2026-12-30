//! What the player reads when the game holds items this version does not know:
//! one wording for the window, the console, the log and the Stop message.
use crate::export::UnknownItems;

/// Where players get a newer version; the README links here too.
pub const RELEASES_URL: &str = "https://github.com/hiranaka99/ZZZ-Fetcher/releases/latest";

pub const UPDATE: &str = "Update ZZZ-Fetcher; logging in again won't help.";

/// What helps while no newer version exists. A standard export skips the items
/// it does not know instead of refusing the inventory.
const NO_UPDATE_YET: &str = "If you already have the newest version, wait for the next one. Until then, turn off Live Import and run a standard JSON export, which skips unknown items.";

/// The cause alone, without a final period.
pub fn cause(items: &UnknownItems) -> String {
    format!("This version of ZZZ-Fetcher doesn't know {items} yet")
}

/// The whole advice, for the window, which shows a link beside it.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn guidance(items: &UnknownItems) -> String {
    format!("{}. {UPDATE} {NO_UPDATE_YET}", cause(items))
}

/// The warning in the console and the log when the items arrive.
pub fn warning(items: &UnknownItems) -> String {
    format!(
        "Live Import needs an app update: {}. {}",
        cause(items),
        advice()
    )
}

/// Why no backup was saved for a login with these items.
pub fn no_backup(items: &UnknownItems) -> String {
    format!(
        "{}, so no Live Import backup was saved and the output file was left untouched. {}",
        cause(items),
        advice()
    )
}

/// The advice where only text can be shown.
fn advice() -> String {
    format!("{UPDATE} Get the latest version ({RELEASES_URL}). {NO_UPDATE_YET}")
}
