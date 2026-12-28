//! The `accountData` block, shared by the saved file and Live Import.
//!
//! Unlike the rest of the contract, readers ignore fields they don't know, so
//! later versions can add parts without negotiating them.

use serde::{Deserialize, Serialize};

/// Raised when a field of the block changes meaning or goes away.
pub const ACCOUNT_DATA_VERSION: u8 = 1;

/// In the build metadata of `hello.serverVersion` when the server answers
/// `account_data_request`. Older clients accept any version text, and older
/// servers close the connection on a request they don't know.
pub const ACCOUNT_DATA_FEATURE: &str = "account-data";

/// A part that is left out never arrived, or is unchanged since the last
/// message, so an empty list always means the account has none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountData {
    pub version: u8,
    pub game_version: String,
    /// When the game last sent any of this, in Unix seconds like every time here.
    pub updated_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inter_knot_level: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<Item>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bangboo: Option<Vec<Bangboo>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channels: Option<Vec<Channel>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agents: Option<Vec<AgentObtained>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_history: Option<PullHistory>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub id: u32,
    pub count: u32,
    /// When an item that refills over time, such as Battery Charge, last did.
    #[serde(rename = "recoveredAt", skip_serializing_if = "Option::is_none")]
    pub recovered_at: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bangboo {
    pub id: u32,
    pub level: u32,
    /// 0-based, like the promotion of Agents in the same file.
    pub promotion: u32,
    /// 1 for the first copy, up to 5.
    pub rank: u32,
    pub skills: Vec<BangbooSkill>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub obtained_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BangbooSkill {
    /// The game's own skill type.
    #[serde(rename = "type")]
    pub kind: u32,
    pub level: u32,
}

/// One signal channel (banner) that is open for this account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Channel {
    pub id: u32,
    /// 1 Stable, 2 Exclusive (Agents), 3 W-Engine, 5 Bangboo.
    #[serde(rename = "type")]
    pub kind: u32,
    /// Identifies this run of the channel.
    pub schedule_id: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub starts_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ends_at: Option<i64>,
    pub cost: Vec<Cost>,
    pub featured_s: Vec<u32>,
    pub featured_a: Vec<u32>,
    /// Pulls left until an S-Rank or an A-Rank is guaranteed.
    pub pulls_until_s: u32,
    pub pulls_until_a: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_bangboo: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cost {
    pub item_id: u32,
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentObtained {
    pub id: u32,
    pub obtained_at: i64,
}

/// The pulls HoYoverse lists and those kept from earlier exports, newest first
/// within each channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullHistory {
    /// The channel types read without a gap. A type left out could not be read,
    /// which is not the same as having no pulls.
    #[serde(default)]
    pub channels: Vec<ReadChannel>,
    pub pulls: Vec<Pull>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadChannel {
    #[serde(rename = "type")]
    pub kind: u32,
    /// Pulls after this are not in the file.
    pub read_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pull {
    /// Too long for a JSON number. Later pulls have higher IDs.
    pub id: String,
    pub channel_type: u32,
    pub item_id: u32,
    /// 2 for B-Rank, 3 for A-Rank, 4 for S-Rank.
    pub rank: u32,
    pub time: i64,
}

impl Pull {
    #[must_use]
    pub fn id_number(&self) -> Option<u64> {
        self.id.parse().ok()
    }
}
