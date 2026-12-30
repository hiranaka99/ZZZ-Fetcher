//! Decodes Zenless Zone Zero game traffic into a validated inventory.
//!
//! Datagrams go into a [`pipeline::Pipeline`] and events come out. This crate
//! never captures traffic, opens a connection or writes a file, so Fetcher and
//! Zenless Companion's Windows service can share it with different privileges.

pub mod account_data;
pub mod assets;
pub mod crypto;
pub mod data;
pub mod export;
pub mod frame;
pub mod inventory;
pub mod kcp;
pub mod live;
pub mod pipeline;
pub mod proto;
pub mod pull_history;
#[cfg(any(test, feature = "testutil"))]
pub mod testutil;
pub mod update_notice;
pub mod wire;

use fetcher_export::saved_pulls;

/// The name of the events that say what the player changed in the game during
/// Live Import. The desktop shows them as they are.
pub const INVENTORY_CHANGE: &str = "inventory_change";
