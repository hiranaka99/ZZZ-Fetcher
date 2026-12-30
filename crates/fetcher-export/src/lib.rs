//! The ZOD file format shared by standalone Fetcher and the Windows client.
//! The caller supplies optional Account data independently of inventory.
pub mod persist;
pub mod saved_pulls;

use live_import_contract::{
    LiveAgent, LiveDisc, LiveSubstat as Substat, LiveWengine, Rarity, Slot, Specialty, Stat,
    account_data::AccountData,
};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct ZodDisc {
    #[serde(rename = "setKey")]
    pub set_key: String,
    #[serde(rename = "slotKey")]
    pub slot_key: Slot,
    pub level: u8,
    pub rarity: Rarity,
    #[serde(rename = "mainStatKey")]
    pub main_stat_key: Stat,
    pub location: String,
    // Always serialized: the optimizer's schema requires these booleans.
    pub lock: bool,
    pub trash: bool,
    pub substats: Vec<Substat>,
}

#[derive(Debug, Serialize)]
pub struct ZodCharacter {
    /// Kept for zenless-optimizer compatibility (missing field misbehaves).
    #[serde(rename = "equippedEngine")]
    pub equipped_engine: String,
    pub key: String,
    pub specialty: Specialty,
    pub level: u8,
    pub mindscape: u8,
    pub promotion: u8,
    pub core: u8,
    pub dodge: u8,
    pub basic: u8,
    pub chain: u8,
    pub special: u8,
    pub assist: u8,
    /// Omitted when unknown, so an upload keeps the level set in the optimizer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub potential: Option<u8>,
    pub id: String,
}

#[derive(Debug, Serialize)]
pub struct ZodWengine {
    pub key: String,
    pub level: u8,
    pub modification: u8,
    pub phase: u8,
    pub location: String,
    pub lock: bool,
    pub id: String,
    /// Read from the game id for the desktop summary; not part of the ZOD format.
    #[serde(skip)]
    pub rarity: Option<Rarity>,
}

impl From<LiveDisc> for ZodDisc {
    fn from(disc: LiveDisc) -> Self {
        Self {
            set_key: disc.set_key,
            slot_key: disc.slot_key,
            level: disc.level,
            rarity: disc.rarity,
            main_stat_key: disc.main_stat_key,
            location: disc.location,
            lock: disc.lock.unwrap_or(false),
            trash: disc.trash.unwrap_or(false),
            substats: disc.substats,
        }
    }
}

impl From<LiveWengine> for ZodWengine {
    fn from(engine: LiveWengine) -> Self {
        Self {
            id: engine.id.replacen("wengine:", "zzz_wengine_", 1),
            key: engine.key,
            level: engine.level,
            modification: engine.modification,
            phase: engine.phase,
            location: engine.location,
            lock: engine.lock.unwrap_or(false),
            rarity: None,
        }
    }
}

impl From<LiveAgent> for ZodCharacter {
    fn from(agent: LiveAgent) -> Self {
        Self {
            equipped_engine: String::new(),
            id: agent.id,
            key: agent.key,
            specialty: agent.specialty,
            level: agent.level,
            promotion: agent.promotion,
            mindscape: agent.mindscape,
            core: agent.core,
            basic: agent.basic,
            special: agent.special,
            dodge: agent.dodge,
            chain: agent.chain,
            assist: agent.assist,
            potential: agent.potential,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Zood {
    pub format: &'static str,
    pub version: u8,
    pub source: String,
    pub characters: Vec<ZodCharacter>,
    pub discs: Vec<ZodDisc>,
    pub wengines: Vec<ZodWengine>,
    /// Not part of the ZOD format: importers that don't know it ignore it.
    #[serde(rename = "accountData", skip_serializing_if = "Option::is_none")]
    pub account_data: Option<AccountData>,
}

impl Zood {
    pub fn new(
        source: &str,
        characters: Vec<ZodCharacter>,
        discs: Vec<ZodDisc>,
        wengines: Vec<ZodWengine>,
    ) -> Self {
        Self {
            format: "ZOD",
            version: 1,
            source: source.into(),
            characters,
            discs,
            wengines,
            account_data: None,
        }
    }

    /// Nothing worth writing: every section is absent, empty, or fully skipped.
    pub fn is_empty(&self) -> bool {
        self.discs.is_empty() && self.characters.is_empty() && self.wengines.is_empty()
    }
}
