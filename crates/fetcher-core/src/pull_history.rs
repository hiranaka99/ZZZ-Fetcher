//! The network-free half of the pull history: recognizing the temporary access
//! key the game receives for its Search History page. Nothing here sends it.
//!
//! The key stands for the player's account. It is held in memory only and must
//! never reach a log, an error message or a file.

use crate::account_data::accepted;
use crate::data::{ExtractionError, Fields};
use crate::wire::Message;
pub use live_import_contract::account_data::Pull;
use protocol_pair::ProtocolPair;
use std::fmt;

/// The game's name for the Search History page.
pub const HISTORY_APP: &str = "webview_gacha";

/// A temporary key to the player's own history.
pub struct AccessKey(String);

impl AccessKey {
    /// The key itself, for the request it was made for and nothing else.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for AccessKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessKey(hidden)")
    }
}

/// The key in `msg`, if it is the one for the history page.
pub fn read_key(msg: &Message, pair: &ProtocolPair) -> Result<Option<AccessKey>, ExtractionError> {
    let Some(layout) = pair.account_data().web_key.filter(|l| l.cmd == msg.cmd) else {
        return Ok(None);
    };
    let root = Fields::new(&msg.fields, "web page key");
    let app = root.text(layout.app)?;
    if app != HISTORY_APP {
        tracing::info!("access key for another web page ignored: {app:?}");
        return Ok(None);
    }
    accepted(&root, layout.status_field)?;
    match root.text(layout.key)? {
        "" => Err(root.error("the key is missing")),
        key => Ok(Some(AccessKey(key.to_owned()))),
    }
}

/// Where the pull history of the current login stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// This game version's key message could not be identified.
    Unsupported,
    /// The player has not opened Search History yet.
    Waiting,
    Fetching {
        pulls: usize,
    },
    /// How many pulls the export will have, and how many of them the previous
    /// one didn't.
    Done {
        pulls: usize,
        new: usize,
    },
    /// Opening Search History again retries.
    Failed,
}

impl Status {
    /// Nothing more is expected without the player doing something new.
    pub fn settled(self) -> bool {
        matches!(self, Self::Unsupported | Self::Done { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_hidden_from_debug_output() {
        let key = AccessKey("Secret".into());
        assert_eq!(key.expose(), "Secret");
        assert!(!format!("{key:?}").contains("Secret"));
    }
}
