//! Shared Live Import v1 WebSocket contract for ZZZ-Fetcher and Zenless Optimizer.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeSet, HashSet};
use thiserror::Error;

pub const PROTOCOL_VERSION: u32 = 1;
pub const DEFAULT_PORT: u16 = 23314;
pub const ENDPOINT_PATH: &str = "/ws";
pub const DEFAULT_ENDPOINT_URL: &str = "ws://127.0.0.1:23314/ws";
pub const ALLOWED_ORIGINS: [&str; 3] = [
    "https://hiranaka99.github.io",
    "http://localhost:4200",
    "http://localhost:4300",
];

pub const CLOSE_NORMAL: u16 = 1000;
pub const CLOSE_GOING_AWAY: u16 = 1001;
pub const CLOSE_UNSUPPORTED_DATA: u16 = 1003;
pub const CLOSE_INCOMPATIBLE_VERSION: u16 = 4000;
pub const CLOSE_INVALID_MESSAGE: u16 = 4001;

/// Returns `true` only if `origin` exactly matches one of [`ALLOWED_ORIGINS`].
#[must_use]
pub fn is_allowed_origin(origin: &str) -> bool {
    ALLOWED_ORIGINS.contains(&origin)
}

/// Normalizes a browser origin that the player allows in addition to
/// [`ALLOWED_ORIGINS`], such as a self-hosted Zenless Optimizer.
///
/// Accepts `http://` or `https://`, an ASCII host name and an optional port,
/// with surrounding whitespace and one trailing `/` tolerated. Returns the
/// origin exactly as browsers send it in the `Origin` header: lowercase, with
/// no trailing slash and no default port. Paths, queries, credentials and
/// wildcards are rejected.
pub fn parse_origin(input: &str) -> Result<String, String> {
    let trimmed = input.trim();
    let lower = trimmed
        .strip_suffix('/')
        .unwrap_or(trimmed)
        .to_ascii_lowercase();
    let (scheme, rest, default_port) = if let Some(rest) = lower.strip_prefix("https://") {
        ("https", rest, 443)
    } else if let Some(rest) = lower.strip_prefix("http://") {
        ("http", rest, 80)
    } else {
        return Err(format!("{trimmed:?} must start with http:// or https://"));
    };
    let (host, port) = match rest.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (rest, None),
    };
    let valid_host = host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
    if !valid_host {
        return Err(format!(
            "{trimmed:?} needs just a site address such as https://optimizer.example, without a path"
        ));
    }
    let port = match port {
        None => None,
        Some(digits) => {
            let port = (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
                .then(|| digits.parse::<u16>().ok())
                .flatten()
                .filter(|port| *port != 0)
                .ok_or_else(|| format!("{trimmed:?} has an invalid port"))?;
            (port != default_port).then_some(port)
        }
    };
    Ok(match port {
        Some(port) => format!("{scheme}://{host}:{port}"),
        None => format!("{scheme}://{host}"),
    })
}

/// Returns `true` if `origin` is already in the exact form [`parse_origin`] produces.
#[must_use]
pub fn is_serialized_origin(origin: &str) -> bool {
    parse_origin(origin).is_ok_and(|parsed| parsed == origin)
}

/// The built-in origins followed by `extra`, for player-facing text.
#[must_use]
pub fn describe_origins(extra: &[String]) -> String {
    let all: Vec<&str> = ALLOWED_ORIGINS
        .iter()
        .copied()
        .chain(
            extra
                .iter()
                .map(String::as_str)
                .filter(|s| !is_allowed_origin(s)),
        )
        .collect();
    match all.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
        _ => all.join(""),
    }
}

/// Wire contract error mapped to WebSocket close codes (`4000` or `4001`).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ContractError {
    #[error("incompatible protocol version: {0}")]
    IncompatibleVersion(String),
    #[error("invalid message: {0}")]
    InvalidMessage(String),
}

impl ContractError {
    /// Returns the WebSocket close code corresponding to this contract violation.
    #[must_use]
    pub fn close_code(&self) -> u16 {
        match self {
            Self::IncompatibleVersion(_) => CLOSE_INCOMPATIBLE_VERSION,
            Self::InvalidMessage(_) => CLOSE_INVALID_MESSAGE,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    Hello(HelloMessage),
    Lease(LeaseMessage),
    Status(StatusMessage),
    Snapshot(SnapshotMessage),
    Delta(DeltaMessage),
    Error(ErrorMessage),
    Pong(PongMessage),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    ResyncRequest(ResyncRequestMessage),
    ReleaseLease(ReleaseLeaseMessage),
    Ping(PingMessage),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HelloMessage {
    pub protocol_version: u32,
    pub run_id: String,
    pub client_id: String,
    pub server_name: String,
    pub server_version: String,
    pub game_version: String,
    pub optimizer_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AccountIdentity {
    Verified(VerifiedAccount),
    Unverifiable(UnverifiableAccount),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VerifiedAccount {
    pub id: String,
    pub region: String,
    pub uid: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnverifiableReason {
    MissingAccountUid,
    FallbackLoginCommand,
    ProtocolMismatch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UnverifiableAccount {
    pub reason: UnverifiableReason,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    WaitingForLogin,
    CapturingInitialInventory,
    Ready,
    UnverifiableAccount,
    OutOfDate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutOfDateReason {
    PacketLoss,
    IncompleteInitialInventory,
    DecodeError,
    CaptureInterrupted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StatusMessage {
    pub protocol_version: u32,
    pub run_id: String,
    pub capture_session: u64,
    pub state: SessionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<OutOfDateReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires_new_login: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResyncReason {
    SequenceGap,
    StateMismatch,
    Manual,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResyncRequestMessage {
    pub protocol_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_session: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_applied_seq: Option<u64>,
    pub reason: ResyncReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeaseRole {
    Active,
    Standby,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LeaseMessage {
    pub protocol_version: u32,
    pub run_id: String,
    pub role: LeaseRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_client_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    IncompatibleVersion,
    InvalidMessage,
    NotActiveTab,
    ResyncUnavailable,
    InternalError,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ErrorMessage {
    pub protocol_version: u32,
    pub code: ErrorCode,
    pub message: String,
    pub fatal: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_code: Option<u16>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Stat {
    #[serde(rename = "hp")]
    Hp,
    #[serde(rename = "hp_")]
    HpPercent,
    #[serde(rename = "atk")]
    Atk,
    #[serde(rename = "atk_")]
    AtkPercent,
    #[serde(rename = "def")]
    Def,
    #[serde(rename = "def_")]
    DefPercent,
    #[serde(rename = "crit_")]
    Crit,
    #[serde(rename = "crit_dmg_")]
    CritDamage,
    #[serde(rename = "pen")]
    Pen,
    #[serde(rename = "pen_")]
    PenPercent,
    #[serde(rename = "anomProf")]
    AnomalyProficiency,
    #[serde(rename = "anomMas_")]
    AnomalyMastery,
    #[serde(rename = "impact_")]
    Impact,
    #[serde(rename = "enerRegen_")]
    EnergyRegen,
    #[serde(rename = "physical_dmg_")]
    Physical,
    #[serde(rename = "fire_dmg_")]
    Fire,
    #[serde(rename = "ice_dmg_")]
    Ice,
    #[serde(rename = "electric_dmg_")]
    Electric,
    #[serde(rename = "ether_dmg_")]
    Ether,
    #[serde(rename = "wind_dmg_")]
    Wind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Rarity {
    B,
    A,
    S,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Slot {
    #[serde(rename = "1")]
    One,
    #[serde(rename = "2")]
    Two,
    #[serde(rename = "3")]
    Three,
    #[serde(rename = "4")]
    Four,
    #[serde(rename = "5")]
    Five,
    #[serde(rename = "6")]
    Six,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Specialty {
    Attack,
    Stun,
    Anomaly,
    Support,
    Defense,
    Rupture,
    Armorer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveSubstat {
    pub key: Stat,
    pub upgrades: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveDisc {
    pub id: String,
    pub set_key: String,
    pub slot_key: Slot,
    pub level: u8,
    pub rarity: Rarity,
    pub main_stat_key: Stat,
    pub location: String,
    pub substats: Vec<LiveSubstat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trash: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveWengine {
    pub id: String,
    pub key: String,
    pub level: u8,
    pub modification: u8,
    pub phase: u8,
    pub location: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveAgent {
    pub id: String,
    pub key: String,
    pub specialty: Specialty,
    pub level: u8,
    pub promotion: u8,
    pub mindscape: u8,
    pub core: u8,
    pub basic: u8,
    pub special: u8,
    pub dodge: u8,
    pub chain: u8,
    pub assist: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub potential: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SnapshotMessage {
    pub protocol_version: u32,
    pub run_id: String,
    pub capture_session: u64,
    pub seq: u64,
    pub account: AccountIdentity,
    pub discs: Vec<LiveDisc>,
    pub wengines: Vec<LiveWengine>,
    pub agents: Vec<LiveAgent>,
}

impl Stat {
    #[must_use]
    pub fn is_substat(self) -> bool {
        matches!(
            self,
            Self::Hp
                | Self::HpPercent
                | Self::Atk
                | Self::AtkPercent
                | Self::Def
                | Self::DefPercent
                | Self::Crit
                | Self::CritDamage
                | Self::Pen
                | Self::AnomalyProficiency
        )
    }
}

impl Rarity {
    #[must_use]
    pub const fn max_level(self) -> u8 {
        match self {
            Self::B => 9,
            Self::A => 12,
            Self::S => 15,
        }
    }

    #[must_use]
    pub const fn initial_rolls(self) -> u8 {
        match self {
            Self::B => 1,
            Self::A => 2,
            Self::S => 3,
        }
    }
}

impl Slot {
    #[must_use]
    pub const fn allows_main_stat(self, stat: Stat) -> bool {
        use Stat::*;
        match self {
            Self::One => matches!(stat, Hp),
            Self::Two => matches!(stat, Atk),
            Self::Three => matches!(stat, Def),
            Self::Four => matches!(
                stat,
                HpPercent | AtkPercent | DefPercent | Crit | CritDamage | AnomalyProficiency
            ),
            Self::Five => matches!(
                stat,
                HpPercent
                    | AtkPercent
                    | DefPercent
                    | PenPercent
                    | Physical
                    | Fire
                    | Ice
                    | Electric
                    | Ether
                    | Wind
            ),
            Self::Six => matches!(
                stat,
                HpPercent | AtkPercent | DefPercent | AnomalyMastery | Impact | EnergyRegen
            ),
        }
    }
}

pub const MAX_LEVEL: u8 = 60;

#[must_use]
pub fn core_cap_by_level(level: u8) -> u8 {
    [15, 25, 35, 45, 55, 60]
        .into_iter()
        .map(|threshold| u8::from(level >= threshold))
        .sum()
}

#[must_use]
pub fn skill_cap_by_level(level: u8) -> u8 {
    if level >= MAX_LEVEL {
        12
    } else {
        core_cap_by_level(level) * 2 + 1
    }
}

fn require_trimmed_non_empty(field: &str, value: &str) -> Result<(), ContractError> {
    if value.is_empty() || value.trim() != value {
        return Err(ContractError::InvalidMessage(format!(
            "{field} must be non-empty without surrounding whitespace"
        )));
    }
    Ok(())
}

fn validate_location(location: &str) -> Result<(), ContractError> {
    if !location.is_empty() && location.trim() != location {
        return Err(ContractError::InvalidMessage(
            "location must be empty or a trimmed agent key".into(),
        ));
    }
    Ok(())
}

fn parse_prefixed_uid(id: &str, prefix: &str) -> Result<u64, ContractError> {
    let Some(raw_uid) = id.strip_prefix(prefix) else {
        return Err(ContractError::InvalidMessage(format!(
            "id {id:?} must start with {prefix:?}"
        )));
    };
    if raw_uid.is_empty()
        || raw_uid.starts_with('0')
        || !raw_uid.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(ContractError::InvalidMessage(format!(
            "id {id:?} must end with a positive base-10 UID without leading zeros"
        )));
    }
    raw_uid
        .parse::<u64>()
        .map_err(|_| ContractError::InvalidMessage(format!("id {id:?} UID exceeds u64")))
}

fn validate_level_and_milestone(
    milestone_name: &str,
    level: u8,
    milestone: u8,
) -> Result<(), ContractError> {
    if !(1..=MAX_LEVEL).contains(&level) {
        return Err(ContractError::InvalidMessage(format!(
            "level {level} outside 1..={MAX_LEVEL}"
        )));
    }
    if milestone > 5 {
        return Err(ContractError::InvalidMessage(format!(
            "{milestone_name} {milestone} outside 0..=5"
        )));
    }
    let min_level = milestone * 10;
    let max_level = min_level + 10;
    if level < min_level || level > max_level {
        return Err(ContractError::InvalidMessage(format!(
            "level {level} and {milestone_name} {milestone} disagree"
        )));
    }
    Ok(())
}

/// Validates a [`LiveDisc`] against the pinned Zenless Optimizer contract rules.
pub fn validate_disc(disc: &LiveDisc) -> Result<(), ContractError> {
    parse_prefixed_uid(&disc.id, "disc:")?;
    require_trimmed_non_empty("disc.setKey", &disc.set_key)?;
    validate_location(&disc.location)?;

    let max_level = disc.rarity.max_level();
    if disc.level > max_level {
        return Err(ContractError::InvalidMessage(format!(
            "disc {} level {} exceeds max {} for {:?}",
            disc.id, disc.level, max_level, disc.rarity
        )));
    }
    if !disc.slot_key.allows_main_stat(disc.main_stat_key) {
        return Err(ContractError::InvalidMessage(format!(
            "disc {} mainStatKey {:?} is invalid for slot {:?}",
            disc.id, disc.main_stat_key, disc.slot_key
        )));
    }

    let max_sub_upgrades = max_level / 3 + 1;
    let mut seen_keys = BTreeSet::new();
    let mut total_rolls: u16 = 0;
    for sub in &disc.substats {
        if !sub.key.is_substat() {
            return Err(ContractError::InvalidMessage(format!(
                "disc {} invalid substat key {:?}",
                disc.id, sub.key
            )));
        }
        if sub.key == disc.main_stat_key {
            return Err(ContractError::InvalidMessage(format!(
                "disc {} substat {:?} duplicates mainStatKey",
                disc.id, sub.key
            )));
        }
        if !seen_keys.insert(sub.key) {
            return Err(ContractError::InvalidMessage(format!(
                "disc {} duplicate substat {:?}",
                disc.id, sub.key
            )));
        }
        if !(1..=max_sub_upgrades).contains(&sub.upgrades) {
            return Err(ContractError::InvalidMessage(format!(
                "disc {} substat {:?} upgrades {} outside 1..={max_sub_upgrades}",
                disc.id, sub.key, sub.upgrades
            )));
        }
        total_rolls += u16::from(sub.upgrades);
    }

    let low = u16::from(disc.rarity.initial_rolls() + disc.level / 3);
    let high = low + 1;
    let min_subs = usize::from(low.min(4));
    if !(low..=high).contains(&total_rolls)
        || disc.substats.len() > 4
        || disc.substats.len() < min_subs
    {
        return Err(ContractError::InvalidMessage(format!(
            "disc {} substats do not match level/rarity: {} rolls across {} substats (expected {low}..={high} rolls, {min_subs}..=4 substats)",
            disc.id,
            total_rolls,
            disc.substats.len()
        )));
    }
    if disc.substats.len() < 4 && disc.substats.iter().any(|s| s.upgrades > 1) {
        return Err(ContractError::InvalidMessage(format!(
            "disc {} has substat with >1 upgrades before all four substats unlocked",
            disc.id
        )));
    }
    Ok(())
}

/// Validates a [`LiveWengine`] against the pinned Zenless Optimizer contract rules.
pub fn validate_wengine(wengine: &LiveWengine) -> Result<(), ContractError> {
    parse_prefixed_uid(&wengine.id, "wengine:")?;
    require_trimmed_non_empty("wengine.key", &wengine.key)?;
    validate_level_and_milestone("modification", wengine.level, wengine.modification)?;
    if !(1..=5).contains(&wengine.phase) {
        return Err(ContractError::InvalidMessage(format!(
            "wengine {} phase {} outside 1..=5",
            wengine.id, wengine.phase
        )));
    }
    validate_location(&wengine.location)?;
    Ok(())
}

/// Validates a [`LiveAgent`] against the pinned Zenless Optimizer contract rules.
pub fn validate_agent(agent: &LiveAgent) -> Result<(), ContractError> {
    require_trimmed_non_empty("agent.id", &agent.id)?;
    require_trimmed_non_empty("agent.key", &agent.key)?;
    if agent.id != agent.key {
        return Err(ContractError::InvalidMessage(format!(
            "agent id {:?} must equal key {:?}",
            agent.id, agent.key
        )));
    }
    validate_level_and_milestone("promotion", agent.level, agent.promotion)?;
    if agent.mindscape > 6 {
        return Err(ContractError::InvalidMessage(format!(
            "agent {} mindscape {} outside 0..=6",
            agent.key, agent.mindscape
        )));
    }
    let core_max = core_cap_by_level(agent.level);
    if agent.core > core_max {
        return Err(ContractError::InvalidMessage(format!(
            "agent {} core {} exceeds cap {core_max} at level {}",
            agent.key, agent.core, agent.level
        )));
    }
    let skill_max = skill_cap_by_level(agent.level);
    for (name, val) in [
        ("basic", agent.basic),
        ("special", agent.special),
        ("dodge", agent.dodge),
        ("chain", agent.chain),
        ("assist", agent.assist),
    ] {
        if !(1..=skill_max).contains(&val) {
            return Err(ContractError::InvalidMessage(format!(
                "agent {} skill {name} {val} outside 1..={skill_max} at level {}",
                agent.key, agent.level
            )));
        }
    }
    if let Some(potential) = agent.potential
        && potential > 6
    {
        return Err(ContractError::InvalidMessage(format!(
            "agent {} potential {potential} outside 0..=6",
            agent.key
        )));
    }
    Ok(())
}

fn validate_verified_envelope_account(account: &AccountIdentity) -> Result<(), ContractError> {
    match account {
        AccountIdentity::Verified(verified) => validate_verified_account(verified),
        AccountIdentity::Unverifiable(_) => Err(ContractError::InvalidMessage(
            "snapshot and delta require a verified account".into(),
        )),
    }
}

fn validate_section_delta<'a, T>(
    section_name: &str,
    delta: &'a SectionDelta<T>,
    item_id: impl Fn(&'a T) -> &'a str,
    validate_item: impl Fn(&T) -> Result<(), ContractError>,
    validate_remove_id: impl Fn(&str) -> Result<(), ContractError>,
) -> Result<(), ContractError> {
    let mut upserted_ids = HashSet::with_capacity(delta.upsert.len());
    for item in &delta.upsert {
        validate_item(item)?;
        let id = item_id(item);
        if !upserted_ids.insert(id) {
            return Err(ContractError::InvalidMessage(format!(
                "duplicate upserted {section_name} id {id:?} in delta"
            )));
        }
    }

    let mut removed_ids = HashSet::with_capacity(delta.remove.len());
    for id in &delta.remove {
        validate_remove_id(id)?;
        if !removed_ids.insert(id.as_str()) {
            return Err(ContractError::InvalidMessage(format!(
                "duplicate removed {section_name} id {id:?} in delta"
            )));
        }
        if upserted_ids.contains(id.as_str()) {
            return Err(ContractError::InvalidMessage(format!(
                "{section_name} id {id:?} cannot appear in both upsert and remove in the same delta"
            )));
        }
    }
    Ok(())
}

fn check_equipped_disc_slots<'a>(
    discs: impl IntoIterator<Item = &'a LiveDisc>,
    known_agents: Option<&HashSet<&str>>,
) -> Result<(), ContractError> {
    let mut equipped_slots = HashSet::new();
    for disc in discs {
        if disc.location.is_empty() {
            continue;
        }
        if let Some(agents) = known_agents
            && !agents.contains(disc.location.as_str())
        {
            return Err(ContractError::InvalidMessage(format!(
                "disc {} equipped on unknown agent {:?}",
                disc.id, disc.location
            )));
        }
        if !equipped_slots.insert((disc.location.as_str(), disc.slot_key)) {
            return Err(ContractError::InvalidMessage(format!(
                "multiple discs equipped on {:?} in slot {:?}",
                disc.location, disc.slot_key
            )));
        }
    }
    Ok(())
}

fn check_equipped_wengines<'a>(
    wengines: impl IntoIterator<Item = &'a LiveWengine>,
    known_agents: Option<&HashSet<&str>>,
) -> Result<(), ContractError> {
    let mut equipped_wengines = HashSet::new();
    for wengine in wengines {
        if wengine.location.is_empty() {
            continue;
        }
        if let Some(agents) = known_agents
            && !agents.contains(wengine.location.as_str())
        {
            return Err(ContractError::InvalidMessage(format!(
                "wengine {} equipped on unknown agent {:?}",
                wengine.id, wengine.location
            )));
        }
        if !equipped_wengines.insert(wengine.location.as_str()) {
            return Err(ContractError::InvalidMessage(format!(
                "multiple wengines equipped on {:?}",
                wengine.location
            )));
        }
    }
    Ok(())
}

fn validate_delta(delta: &DeltaMessage) -> Result<(), ContractError> {
    check_protocol_version(delta.protocol_version)?;
    require_non_empty("runId", &delta.run_id)?;
    if delta.capture_session == 0 {
        return Err(ContractError::InvalidMessage(
            "delta captureSession must be >= 1".into(),
        ));
    }
    if delta.base_seq == 0 {
        return Err(ContractError::InvalidMessage(
            "delta baseSeq must be >= 1".into(),
        ));
    }
    if delta.base_seq.checked_add(1) != Some(delta.seq) {
        return Err(ContractError::InvalidMessage(format!(
            "delta seq {} must equal baseSeq + 1 ({})",
            delta.seq,
            delta.base_seq.saturating_add(1)
        )));
    }
    validate_verified_envelope_account(&delta.account)?;

    if delta.discs.is_empty() && delta.wengines.is_empty() && delta.agents.is_empty() {
        return Err(ContractError::InvalidMessage(
            "delta must contain at least one upsert or removal".into(),
        ));
    }

    validate_section_delta(
        "disc",
        &delta.discs,
        |d| d.id.as_str(),
        validate_disc,
        |id| parse_prefixed_uid(id, "disc:").map(|_| ()),
    )?;
    check_equipped_disc_slots(&delta.discs.upsert, None)?;

    validate_section_delta(
        "wengine",
        &delta.wengines,
        |w| w.id.as_str(),
        validate_wengine,
        |id| parse_prefixed_uid(id, "wengine:").map(|_| ()),
    )?;
    check_equipped_wengines(&delta.wengines.upsert, None)?;

    validate_section_delta(
        "agent",
        &delta.agents,
        |a| a.id.as_str(),
        validate_agent,
        |id| require_trimmed_non_empty("agent remove id", id),
    )?;

    Ok(())
}

fn validate_snapshot(snapshot: &SnapshotMessage) -> Result<(), ContractError> {
    check_protocol_version(snapshot.protocol_version)?;
    require_non_empty("runId", &snapshot.run_id)?;
    if snapshot.capture_session == 0 {
        return Err(ContractError::InvalidMessage(
            "snapshot captureSession must be >= 1".into(),
        ));
    }
    if snapshot.seq == 0 {
        return Err(ContractError::InvalidMessage(
            "snapshot seq must be >= 1".into(),
        ));
    }
    validate_verified_envelope_account(&snapshot.account)?;

    let mut agent_keys = HashSet::with_capacity(snapshot.agents.len());
    for agent in &snapshot.agents {
        validate_agent(agent)?;
        if !agent_keys.insert(agent.key.as_str()) {
            return Err(ContractError::InvalidMessage(format!(
                "duplicate agent id {:?} in snapshot",
                agent.id
            )));
        }
    }

    let mut disc_ids = HashSet::with_capacity(snapshot.discs.len());
    for disc in &snapshot.discs {
        validate_disc(disc)?;
        if !disc_ids.insert(disc.id.as_str()) {
            return Err(ContractError::InvalidMessage(format!(
                "duplicate disc id {:?} in snapshot",
                disc.id
            )));
        }
    }
    check_equipped_disc_slots(&snapshot.discs, Some(&agent_keys))?;

    let mut wengine_ids = HashSet::with_capacity(snapshot.wengines.len());
    for wengine in &snapshot.wengines {
        validate_wengine(wengine)?;
        if !wengine_ids.insert(wengine.id.as_str()) {
            return Err(ContractError::InvalidMessage(format!(
                "duplicate wengine id {:?} in snapshot",
                wengine.id
            )));
        }
    }
    check_equipped_wengines(&snapshot.wengines, Some(&agent_keys))?;

    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    rename_all = "camelCase",
    deny_unknown_fields,
    bound(deserialize = "T: Deserialize<'de>")
)]
pub struct SectionDelta<T> {
    #[serde(default = "Vec::new", skip_serializing_if = "Vec::is_empty")]
    pub upsert: Vec<T>,
    #[serde(default = "Vec::new", skip_serializing_if = "Vec::is_empty")]
    pub remove: Vec<String>,
}

impl<T> Default for SectionDelta<T> {
    fn default() -> Self {
        Self {
            upsert: Vec::new(),
            remove: Vec::new(),
        }
    }
}

impl<T> SectionDelta<T> {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.upsert.is_empty() && self.remove.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeltaMessage {
    pub protocol_version: u32,
    pub run_id: String,
    pub capture_session: u64,
    pub base_seq: u64,
    pub seq: u64,
    pub account: AccountIdentity,
    #[serde(default, skip_serializing_if = "SectionDelta::is_empty")]
    pub discs: SectionDelta<LiveDisc>,
    #[serde(default, skip_serializing_if = "SectionDelta::is_empty")]
    pub wengines: SectionDelta<LiveWengine>,
    #[serde(default, skip_serializing_if = "SectionDelta::is_empty")]
    pub agents: SectionDelta<LiveAgent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PongMessage {
    pub protocol_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseLeaseMessage {
    pub protocol_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PingMessage {
    pub protocol_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

fn parse_checked_value(raw: &str) -> Result<Value, ContractError> {
    let value: Value = serde_json::from_str(raw)
        .map_err(|err| ContractError::InvalidMessage(format!("malformed JSON: {err}")))?;
    let Some(obj) = value.as_object() else {
        return Err(ContractError::InvalidMessage(
            "message must be a JSON object".into(),
        ));
    };
    let Some(version) = obj.get("protocolVersion") else {
        return Err(ContractError::InvalidMessage(
            "missing protocolVersion".into(),
        ));
    };
    if version.as_u64() == Some(u64::from(PROTOCOL_VERSION)) {
        return Ok(value);
    }
    if version.is_i64() || version.is_u64() {
        return Err(ContractError::IncompatibleVersion(format!(
            "unsupported protocolVersion {version}; expected {PROTOCOL_VERSION}"
        )));
    }
    Err(ContractError::InvalidMessage(format!(
        "protocolVersion must be integer {PROTOCOL_VERSION}"
    )))
}

fn require_non_empty(field: &str, value: &str) -> Result<(), ContractError> {
    if value.trim().is_empty() {
        return Err(ContractError::InvalidMessage(format!(
            "{field} must be non-empty"
        )));
    }
    Ok(())
}

fn require_optional_non_empty(field: &str, value: Option<&str>) -> Result<(), ContractError> {
    if let Some(v) = value {
        require_non_empty(field, v)?;
    }
    Ok(())
}

fn check_protocol_version(version: u32) -> Result<(), ContractError> {
    if version != PROTOCOL_VERSION {
        return Err(ContractError::IncompatibleVersion(format!(
            "unsupported protocolVersion {version}; expected {PROTOCOL_VERSION}"
        )));
    }
    Ok(())
}

fn validate_verified_account(account: &VerifiedAccount) -> Result<(), ContractError> {
    if account.uid == 0 {
        return Err(ContractError::InvalidMessage(
            "verified account uid must be >= 1".into(),
        ));
    }
    require_non_empty("account.region", &account.region)?;
    let expected_id = format!("{}:{}", account.region, account.uid);
    if account.id != expected_id {
        return Err(ContractError::InvalidMessage(format!(
            "verified account id {:?} must equal {:?}",
            account.id, expected_id
        )));
    }
    Ok(())
}

fn validate_account_identity(account: &AccountIdentity) -> Result<(), ContractError> {
    match account {
        AccountIdentity::Verified(verified) => validate_verified_account(verified),
        AccountIdentity::Unverifiable(unverifiable) => {
            require_non_empty("account.message", &unverifiable.message)
        }
    }
}

fn validate_status(status: &StatusMessage) -> Result<(), ContractError> {
    check_protocol_version(status.protocol_version)?;
    require_non_empty("runId", &status.run_id)?;
    require_optional_non_empty("message", status.message.as_deref())?;
    if let Some(account) = status.account.as_ref() {
        validate_account_identity(account)?;
    }
    if let Some(seq) = status.latest_seq
        && seq == 0
    {
        return Err(ContractError::InvalidMessage(
            "status.latestSeq must be >= 1 when present".into(),
        ));
    }

    match status.state {
        SessionState::WaitingForLogin => {
            if status.capture_session != 0
                || status.account.is_some()
                || status.latest_seq.is_some()
                || status.reason.is_some()
                || status.requires_new_login == Some(true)
            {
                return Err(ContractError::InvalidMessage(
                    "waiting_for_login status requires captureSession=0 and no account/latestSeq/reason/requiresNewLogin=true".into(),
                ));
            }
        }
        SessionState::CapturingInitialInventory => {
            if status.capture_session == 0 {
                return Err(ContractError::InvalidMessage(
                    "capturing_initial_inventory requires captureSession >= 1".into(),
                ));
            }
            if matches!(status.account, Some(AccountIdentity::Unverifiable(_))) {
                return Err(ContractError::InvalidMessage(
                    "capturing_initial_inventory cannot carry unverifiable account".into(),
                ));
            }
            if status.latest_seq.is_some()
                || status.reason.is_some()
                || status.requires_new_login == Some(true)
            {
                return Err(ContractError::InvalidMessage(
                    "capturing_initial_inventory cannot specify latestSeq, reason, or requiresNewLogin=true".into(),
                ));
            }
        }
        SessionState::Ready => {
            if status.capture_session == 0 {
                return Err(ContractError::InvalidMessage(
                    "ready status requires captureSession >= 1".into(),
                ));
            }
            if !matches!(status.account, Some(AccountIdentity::Verified(_))) {
                return Err(ContractError::InvalidMessage(
                    "ready status requires a verified account".into(),
                ));
            }
            if status.latest_seq.is_none() {
                return Err(ContractError::InvalidMessage(
                    "ready status requires latestSeq >= 1".into(),
                ));
            }
            if status.reason.is_some() || status.requires_new_login == Some(true) {
                return Err(ContractError::InvalidMessage(
                    "ready status cannot specify out-of-date reason or requiresNewLogin=true"
                        .into(),
                ));
            }
        }
        SessionState::UnverifiableAccount => {
            if status.capture_session == 0 {
                return Err(ContractError::InvalidMessage(
                    "unverifiable_account status requires captureSession >= 1".into(),
                ));
            }
            if !matches!(status.account, Some(AccountIdentity::Unverifiable(_))) {
                return Err(ContractError::InvalidMessage(
                    "unverifiable_account status requires an unverifiable account".into(),
                ));
            }
            if status.latest_seq.is_some() || status.reason.is_some() {
                return Err(ContractError::InvalidMessage(
                    "unverifiable_account cannot specify latestSeq or out-of-date reason".into(),
                ));
            }
        }
        SessionState::OutOfDate => {
            if status.capture_session == 0 {
                return Err(ContractError::InvalidMessage(
                    "out_of_date status requires captureSession >= 1".into(),
                ));
            }
            if status.reason.is_none() || status.message.is_none() {
                return Err(ContractError::InvalidMessage(
                    "out_of_date status requires reason and message".into(),
                ));
            }
            if status.requires_new_login != Some(true) {
                return Err(ContractError::InvalidMessage(
                    "out_of_date status requires requiresNewLogin=true".into(),
                ));
            }
        }
    }
    Ok(())
}

/// Parses and validates a raw JSON server message according to the v1 contract.
pub fn parse_and_validate_server_message(raw: &str) -> Result<ServerMessage, ContractError> {
    let value = parse_checked_value(raw)?;
    let msg: ServerMessage = serde_json::from_value(value)
        .map_err(|err| ContractError::InvalidMessage(format!("invalid server message: {err}")))?;
    validate_server_message(&msg)?;
    Ok(msg)
}

/// Validates an already-deserialized [`ServerMessage`] according to the v1 contract.
pub fn validate_server_message(msg: &ServerMessage) -> Result<(), ContractError> {
    match msg {
        ServerMessage::Hello(hello) => {
            check_protocol_version(hello.protocol_version)?;
            require_non_empty("runId", &hello.run_id)?;
            require_non_empty("clientId", &hello.client_id)?;
            require_non_empty("serverName", &hello.server_name)?;
            require_non_empty("serverVersion", &hello.server_version)?;
            require_non_empty("gameVersion", &hello.game_version)?;
            require_non_empty("optimizerVersion", &hello.optimizer_version)?;
            Ok(())
        }
        ServerMessage::Lease(lease) => {
            check_protocol_version(lease.protocol_version)?;
            require_non_empty("runId", &lease.run_id)?;
            if lease.role == LeaseRole::Active
                && (lease.active_origin.is_none() || lease.active_client_id.is_none())
            {
                return Err(ContractError::InvalidMessage(
                    "active lease requires activeOrigin and activeClientId".into(),
                ));
            }
            // The handshake decides which origins may connect; the lease
            // only has to name one in its serialized form.
            if let Some(origin) = lease.active_origin.as_deref()
                && !is_serialized_origin(origin)
            {
                return Err(ContractError::InvalidMessage(format!(
                    "lease activeOrigin {origin:?} is not a serialized origin"
                )));
            }
            require_optional_non_empty("activeClientId", lease.active_client_id.as_deref())?;
            Ok(())
        }
        ServerMessage::Status(status) => validate_status(status),
        ServerMessage::Snapshot(snapshot) => validate_snapshot(snapshot),
        ServerMessage::Delta(delta) => validate_delta(delta),
        ServerMessage::Error(error) => {
            check_protocol_version(error.protocol_version)?;
            require_non_empty("message", &error.message)?;
            if !error.fatal && error.close_code.is_some() {
                return Err(ContractError::InvalidMessage(
                    "non-fatal error must not specify closeCode".into(),
                ));
            }
            if let Some(code) = error.close_code
                && !matches!(
                    code,
                    CLOSE_NORMAL
                        | CLOSE_GOING_AWAY
                        | CLOSE_UNSUPPORTED_DATA
                        | CLOSE_INCOMPATIBLE_VERSION
                        | CLOSE_INVALID_MESSAGE
                )
            {
                return Err(ContractError::InvalidMessage(format!(
                    "unsupported error closeCode {code}"
                )));
            }
            Ok(())
        }
        ServerMessage::Pong(pong) => {
            check_protocol_version(pong.protocol_version)?;
            require_optional_non_empty("id", pong.id.as_deref())?;
            Ok(())
        }
    }
}

/// Parses and validates a raw JSON client message according to the v1 contract.
pub fn parse_and_validate_client_message(raw: &str) -> Result<ClientMessage, ContractError> {
    let value = parse_checked_value(raw)?;
    let msg: ClientMessage = serde_json::from_value(value)
        .map_err(|err| ContractError::InvalidMessage(format!("invalid client message: {err}")))?;
    validate_client_message(&msg)?;
    Ok(msg)
}

/// Validates an already-deserialized [`ClientMessage`] according to the v1 contract.
pub fn validate_client_message(msg: &ClientMessage) -> Result<(), ContractError> {
    match msg {
        ClientMessage::ResyncRequest(req) => {
            check_protocol_version(req.protocol_version)?;
            require_optional_non_empty("runId", req.run_id.as_deref())?;
            if let Some(session) = req.capture_session
                && session == 0
            {
                return Err(ContractError::InvalidMessage(
                    "resync_request captureSession must be >= 1 when present".into(),
                ));
            }
            if let Some(seq) = req.last_applied_seq
                && seq > 0
                && req.capture_session.is_none()
            {
                return Err(ContractError::InvalidMessage(
                    "resync_request with lastAppliedSeq > 0 requires captureSession".into(),
                ));
            }
            Ok(())
        }
        ClientMessage::ReleaseLease(release) => {
            check_protocol_version(release.protocol_version)?;
            require_optional_non_empty("runId", release.run_id.as_deref())?;
            Ok(())
        }
        ClientMessage::Ping(ping) => {
            check_protocol_version(ping.protocol_version)?;
            require_optional_non_empty("id", ping.id.as_deref())?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn allowed_origins_match_hosted_optimizer_and_local_sites_exactly() {
        assert!(is_allowed_origin("https://hiranaka99.github.io"));
        assert!(is_allowed_origin("http://localhost:4200"));
        assert!(is_allowed_origin("http://localhost:4300"));

        for rejected in [
            "",
            "http://localhost:4200/",
            "http://localhost:4300/",
            "http://localhost:4200/settings",
            "https://localhost:4200",
            "http://127.0.0.1:4200",
            "http://localhost:4201",
            "http://LOCALHOST:4200",
            " http://localhost:4200",
            "http://localhost:4200 ",
            "https://frzyc.github.io",
            "http://hiranaka99.github.io",
            "https://hiranaka99.github.io:8443",
            "https://hiranaka99.github.io/zzz-optimizer/",
            "https://hiranaka99.github.io.example",
            "null",
        ] {
            assert!(
                !is_allowed_origin(rejected),
                "unexpectedly allowed {rejected:?}"
            );
        }
    }

    #[test]
    fn parse_origin_returns_the_origin_browsers_send() {
        for (input, expected) in [
            ("https://optimizer.example", "https://optimizer.example"),
            (" https://Optimizer.Example/ ", "https://optimizer.example"),
            ("https://optimizer.example:443", "https://optimizer.example"),
            ("http://optimizer.example:80", "http://optimizer.example"),
            (
                "https://optimizer.example:8443",
                "https://optimizer.example:8443",
            ),
            ("http://localhost:4200", "http://localhost:4200"),
            ("http://192.168.1.20:4300", "http://192.168.1.20:4300"),
        ] {
            assert_eq!(parse_origin(input).as_deref(), Ok(expected), "{input:?}");
        }
        for rejected in [
            "",
            "optimizer.example",
            "ftp://optimizer.example",
            "https://",
            "https://optimizer.example/zzz",
            "https://optimizer.example//",
            "https://optimizer.example?x=1",
            "https://user@optimizer.example",
            "https://*.optimizer.example",
            "https://optimizer..example",
            "https://-optimizer.example",
            "https://optimizer.example:",
            "https://optimizer.example:0",
            "https://optimizer.example:65536",
            "https://optimizer.example:+1",
            "https://[::1]:4200",
            "null",
        ] {
            assert!(parse_origin(rejected).is_err(), "accepted {rejected:?}");
        }
        assert!(is_serialized_origin("https://optimizer.example"));
        assert!(!is_serialized_origin("https://optimizer.example/"));
        assert!(!is_serialized_origin("https://Optimizer.example"));
        assert!(!is_serialized_origin("https://optimizer.example:443"));
    }

    #[test]
    fn describe_origins_lists_built_in_then_extra_origins() {
        assert_eq!(
            describe_origins(&[]),
            "https://hiranaka99.github.io, http://localhost:4200 or http://localhost:4300"
        );
        assert_eq!(
            describe_origins(&[
                "https://hiranaka99.github.io".into(),
                "https://optimizer.example".into()
            ]),
            "https://hiranaka99.github.io, http://localhost:4200, http://localhost:4300 or https://optimizer.example"
        );
    }

    #[test]
    fn parses_and_validates_control_messages() {
        let hello = json!({
            "protocolVersion": 1,
            "type": "hello",
            "runId": "run-001",
            "clientId": "client-1",
            "serverName": "ZZZ-Fetcher",
            "serverVersion": "1.4.2",
            "gameVersion": "3.4",
            "optimizerVersion": "1.15.0+zo"
        })
        .to_string();
        assert!(matches!(
            parse_and_validate_server_message(&hello).unwrap(),
            ServerMessage::Hello(_)
        ));

        let active_lease = json!({
            "protocolVersion": 1,
            "type": "lease",
            "runId": "run-001",
            "role": "active",
            "activeOrigin": "http://localhost:4200",
            "activeClientId": "client-1"
        })
        .to_string();
        assert!(matches!(
            parse_and_validate_server_message(&active_lease).unwrap(),
            ServerMessage::Lease(_)
        ));

        let standby_unowned = json!({
            "protocolVersion": 1,
            "type": "lease",
            "runId": "run-001",
            "role": "standby"
        })
        .to_string();
        assert!(parse_and_validate_server_message(&standby_unowned).is_ok());

        let nonfatal_err = json!({
            "protocolVersion": 1,
            "type": "error",
            "code": "not_active_tab",
            "message": "Only the active tab may request resync.",
            "fatal": false
        })
        .to_string();
        assert!(parse_and_validate_server_message(&nonfatal_err).is_ok());

        let ping = json!({
            "protocolVersion": 1,
            "type": "ping",
            "id": "hb-1"
        })
        .to_string();
        assert!(matches!(
            parse_and_validate_client_message(&ping).unwrap(),
            ClientMessage::Ping(_)
        ));

        let pong = json!({
            "protocolVersion": 1,
            "type": "pong",
            "id": "hb-1"
        })
        .to_string();
        assert!(matches!(
            parse_and_validate_server_message(&pong).unwrap(),
            ServerMessage::Pong(_)
        ));

        let release = json!({
            "protocolVersion": 1,
            "type": "release_lease",
            "runId": "run-001"
        })
        .to_string();
        assert!(matches!(
            parse_and_validate_client_message(&release).unwrap(),
            ClientMessage::ReleaseLease(_)
        ));
    }

    #[test]
    fn rejects_bad_versions_unknown_fields_and_invalid_lease_or_error() {
        let wrong_version = json!({
            "protocolVersion": 2,
            "type": "ping"
        })
        .to_string();
        let err = parse_and_validate_client_message(&wrong_version).unwrap_err();
        assert!(matches!(err, ContractError::IncompatibleVersion(_)));
        assert_eq!(err.close_code(), CLOSE_INCOMPATIBLE_VERSION);

        let missing_version = json!({ "type": "ping" }).to_string();
        let err = parse_and_validate_client_message(&missing_version).unwrap_err();
        assert_eq!(err.close_code(), CLOSE_INVALID_MESSAGE);

        let extra_field = json!({
            "protocolVersion": 1,
            "type": "ping",
            "extra": true
        })
        .to_string();
        assert!(parse_and_validate_client_message(&extra_field).is_err());

        let active_missing_origin = json!({
            "protocolVersion": 1,
            "type": "lease",
            "runId": "run-001",
            "role": "active",
            "activeClientId": "client-1"
        })
        .to_string();
        assert!(parse_and_validate_server_message(&active_missing_origin).is_err());

        let disallowed_origin = json!({
            "protocolVersion": 1,
            "type": "lease",
            "runId": "run-001",
            "role": "standby",
            "activeOrigin": "http://localhost:4200/",
            "activeClientId": "client-1"
        })
        .to_string();
        assert!(parse_and_validate_server_message(&disallowed_origin).is_err());

        let nonfatal_with_close_code = json!({
            "protocolVersion": 1,
            "type": "error",
            "code": "not_active_tab",
            "message": "nope",
            "fatal": false,
            "closeCode": 4001
        })
        .to_string();
        assert!(parse_and_validate_server_message(&nonfatal_with_close_code).is_err());
    }

    #[test]
    fn validates_status_and_account_identity_rules() {
        let waiting = json!({
            "protocolVersion": 1,
            "type": "status",
            "runId": "run-001",
            "captureSession": 0,
            "state": "waiting_for_login"
        })
        .to_string();
        assert!(parse_and_validate_server_message(&waiting).is_ok());

        let ready = json!({
            "protocolVersion": 1,
            "type": "status",
            "runId": "run-001",
            "captureSession": 1,
            "state": "ready",
            "account": {
                "status": "verified",
                "id": "America:10000001",
                "region": "America",
                "uid": 10000001
            },
            "latestSeq": 1
        })
        .to_string();
        assert!(parse_and_validate_server_message(&ready).is_ok());

        let unverifiable = json!({
            "protocolVersion": 1,
            "type": "status",
            "runId": "run-001",
            "captureSession": 1,
            "state": "unverifiable_account",
            "account": {
                "status": "unverifiable",
                "reason": "missing_account_uid",
                "message": "Login response did not contain a verified account UID."
            },
            "requiresNewLogin": true
        })
        .to_string();
        assert!(parse_and_validate_server_message(&unverifiable).is_ok());

        let out_of_date = json!({
            "protocolVersion": 1,
            "type": "status",
            "runId": "run-001",
            "captureSession": 1,
            "state": "out_of_date",
            "account": {
                "status": "verified",
                "id": "America:10000001",
                "region": "America",
                "uid": 10000001
            },
            "latestSeq": 3,
            "reason": "packet_loss",
            "message": "Game sync packets were dropped; log in again for a fresh snapshot.",
            "requiresNewLogin": true
        })
        .to_string();
        assert!(parse_and_validate_server_message(&out_of_date).is_ok());

        // Reject mismatched id vs region:uid
        let mismatched_id = json!({
            "protocolVersion": 1,
            "type": "status",
            "runId": "run-001",
            "captureSession": 1,
            "state": "ready",
            "account": {
                "status": "verified",
                "id": "Europe:10000001",
                "region": "America",
                "uid": 10000001
            },
            "latestSeq": 1
        })
        .to_string();
        assert!(parse_and_validate_server_message(&mismatched_id).is_err());

        // Reject uid == 0
        let zero_uid = json!({
            "protocolVersion": 1,
            "type": "status",
            "runId": "run-001",
            "captureSession": 1,
            "state": "ready",
            "account": {
                "status": "verified",
                "id": "America:0",
                "region": "America",
                "uid": 0
            },
            "latestSeq": 1
        })
        .to_string();
        assert!(parse_and_validate_server_message(&zero_uid).is_err());

        // Reject out_of_date without requiresNewLogin: true
        let stale_missing_flag = json!({
            "protocolVersion": 1,
            "type": "status",
            "runId": "run-001",
            "captureSession": 1,
            "state": "out_of_date",
            "reason": "packet_loss",
            "message": "Lost packets"
        })
        .to_string();
        assert!(parse_and_validate_server_message(&stale_missing_flag).is_err());

        // Valid and invalid resync_request
        let resync_ok = json!({
            "protocolVersion": 1,
            "type": "resync_request",
            "runId": "run-001",
            "captureSession": 1,
            "lastAppliedSeq": 2,
            "reason": "sequence_gap"
        })
        .to_string();
        assert!(parse_and_validate_client_message(&resync_ok).is_ok());

        let resync_bad_seq_without_session = json!({
            "protocolVersion": 1,
            "type": "resync_request",
            "lastAppliedSeq": 2,
            "reason": "sequence_gap"
        })
        .to_string();
        assert!(parse_and_validate_client_message(&resync_bad_seq_without_session).is_err());
    }

    fn valid_snapshot_value() -> Value {
        json!({
            "protocolVersion": 1,
            "type": "snapshot",
            "runId": "run-001",
            "captureSession": 1,
            "seq": 1,
            "account": {
                "status": "verified",
                "id": "America:10000001",
                "region": "America",
                "uid": 10000001
            },
            "discs": [
                {
                    "id": "disc:100",
                    "setKey": "WoodpeckerElectro",
                    "slotKey": "1",
                    "level": 15,
                    "rarity": "S",
                    "mainStatKey": "hp",
                    "location": "Nekomata",
                    "substats": [
                        { "key": "crit_", "upgrades": 2 },
                        { "key": "atk_", "upgrades": 1 },
                        { "key": "def", "upgrades": 2 },
                        { "key": "def_", "upgrades": 3 }
                    ]
                },
                {
                    "id": "disc:101",
                    "setKey": "WoodpeckerElectro",
                    "slotKey": "1",
                    "level": 15,
                    "rarity": "S",
                    "mainStatKey": "hp",
                    "location": "",
                    "substats": [
                        { "key": "crit_", "upgrades": 2 },
                        { "key": "atk_", "upgrades": 1 },
                        { "key": "def", "upgrades": 2 },
                        { "key": "def_", "upgrades": 3 }
                    ],
                    "lock": true,
                    "trash": false
                }
            ],
            "wengines": [
                {
                    "id": "wengine:55",
                    "key": "LunarPleniluna",
                    "level": 60,
                    "modification": 5,
                    "phase": 5,
                    "location": "Nekomata"
                }
            ],
            "agents": [
                {
                    "id": "Nekomata",
                    "key": "Nekomata",
                    "specialty": "attack",
                    "level": 60,
                    "promotion": 5,
                    "mindscape": 3,
                    "core": 6,
                    "basic": 12,
                    "special": 11,
                    "dodge": 10,
                    "chain": 12,
                    "assist": 9
                }
            ]
        })
    }

    #[test]
    fn validates_snapshot_items_and_preserves_omitted_optional_flags() {
        let raw = valid_snapshot_value().to_string();
        let parsed = parse_and_validate_server_message(&raw).unwrap();
        let ServerMessage::Snapshot(snapshot) = parsed else {
            panic!("expected snapshot");
        };
        assert_eq!(snapshot.discs[0].lock, None);
        assert_eq!(snapshot.discs[0].trash, None);
        assert_eq!(snapshot.discs[1].lock, Some(true));
        assert_eq!(snapshot.discs[1].trash, Some(false));
        assert_eq!(snapshot.wengines[0].lock, None);
        assert_eq!(snapshot.agents[0].potential, None);
    }

    #[test]
    fn rejects_invalid_snapshot_items_and_assignment_conflicts() {
        // Unverifiable account in snapshot
        let mut s = valid_snapshot_value();
        s["account"] = json!({
            "status": "unverifiable",
            "reason": "missing_account_uid",
            "message": "missing"
        });
        assert!(parse_and_validate_server_message(&s.to_string()).is_err());

        // Invalid disc id (leading zero)
        let mut s = valid_snapshot_value();
        s["discs"][0]["id"] = json!("disc:0100");
        assert!(parse_and_validate_server_message(&s.to_string()).is_err());

        // Invalid disc main stat for slot 1
        let mut s = valid_snapshot_value();
        s["discs"][0]["mainStatKey"] = json!("atk");
        assert!(parse_and_validate_server_message(&s.to_string()).is_err());

        // Invalid disc level for A rarity
        let mut s = valid_snapshot_value();
        s["discs"][0]["rarity"] = json!("A");
        assert!(parse_and_validate_server_message(&s.to_string()).is_err());

        // Substat matches main stat
        let mut s = valid_snapshot_value();
        s["discs"][0]["substats"][0]["key"] = json!("hp");
        assert!(parse_and_validate_server_message(&s.to_string()).is_err());

        // Two discs equipped in same slot on same agent
        let mut s = valid_snapshot_value();
        s["discs"][1]["location"] = json!("Nekomata");
        assert!(parse_and_validate_server_message(&s.to_string()).is_err());

        // Disc equipped on unknown agent
        let mut s = valid_snapshot_value();
        s["discs"][0]["location"] = json!("Anby");
        assert!(parse_and_validate_server_message(&s.to_string()).is_err());

        // Two W-Engines equipped on same agent
        let mut s = valid_snapshot_value();
        s["wengines"].as_array_mut().unwrap().push(json!({
            "id": "wengine:56",
            "key": "SteelCushion",
            "level": 60,
            "modification": 5,
            "phase": 1,
            "location": "Nekomata"
        }));
        assert!(parse_and_validate_server_message(&s.to_string()).is_err());

        // W-Engine level/modification mismatch
        let mut s = valid_snapshot_value();
        s["wengines"][0]["modification"] = json!(4);
        assert!(parse_and_validate_server_message(&s.to_string()).is_err());

        // Agent skill exceeds cap for level 10 (cap is 1)
        let mut s = valid_snapshot_value();
        s["agents"][0]["level"] = json!(10);
        s["agents"][0]["promotion"] = json!(0);
        s["agents"][0]["core"] = json!(0);
        assert!(parse_and_validate_server_message(&s.to_string()).is_err());

        // Agent id != key
        let mut s = valid_snapshot_value();
        s["agents"][0]["id"] = json!("Anby");
        assert!(parse_and_validate_server_message(&s.to_string()).is_err());
    }

    fn valid_delta_value() -> Value {
        json!({
            "protocolVersion": 1,
            "type": "delta",
            "runId": "run-001",
            "captureSession": 1,
            "baseSeq": 1,
            "seq": 2,
            "account": {
                "status": "verified",
                "id": "America:10000001",
                "region": "America",
                "uid": 10000001
            },
            "discs": {
                "upsert": [
                    {
                        "id": "disc:100",
                        "setKey": "WoodpeckerElectro",
                        "slotKey": "1",
                        "level": 15,
                        "rarity": "S",
                        "mainStatKey": "hp",
                        "location": "Anby",
                        "substats": [
                            { "key": "crit_", "upgrades": 2 },
                            { "key": "atk_", "upgrades": 1 },
                            { "key": "def", "upgrades": 2 },
                            { "key": "def_", "upgrades": 3 }
                        ]
                    }
                ],
                "remove": ["disc:102"]
            }
        })
    }

    #[test]
    fn validates_delta_and_rejects_sequence_empty_or_conflict_errors() {
        let raw = valid_delta_value().to_string();
        assert!(matches!(
            parse_and_validate_server_message(&raw).unwrap(),
            ServerMessage::Delta(_)
        ));

        // seq != baseSeq + 1
        let mut d = valid_delta_value();
        d["seq"] = json!(3);
        assert!(parse_and_validate_server_message(&d.to_string()).is_err());

        // baseSeq == 0
        let mut d = valid_delta_value();
        d["baseSeq"] = json!(0);
        d["seq"] = json!(1);
        assert!(parse_and_validate_server_message(&d.to_string()).is_err());

        // empty delta (no changes)
        let mut d = valid_delta_value();
        d.as_object_mut().unwrap().remove("discs");
        assert!(parse_and_validate_server_message(&d.to_string()).is_err());

        // same id in upsert and remove
        let mut d = valid_delta_value();
        d["discs"]["remove"] = json!(["disc:100"]);
        assert!(parse_and_validate_server_message(&d.to_string()).is_err());

        // duplicate removal id
        let mut d = valid_delta_value();
        d["discs"]["remove"] = json!(["disc:102", "disc:102"]);
        assert!(parse_and_validate_server_message(&d.to_string()).is_err());

        // invalid removal id prefix
        let mut d = valid_delta_value();
        d["discs"]["remove"] = json!(["wengine:102"]);
        assert!(parse_and_validate_server_message(&d.to_string()).is_err());
    }

    #[test]
    fn rules_align_with_pinned_optimizer_contract() {
        let pinned: Value =
            serde_json::from_str(include_str!("../../../assets/optimizer-contract.json")).unwrap();
        let all_stats = [
            Stat::Hp,
            Stat::HpPercent,
            Stat::Atk,
            Stat::AtkPercent,
            Stat::Def,
            Stat::DefPercent,
            Stat::Crit,
            Stat::CritDamage,
            Stat::Pen,
            Stat::PenPercent,
            Stat::AnomalyProficiency,
            Stat::AnomalyMastery,
            Stat::Impact,
            Stat::EnergyRegen,
            Stat::Physical,
            Stat::Fire,
            Stat::Ice,
            Stat::Electric,
            Stat::Ether,
            Stat::Wind,
        ];
        let all_slots = [
            Slot::One,
            Slot::Two,
            Slot::Three,
            Slot::Four,
            Slot::Five,
            Slot::Six,
        ];
        for slot in all_slots {
            let slot_json = serde_json::to_value(slot).unwrap();
            let slot_str = slot_json.as_str().unwrap();
            let expected_mains = pinned["mainStatsBySlot"][slot_str].as_array().unwrap();
            for stat in all_stats {
                let stat_json = serde_json::to_value(stat).unwrap();
                assert_eq!(
                    slot.allows_main_stat(stat),
                    expected_mains.contains(&stat_json),
                    "slot {slot_str} mainStat mismatch for {stat_json}"
                );
            }
        }
        let expected_subs = pinned["substats"].as_array().unwrap();
        for stat in all_stats {
            let stat_json = serde_json::to_value(stat).unwrap();
            assert_eq!(
                stat.is_substat(),
                expected_subs.contains(&stat_json),
                "substat mismatch for {stat_json}"
            );
        }
        for rarity in [Rarity::B, Rarity::A, Rarity::S] {
            let rank = serde_json::to_value(rarity).unwrap();
            let rank = rank.as_str().unwrap();
            assert_eq!(
                u64::from(rarity.max_level()),
                pinned["discMaxLevel"][rank].as_u64().unwrap()
            );
            assert_eq!(
                u64::from(rarity.initial_rolls()),
                pinned["discRolls"][rank]["low"].as_u64().unwrap()
            );
        }
        for level in 1..=MAX_LEVEL {
            let idx = usize::from(level - 1);
            assert_eq!(
                u64::from(core_cap_by_level(level)),
                pinned["coreCapsByLevel"][idx].as_u64().unwrap()
            );
            assert_eq!(
                u64::from(skill_cap_by_level(level)),
                pinned["skillCapsByLevel"][idx].as_u64().unwrap()
            );
        }
        for (promotion, max) in pinned["milestoneMaxLevel"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            let max = u8::try_from(max.as_u64().unwrap()).unwrap();
            let promotion = u8::try_from(promotion).unwrap();
            assert!(validate_level_and_milestone("promotion", max, promotion).is_ok());
            assert!(validate_level_and_milestone("promotion", max + 1, promotion).is_err());
        }
    }

    #[test]
    fn validates_all_positive_and_negative_contract_examples() {
        use std::collections::HashMap;
        use std::path::Path;

        let examples_dir =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../contracts/live-import/v1/examples");

        for filename in [
            "01-initial-connection.json",
            "02-late-connection.json",
            "03-equipment-swap-and-unequip.json",
            "04-upgrade-and-progression.json",
            "05-confirmed-removal.json",
            "06-interrupted-capture-and-resync.json",
            "07-new-login-and-account-switch.json",
            "08-competing-tabs-and-handover.json",
        ] {
            let text = std::fs::read_to_string(examples_dir.join(filename)).unwrap();
            let scenario: Value = serde_json::from_str(&text).unwrap();
            let steps = scenario["steps"].as_array().unwrap();
            assert!(!steps.is_empty(), "{filename} must have steps");

            let mut tab_lease: HashMap<String, LeaseRole> = HashMap::new();
            let mut tab_has_snapshot: HashMap<String, bool> = HashMap::new();

            for step in steps {
                let origin = step["origin"].as_str().unwrap();
                assert!(is_allowed_origin(origin), "{filename}: disallowed {origin}");
                let tab = step["tab"].as_str().unwrap().to_owned();
                let direction = step["direction"].as_str().unwrap();
                let msg_raw = step["message"].to_string();

                match direction {
                    "server_to_client" => {
                        let parsed =
                            parse_and_validate_server_message(&msg_raw).unwrap_or_else(|err| {
                                panic!("{filename} step {}: {err}", step["step"])
                            });
                        // Round-trip through serde without losing validity.
                        let reserialized = serde_json::to_string(&parsed).unwrap();
                        parse_and_validate_server_message(&reserialized).unwrap();

                        match &parsed {
                            ServerMessage::Lease(lease) => {
                                tab_lease.insert(tab.clone(), lease.role);
                                if lease.role == LeaseRole::Active {
                                    tab_has_snapshot.insert(tab.clone(), false);
                                }
                            }
                            ServerMessage::Snapshot(_) => {
                                if let Some(role) = tab_lease.get(&tab) {
                                    assert_eq!(
                                        *role,
                                        LeaseRole::Active,
                                        "{filename}: snapshot on standby tab"
                                    );
                                }
                                tab_has_snapshot.insert(tab, true);
                            }
                            ServerMessage::Delta(_) => {
                                if let Some(role) = tab_lease.get(&tab) {
                                    assert_eq!(
                                        *role,
                                        LeaseRole::Active,
                                        "{filename}: delta on standby tab"
                                    );
                                }
                                assert_ne!(
                                    tab_has_snapshot.get(&tab).copied(),
                                    Some(false),
                                    "{filename}: delta sent before snapshot on active tab"
                                );
                            }
                            _ => {}
                        }
                    }
                    "client_to_server" => {
                        let parsed =
                            parse_and_validate_client_message(&msg_raw).unwrap_or_else(|err| {
                                panic!("{filename} step {}: {err}", step["step"])
                            });
                        let reserialized = serde_json::to_string(&parsed).unwrap();
                        parse_and_validate_client_message(&reserialized).unwrap();
                    }
                    other => panic!("{filename}: unexpected direction {other}"),
                }
            }
        }

        let invalid_text =
            std::fs::read_to_string(examples_dir.join("09-invalid-messages.json")).unwrap();
        let invalid: Value = serde_json::from_str(&invalid_text).unwrap();
        for case in invalid["cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let direction = case["direction"].as_str().unwrap();
            let expected = case["expectedRejection"].as_str().unwrap();
            match direction {
                "handshake" => {
                    let origin = case["origin"].as_str().unwrap();
                    let path = case["path"].as_str().unwrap();
                    let actual = if !is_allowed_origin(origin) {
                        "http_403"
                    } else if path != ENDPOINT_PATH {
                        "http_404"
                    } else {
                        "accepted"
                    };
                    assert_eq!(actual, expected, "handshake case {name}");
                }
                "server_to_client" => {
                    let raw = case["message"].to_string();
                    let err = parse_and_validate_server_message(&raw)
                        .expect_err(&format!("expected {name} to fail"));
                    let expected_code = if expected == "close_4000" {
                        CLOSE_INCOMPATIBLE_VERSION
                    } else {
                        CLOSE_INVALID_MESSAGE
                    };
                    assert_eq!(err.close_code(), expected_code, "case {name}: {err}");
                }
                "client_to_server" => {
                    let raw = case["message"].to_string();
                    let err = parse_and_validate_client_message(&raw)
                        .expect_err(&format!("expected {name} to fail"));
                    let expected_code = if expected == "close_4000" {
                        CLOSE_INCOMPATIBLE_VERSION
                    } else {
                        CLOSE_INVALID_MESSAGE
                    };
                    assert_eq!(err.close_code(), expected_code, "case {name}: {err}");
                }
                other => panic!("unexpected direction {other} in case {name}"),
            }
        }
    }
}
