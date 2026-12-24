//! Validated Zenless Optimizer export. Protocol extraction has no optimizer dependencies.
mod contract;
use crate::assets::{IdMaps, Specialty};
use crate::data::{AgentInfo, DiscInfo, WeaponInfo};
use crate::inventory::{Inventory, PerSection, Section};
pub use contract::{MAX_LEVEL, Rarity, Slot, Stat};
use contract::{Skill, bounded, disc_stats, level_and_promotion};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Substat {
    pub key: Stat,
    pub upgrades: u8,
}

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
    pub specialty: crate::assets::Specialty,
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

#[derive(Debug, Serialize)]
pub struct Zood {
    pub format: &'static str,
    pub version: u8,
    pub source: String,
    pub characters: Vec<ZodCharacter>,
    pub discs: Vec<ZodDisc>,
    pub wengines: Vec<ZodWengine>,
}

impl Zood {
    /// Nothing worth writing: every section is absent, empty, or fully skipped.
    pub fn is_empty(&self) -> bool {
        self.discs.is_empty() && self.characters.is_empty() && self.wengines.is_empty()
    }

    /// What the exported items are made of, for the desktop summary.
    pub fn breakdown(&self) -> Breakdown {
        let mut discs = RarityCounts::default();
        for disc in &self.discs {
            discs.add(disc.rarity);
        }
        // One W-Engine of unknown rank would make the split disagree with the
        // exported total, so the split is then left out altogether.
        let wengines =
            self.wengines
                .iter()
                .try_fold(RarityCounts::default(), |mut counts, engine| {
                    counts.add(engine.rarity?);
                    Some(counts)
                });
        Breakdown {
            discs,
            wengines,
            agents_at_max_level: self
                .characters
                .iter()
                .filter(|agent| u32::from(agent.level) == contract::MAX_LEVEL)
                .count(),
        }
    }
}

/// How many exported items hold each rank.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RarityCounts {
    pub s: usize,
    pub a: usize,
    pub b: usize,
}

impl RarityCounts {
    fn add(&mut self, rarity: Rarity) {
        match rarity {
            Rarity::S => self.s += 1,
            Rarity::A => self.a += 1,
            Rarity::B => self.b += 1,
        }
    }
}

/// A read-only summary of a saved export. The bundled game data carries no
/// agent rank, so agents report how many reached the level cap instead.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Breakdown {
    pub discs: RarityCounts,
    /// `None` when a W-Engine's rank could not be read from its id.
    pub wengines: Option<RarityCounts>,
    pub agents_at_max_level: usize,
}

/// Items left out of the export, and why (unknown ids, bad stats...).
#[derive(Debug, Default)]
pub struct ExportReport {
    pub skipped: PerSection<usize>,
    pub messages: Vec<String>,
}

impl ExportReport {
    /// Convert every item of one section, recording those that fail validation.
    fn convert<'a, T: 'a, U>(
        &mut self,
        section: Section,
        items: impl IntoIterator<Item = (&'a u32, &'a T)>,
        mut convert: impl FnMut(&'a T) -> Result<U, String>,
    ) -> Vec<U> {
        let mut converted = Vec::new();
        for (id, item) in items {
            match convert(item) {
                Ok(item) => converted.push(item),
                Err(error) => {
                    self.skipped[section] += 1;
                    self.messages
                        .push(format!("{} {id} skipped: {error}", section.singular()));
                }
            }
        }
        converted
    }
}

/// Validated Drive Disc ready for live sync or ZOD export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedDisc {
    pub uid: u32,
    pub set_key: String,
    pub slot_key: Slot,
    pub level: u8,
    pub rarity: Rarity,
    pub main_stat_key: Stat,
    pub location: String,
    pub lock: Option<bool>,
    pub trash: Option<bool>,
    pub substats: Vec<Substat>,
}

impl ValidatedDisc {
    #[must_use]
    pub fn live_id(&self) -> String {
        format!("disc:{}", self.uid)
    }

    fn into_zod(self) -> ZodDisc {
        ZodDisc {
            set_key: self.set_key,
            slot_key: self.slot_key,
            level: self.level,
            rarity: self.rarity,
            main_stat_key: self.main_stat_key,
            location: self.location,
            lock: self.lock.unwrap_or(false),
            trash: self.trash.unwrap_or(false),
            substats: self.substats,
        }
    }
}

/// Validated W-Engine ready for live sync or ZOD export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedWengine {
    pub uid: u32,
    pub key: String,
    pub level: u8,
    pub modification: u8,
    pub phase: u8,
    pub location: String,
    pub lock: Option<bool>,
    pub rarity: Option<Rarity>,
}

impl ValidatedWengine {
    #[must_use]
    pub fn live_id(&self) -> String {
        format!("wengine:{}", self.uid)
    }

    fn into_zod(self) -> ZodWengine {
        let id = format!("zzz_wengine_{}", self.uid);
        ZodWengine {
            key: self.key,
            level: self.level,
            modification: self.modification,
            phase: self.phase,
            location: self.location,
            lock: self.lock.unwrap_or(false),
            id,
            rarity: self.rarity,
        }
    }
}

/// Validated Agent ready for live sync or ZOD export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedAgent {
    pub game_id: u32,
    pub id: String,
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
    pub potential: Option<u8>,
}

impl ValidatedAgent {
    fn into_zod(self) -> ZodCharacter {
        ZodCharacter {
            equipped_engine: String::new(),
            key: self.key,
            specialty: self.specialty,
            level: self.level,
            mindscape: self.mindscape,
            promotion: self.promotion,
            core: self.core,
            dodge: self.dodge,
            basic: self.basic,
            chain: self.chain,
            special: self.special,
            assist: self.assist,
            potential: self.potential,
            id: self.id,
        }
    }
}

/// A complete, cross-checked inventory snapshot with zero skipped items.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ValidatedInventory {
    pub agents: BTreeMap<u32, ValidatedAgent>,
    pub discs: BTreeMap<u32, ValidatedDisc>,
    pub wengines: BTreeMap<u32, ValidatedWengine>,
}

/// Item-level changes between two consecutive [`ValidatedInventory`] snapshots.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InventoryDelta {
    pub upserted_discs: Vec<ValidatedDisc>,
    pub removed_discs: Vec<u32>,
    pub upserted_wengines: Vec<ValidatedWengine>,
    pub removed_wengines: Vec<u32>,
    pub upserted_agents: Vec<ValidatedAgent>,
    pub removed_agents: Vec<String>,
}

impl InventoryDelta {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.upserted_discs.is_empty()
            && self.removed_discs.is_empty()
            && self.upserted_wengines.is_empty()
            && self.removed_wengines.is_empty()
            && self.upserted_agents.is_empty()
            && self.removed_agents.is_empty()
    }
}

impl ValidatedInventory {
    /// Convert this validated snapshot into a ZOD export (`lock`/`trash`
    /// fall back to ZOD's required scalar defaults only at serialization time).
    #[must_use]
    pub fn to_zood(&self, source: &str) -> Zood {
        Zood {
            format: "ZOD",
            version: 1,
            source: source.into(),
            characters: self
                .agents
                .values()
                .cloned()
                .map(ValidatedAgent::into_zod)
                .collect(),
            discs: self
                .discs
                .values()
                .cloned()
                .map(ValidatedDisc::into_zod)
                .collect(),
            wengines: self
                .wengines
                .values()
                .cloned()
                .map(ValidatedWengine::into_zod)
                .collect(),
        }
    }

    /// Compute the minimal item-level delta from `self` to `next`.
    #[must_use]
    pub fn diff(&self, next: &Self) -> InventoryDelta {
        InventoryDelta {
            upserted_discs: diff_upserts(&self.discs, &next.discs),
            removed_discs: self
                .discs
                .keys()
                .filter(|uid| !next.discs.contains_key(uid))
                .copied()
                .collect(),
            upserted_wengines: diff_upserts(&self.wengines, &next.wengines),
            removed_wengines: self
                .wengines
                .keys()
                .filter(|uid| !next.wengines.contains_key(uid))
                .copied()
                .collect(),
            upserted_agents: diff_upserts(&self.agents, &next.agents),
            removed_agents: self
                .agents
                .iter()
                .filter(|(id, _)| !next.agents.contains_key(id))
                .map(|(_, agent)| agent.id.clone())
                .collect(),
        }
    }
}

fn diff_upserts<T: Clone + PartialEq>(prev: &BTreeMap<u32, T>, next: &BTreeMap<u32, T>) -> Vec<T> {
    next.iter()
        .filter(|(id, item)| prev.get(id) != Some(*item))
        .map(|(_, item)| item.clone())
        .collect()
}

/// Something in the game that the embedded item data has no entry for, named by
/// the game id that a newer version has to add.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum UnknownItem {
    Agent(u32),
    Wengine(u32),
    DiscSet(u32),
}

impl fmt::Display for UnknownItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Agent(id) => write!(f, "Agent {id}"),
            Self::Wengine(id) => write!(f, "W-Engine {id}"),
            Self::DiscSet(id) => write!(f, "Drive Disc set {id}"),
        }
    }
}

/// Every unknown item of one inventory, each listed once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownItems(BTreeSet<UnknownItem>);

impl UnknownItems {
    /// How many items are named before the rest are only counted.
    const NAMED: usize = 3;

    /// `None` when there are no items at all.
    pub fn new(items: impl IntoIterator<Item = UnknownItem>) -> Option<Self> {
        let items: BTreeSet<_> = items.into_iter().collect();
        (!items.is_empty()).then_some(Self(items))
    }

    /// The items missing from `maps`. An id outside the game's own numbering
    /// is damaged data, not a new item, and is left to the item checks.
    fn find(
        agents: &BTreeMap<u32, AgentInfo>,
        discs: &BTreeMap<u32, DiscInfo>,
        wengines: &BTreeMap<u32, WeaponInfo>,
        maps: &IdMaps,
    ) -> Option<Self> {
        let agents = agents
            .values()
            .filter(|agent| {
                !maps.characters.contains_key(&agent.id) && (1000..=9999).contains(&agent.id)
            })
            .map(|agent| UnknownItem::Agent(agent.id));
        let wengines = wengines
            .values()
            .filter(|engine| {
                !maps.wengines.contains_key(&engine.id) && Rarity::of_wengine(engine.id).is_some()
            })
            .map(|engine| UnknownItem::Wengine(engine.id));
        let disc_sets = discs
            .values()
            .filter(|disc| {
                !maps.disc_sets.contains_key(&disc.set_id())
                    && Rarity::from_game(disc.rarity()).is_ok()
                    && Slot::from_game(disc.slot()).is_ok()
            })
            .map(|disc| UnknownItem::DiscSet(disc.set_id()));
        Self::new(agents.chain(wengines).chain(disc_sets))
    }
}

/// "Agent 1671, W-Engine 14167 and Drive Disc set 34500", or the first few and
/// "4 more items".
impl fmt::Display for UnknownItems {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut names: Vec<_> = self
            .0
            .iter()
            .take(Self::NAMED)
            .map(ToString::to_string)
            .collect();
        match self.0.len() - names.len() {
            0 => {}
            1 => names.push("1 more item".into()),
            more => names.push(format!("{more} more items")),
        }
        match names.split_last() {
            Some((last, [])) => f.write_str(last),
            Some((last, rest)) => write!(f, "{} and {last}", rest.join(", ")),
            None => Ok(()),
        }
    }
}

/// Strict live-import validation failure.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ValidationError {
    /// The game is newer than the embedded item data; only an update helps.
    #[error("{}", crate::update_notice::cause(.0))]
    UnknownItems(UnknownItems),
    #[error("missing {} section", .0.plural())]
    MissingSection(Section),
    #[error("invalid {} {id}: {detail}", .section.singular())]
    InvalidItem {
        section: Section,
        id: u32,
        detail: String,
    },
    #[error("Agent {agent_id} references missing W-Engine {weapon_uid}")]
    MissingEquippedWengine { agent_id: u32, weapon_uid: u32 },
    #[error("Agent {agent_id} references missing Drive Disc {disc_uid}")]
    MissingEquippedDisc { agent_id: u32, disc_uid: u32 },
    #[error("W-Engine {weapon_uid} is equipped on multiple agents")]
    DuplicateEquippedWengine { weapon_uid: u32 },
    #[error("Drive Disc {disc_uid} is equipped more than once")]
    DuplicateEquippedDisc { disc_uid: u32 },
    #[error("Agent {agent_id} has multiple Drive Discs in slot {slot:?}")]
    DuplicateDiscSlot { agent_id: u32, slot: Slot },
    #[error("duplicate character key {key:?} across agent IDs")]
    DuplicateAgentKey { key: String },
}

/// Validate that all 3 sections are present, every item matches the optimizer
/// contract with zero skips, and all equipment references/slots are consistent.
/// Unknown items are reported before any other problem, because no fresh login
/// can get past them.
pub fn validate_inventory(
    inventory: &Inventory,
    maps: &IdMaps,
) -> Result<ValidatedInventory, ValidationError> {
    let raw_discs = inventory
        .discs
        .as_ref()
        .ok_or(ValidationError::MissingSection(Section::Discs))?;
    let raw_agents = inventory
        .agents
        .as_ref()
        .ok_or(ValidationError::MissingSection(Section::Agents))?;
    let raw_wengines = inventory
        .wengines
        .as_ref()
        .ok_or(ValidationError::MissingSection(Section::Wengines))?;
    if let Some(unknown) = UnknownItems::find(raw_agents, raw_discs, raw_wengines, maps) {
        return Err(ValidationError::UnknownItems(unknown));
    }

    let mut agents = BTreeMap::new();
    let mut seen_keys = BTreeSet::new();
    let mut disc_locations = HashMap::new();
    let mut engine_locations = HashMap::new();

    for (&map_id, agent) in raw_agents {
        if map_id != agent.id {
            return Err(ValidationError::InvalidItem {
                section: Section::Agents,
                id: map_id,
                detail: "agent id mismatch".into(),
            });
        }
        let validated =
            validate_character(agent, maps).map_err(|detail| ValidationError::InvalidItem {
                section: Section::Agents,
                id: agent.id,
                detail,
            })?;
        if !seen_keys.insert(validated.key.clone()) {
            return Err(ValidationError::DuplicateAgentKey { key: validated.key });
        }
        if agent.weapon_uid != 0 {
            if !raw_wengines.contains_key(&agent.weapon_uid) {
                return Err(ValidationError::MissingEquippedWengine {
                    agent_id: agent.id,
                    weapon_uid: agent.weapon_uid,
                });
            }
            if engine_locations
                .insert(agent.weapon_uid, validated.key.clone())
                .is_some()
            {
                return Err(ValidationError::DuplicateEquippedWengine {
                    weapon_uid: agent.weapon_uid,
                });
            }
        }
        let mut slots_used = BTreeSet::new();
        for equip in &agent.dressed_equips {
            if equip.uid == 0 {
                return Err(ValidationError::MissingEquippedDisc {
                    agent_id: agent.id,
                    disc_uid: 0,
                });
            }
            let Some(raw_disc) = raw_discs.get(&equip.uid) else {
                return Err(ValidationError::MissingEquippedDisc {
                    agent_id: agent.id,
                    disc_uid: equip.uid,
                });
            };
            if disc_locations
                .insert(equip.uid, validated.key.clone())
                .is_some()
            {
                return Err(ValidationError::DuplicateEquippedDisc {
                    disc_uid: equip.uid,
                });
            }
            let slot = Slot::from_game(raw_disc.slot()).map_err(|detail| {
                ValidationError::InvalidItem {
                    section: Section::Discs,
                    id: raw_disc.uid,
                    detail,
                }
            })?;
            if !slots_used.insert(slot) {
                return Err(ValidationError::DuplicateDiscSlot {
                    agent_id: agent.id,
                    slot,
                });
            }
        }
        agents.insert(agent.id, validated);
    }

    let mut discs = BTreeMap::new();
    for (&map_uid, disc) in raw_discs {
        if map_uid != disc.uid {
            return Err(ValidationError::InvalidItem {
                section: Section::Discs,
                id: map_uid,
                detail: "disc uid mismatch".into(),
            });
        }
        let location = disc_locations.get(&disc.uid).cloned().unwrap_or_default();
        let validated =
            validate_disc(disc, maps, location).map_err(|detail| ValidationError::InvalidItem {
                section: Section::Discs,
                id: disc.uid,
                detail,
            })?;
        discs.insert(disc.uid, validated);
    }

    let mut wengines = BTreeMap::new();
    for (&map_uid, engine) in raw_wengines {
        if map_uid != engine.uid {
            return Err(ValidationError::InvalidItem {
                section: Section::Wengines,
                id: map_uid,
                detail: "W-Engine uid mismatch".into(),
            });
        }
        let location = engine_locations
            .get(&engine.uid)
            .cloned()
            .unwrap_or_default();
        let validated = validate_wengine(engine, maps, location).map_err(|detail| {
            ValidationError::InvalidItem {
                section: Section::Wengines,
                id: engine.uid,
                detail,
            }
        })?;
        wengines.insert(engine.uid, validated);
    }

    Ok(ValidatedInventory {
        agents,
        discs,
        wengines,
    })
}

pub fn build_zood(inventory: &Inventory, maps: &IdMaps, source: &str) -> (Zood, ExportReport) {
    let mut report = ExportReport::default();
    // Agents first: they decide where discs and W-Engines are equipped.
    let mut disc_locations = HashMap::new();
    let mut engine_locations = HashMap::new();
    let characters = report.convert(
        Section::Agents,
        inventory.agents.iter().flatten(),
        |agent| {
            let character = character(agent, maps)?;
            for equip in &agent.dressed_equips {
                disc_locations.insert(equip.uid, character.key.clone());
            }
            if agent.weapon_uid != 0 {
                engine_locations.insert(agent.weapon_uid, character.key.clone());
            }
            Ok(character)
        },
    );
    let location =
        |locations: &HashMap<u32, String>, uid| locations.get(&uid).cloned().unwrap_or_default();
    let discs = report.convert(Section::Discs, inventory.discs.iter().flatten(), |disc| {
        drive_disc(disc, maps, location(&disc_locations, disc.uid))
    });
    let wengines = report.convert(
        Section::Wengines,
        inventory.wengines.iter().flatten(),
        |engine| wengine(engine, maps, location(&engine_locations, engine.uid)),
    );
    (
        Zood {
            format: "ZOD",
            version: 1,
            source: source.into(),
            characters,
            discs,
            wengines,
        },
        report,
    )
}

fn validate_character(agent: &AgentInfo, maps: &IdMaps) -> Result<ValidatedAgent, String> {
    let metadata = maps
        .characters
        .get(&agent.id)
        .ok_or("unknown character metadata")?;
    let (level, promotion) = level_and_promotion(agent.level, agent.promotion.max(1) - 1)?;
    Ok(ValidatedAgent {
        game_id: agent.id,
        id: metadata.key.clone(),
        key: metadata.key.clone(),
        specialty: metadata.specialty,
        level,
        promotion,
        mindscape: bounded("mindscape", agent.mindscape, 0, 6)?,
        core: Skill::Core.level(agent)?,
        dodge: Skill::Dodge.level(agent)?,
        basic: Skill::Basic.level(agent)?,
        chain: Skill::Chain.level(agent)?,
        special: Skill::Special.level(agent)?,
        assist: Skill::Assist.level(agent)?,
        potential: agent.potential,
    })
}

fn character(agent: &AgentInfo, maps: &IdMaps) -> Result<ZodCharacter, String> {
    validate_character(agent, maps).map(ValidatedAgent::into_zod)
}

fn validate_disc(
    disc: &DiscInfo,
    maps: &IdMaps,
    location: String,
) -> Result<ValidatedDisc, String> {
    let set_key = maps
        .disc_sets
        .get(&disc.set_id())
        .ok_or("unknown disc set")?;
    let rarity = Rarity::from_game(disc.rarity())?;
    let slot_key = Slot::from_game(disc.slot())?;
    let stats = disc_stats(disc, rarity, slot_key)?;
    Ok(ValidatedDisc {
        uid: disc.uid,
        set_key: set_key.clone(),
        slot_key,
        level: stats.level,
        rarity,
        main_stat_key: stats.main,
        location,
        lock: disc.lock,
        trash: disc.trash,
        substats: stats.substats,
    })
}

fn drive_disc(disc: &DiscInfo, maps: &IdMaps, location: String) -> Result<ZodDisc, String> {
    validate_disc(disc, maps, location).map(ValidatedDisc::into_zod)
}

fn validate_wengine(
    engine: &WeaponInfo,
    maps: &IdMaps,
    location: String,
) -> Result<ValidatedWengine, String> {
    let key = maps.wengines.get(&engine.id).ok_or("unknown W-Engine")?;
    let (level, modification) = level_and_promotion(engine.level, engine.modification)?;
    Ok(ValidatedWengine {
        uid: engine.uid,
        key: key.clone(),
        level,
        modification,
        phase: bounded("phase", engine.phase.max(1), 1, 5)?,
        location,
        lock: engine.lock,
        rarity: Rarity::of_wengine(engine.id),
    })
}

fn wengine(engine: &WeaponInfo, maps: &IdMaps, location: String) -> Result<ZodWengine, String> {
    validate_wengine(engine, maps, location).map(ValidatedWengine::into_zod)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{AgentSkill, DiscStat, DressedEquip};
    fn build_zood(
        agents: &[AgentInfo],
        discs: &[DiscInfo],
        wengines: &[WeaponInfo],
        maps: &IdMaps,
        source: &str,
    ) -> (Zood, ExportReport) {
        use crate::inventory::InventoryEvent;
        let mut inventory = Inventory::default();
        inventory.apply(InventoryEvent::Agents(agents.to_vec()));
        inventory.apply(InventoryEvent::Discs(discs.to_vec()));
        inventory.apply(InventoryEvent::Wengines(wengines.to_vec()));
        super::build_zood(&inventory, maps, source)
    }

    fn agent(id: u32, weapon_uid: u32, disc_uids: &[u32]) -> AgentInfo {
        AgentInfo {
            id,
            level: 60,
            promotion: 6,
            weapon_uid,
            mindscape: 3,
            potential: None,
            skills: (0..6)
                .map(|i| AgentSkill {
                    skill_type: [0, 1, 2, 3, 5, 6][i as usize],
                    level: i + 1,
                })
                .collect(),
            dressed_equips: disc_uids
                .iter()
                .map(|uid| DressedEquip { uid: *uid })
                .collect(),
        }
    }

    fn disc(uid: u32, id: u32, main: u32, subs: &[(u32, u32)]) -> DiscInfo {
        DiscInfo {
            lock: None,
            trash: None,
            uid,
            id,
            level: 15,
            main_stat: DiscStat {
                key: main,
                add_value: 0,
            },
            sub_stats: subs
                .iter()
                .map(|(k, v)| DiscStat {
                    key: *k,
                    add_value: *v,
                })
                .collect(),
        }
    }

    #[test]
    fn builds_full_export() {
        let maps = IdMaps::get();
        let agents = vec![agent(1021, 55, &[100, 101])];
        let discs = vec![disc(
            100,
            31041,
            11103,
            &[(20103, 2), (12102, 1), (13103, 2), (13102, 3)],
        )];
        let wengines = vec![WeaponInfo {
            lock: None,
            id: 12001,
            uid: 55,
            level: 60,
            phase: 5,
            modification: 5,
        }];

        let (zood, report) = build_zood(&agents, &discs, &wengines, maps, "zzz-fetcher");
        assert!(report.messages.is_empty(), "{:?}", report.messages);

        let char_ = &zood.characters;
        assert_eq!(char_.len(), 1);
        assert_eq!(char_[0].key, "Nekomata");
        assert_eq!(serde_json::to_value(char_[0].specialty).unwrap(), "attack");
        assert_eq!(char_[0].promotion, 5); // game 6 -> optimizer 5
        assert_eq!(char_[0].core, 4); // skill(4)=5 -> 5-1

        let d = &zood.discs;
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].set_key, "WoodpeckerElectro");
        assert!(matches!(d[0].slot_key, Slot::One));
        assert_eq!(d[0].rarity, Rarity::S);
        assert_eq!(d[0].main_stat_key, Stat::Hp);
        assert_eq!(d[0].location, "Nekomata");
        assert_eq!(d[0].substats.len(), 4);

        let w = &zood.wengines;
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].key, "LunarPleniluna");
        assert_eq!(w[0].location, "Nekomata");
        assert_eq!(w[0].id, "zzz_wengine_55");

        // Serializes with the ZOD envelope.
        let json = serde_json::to_string(&zood).unwrap();
        assert!(json.starts_with(r#"{"format":"ZOD","version":1,"source":"zzz-fetcher""#));
    }

    #[test]
    fn breakdown_summarizes_the_export_without_changing_it() {
        let maps = IdMaps::get();
        let mut below_cap = agent(1011, 0, &[]);
        below_cap.level = 55;
        let agents = vec![agent(1021, 55, &[100]), below_cap];
        let discs = vec![disc(
            100,
            31041,
            11103,
            &[(20103, 2), (12102, 1), (13103, 2), (13102, 3)],
        )];
        let engine = |id, uid| WeaponInfo {
            lock: None,
            id,
            uid,
            level: 60,
            phase: 1,
            modification: 5,
        };
        let wengines = vec![engine(12001, 55), engine(13009, 56), engine(14116, 57)];

        let (zood, report) = build_zood(&agents, &discs, &wengines, maps, "test");
        assert!(report.messages.is_empty(), "{:?}", report.messages);
        let one = |s, a, b| RarityCounts { s, a, b };
        assert_eq!(
            zood.breakdown(),
            Breakdown {
                discs: one(1, 0, 0),
                wengines: Some(one(1, 1, 1)),
                agents_at_max_level: 1,
            }
        );
        // The rank is for the window only; the optimizer never sees it.
        let json = serde_json::to_value(&zood).unwrap();
        assert!(json["wengines"][0].get("rarity").is_none());

        // Every bundled W-Engine id follows the rank scheme the split relies on.
        assert!(
            maps.wengines
                .keys()
                .all(|id| Rarity::of_wengine(*id).is_some())
        );
        assert_eq!(Rarity::of_wengine(15001), None);
    }

    #[test]
    fn unknown_ids_are_skipped_with_warnings() {
        let maps = IdMaps::get();
        let agents = vec![agent(9999, 0, &[])];
        let discs = vec![disc(1, 39999, 12103, &[]), disc(2, 31041, 99999, &[])];
        let wengines = vec![WeaponInfo {
            lock: None,
            id: 99999,
            uid: 1,
            level: 1,
            phase: 1,
            modification: 0,
        }];

        let (zood, report) = build_zood(&agents, &discs, &wengines, maps, "test");
        assert_eq!(report.skipped.agents, 1);
        assert_eq!(report.skipped.discs, 2); // unknown set + unknown main stat
        assert_eq!(report.skipped.wengines, 1);
        assert_eq!(report.messages.len(), 4);
        assert!(report.messages[0].contains("Agent 9999 skipped: unknown character metadata"));
        assert!(zood.is_empty());
        assert!(zood.characters.is_empty());
        assert!(zood.discs.is_empty());
        assert!(zood.wengines.is_empty());
    }

    #[test]
    fn invalid_disc_is_reported_without_silently_repairing_stats() {
        let maps = IdMaps::get();
        let (export, report) = build_zood(
            &[],
            &[disc(1, 31041, 12103, &[(12103, 3)])],
            &[],
            maps,
            "test",
        );
        assert!(export.discs.is_empty());
        assert_eq!(report.skipped.discs, 1);
    }

    #[test]
    fn json_roundtrip_shape() {
        let maps = IdMaps::get();
        let (zood, _) = build_zood(&[], &[], &[], maps, "zzz-fetcher");
        let v: serde_json::Value = serde_json::to_value(&zood).unwrap();
        assert_eq!(v["format"], "ZOD");
        assert_eq!(v["version"], 1);
        assert_eq!(v["source"], "zzz-fetcher");
        assert!(v["characters"].is_array());
        assert!(v["discs"].is_array());
        assert!(v["wengines"].is_array());
    }

    #[test]
    fn new_wengines_use_optimizer_minimum_level_and_phase() {
        let maps = IdMaps::get();
        let weapon = WeaponInfo {
            id: 12001,
            uid: 55,
            ..Default::default()
        };
        let (zod, report) = build_zood(&[], &[], &[weapon], maps, "test");
        assert!(report.messages.is_empty());
        let weapon = &zod.wengines[0];
        assert_eq!(weapon.level, 1);
        assert_eq!(weapon.phase, 1);
        assert_eq!(weapon.modification, 0);
    }

    #[test]
    fn skill_mapping_uses_identifiers_and_rejects_missing_skills() {
        let mut agent = agent(1021, 0, &[]);
        agent.skills.reverse();
        let expected = character(&agent, IdMaps::get()).unwrap();
        assert_eq!(
            (
                expected.basic,
                expected.special,
                expected.dodge,
                expected.chain,
                expected.core,
                expected.assist
            ),
            (1, 2, 3, 4, 4, 6)
        );
        agent.skills.pop();
        assert!(character(&agent, IdMaps::get()).is_err());
    }

    fn full_inventory(
        agents: Vec<AgentInfo>,
        discs: Vec<DiscInfo>,
        wengines: Vec<WeaponInfo>,
    ) -> Inventory {
        use crate::inventory::InventoryEvent;
        let mut inventory = Inventory::default();
        inventory.apply(InventoryEvent::Agents(agents));
        inventory.apply(InventoryEvent::Discs(discs));
        inventory.apply(InventoryEvent::Wengines(wengines));
        inventory
    }

    fn valid_disc(uid: u32, slot: u32) -> DiscInfo {
        let main = match slot {
            1 => 11103,
            2 => 12103,
            3 => 13103,
            _ => 11102,
        };
        disc(
            uid,
            31040 + slot,
            main,
            &[(20103, 2), (21103, 1), (12102, 2), (13102, 3)],
        )
    }

    fn valid_wengine(uid: u32) -> WeaponInfo {
        WeaponInfo {
            lock: None,
            id: 12001,
            uid,
            level: 60,
            phase: 5,
            modification: 5,
        }
    }

    #[test]
    fn validate_inventory_enforces_completeness_items_references_and_uniqueness() {
        let maps = IdMaps::get();

        // Missing section fails; empty Some(empty) passes.
        let missing = Inventory::default();
        assert!(matches!(
            validate_inventory(&missing, maps),
            Err(ValidationError::MissingSection(_))
        ));
        let empty = full_inventory(vec![], vec![], vec![]);
        let validated_empty = validate_inventory(&empty, maps).unwrap();
        assert!(validated_empty.agents.is_empty());
        assert!(validated_empty.discs.is_empty());
        assert!(validated_empty.wengines.is_empty());

        // Invalid item fails strictly (zero skipped items allowed).
        let mut bad_agent = agent(1021, 0, &[]);
        bad_agent.level = 61;
        let bad_item = full_inventory(vec![bad_agent], vec![], vec![]);
        assert!(matches!(
            validate_inventory(&bad_item, maps),
            Err(ValidationError::InvalidItem {
                section: Section::Agents,
                id: 1021,
                ..
            })
        ));

        // Missing equipped weapon fails.
        let missing_wep = full_inventory(vec![agent(1021, 55, &[])], vec![], vec![]);
        assert_eq!(
            validate_inventory(&missing_wep, maps),
            Err(ValidationError::MissingEquippedWengine {
                agent_id: 1021,
                weapon_uid: 55
            })
        );

        // Missing equipped disc fails.
        let missing_disc = full_inventory(vec![agent(1021, 0, &[100])], vec![], vec![]);
        assert_eq!(
            validate_inventory(&missing_disc, maps),
            Err(ValidationError::MissingEquippedDisc {
                agent_id: 1021,
                disc_uid: 100
            })
        );

        // Duplicate weapon equipped across two agents fails.
        let dup_wep = full_inventory(
            vec![agent(1011, 55, &[]), agent(1021, 55, &[])],
            vec![],
            vec![valid_wengine(55)],
        );
        assert_eq!(
            validate_inventory(&dup_wep, maps),
            Err(ValidationError::DuplicateEquippedWengine { weapon_uid: 55 })
        );

        // Duplicate disc equipped across two agents fails.
        let dup_disc = full_inventory(
            vec![agent(1011, 0, &[100]), agent(1021, 0, &[100])],
            vec![valid_disc(100, 1)],
            vec![],
        );
        assert_eq!(
            validate_inventory(&dup_disc, maps),
            Err(ValidationError::DuplicateEquippedDisc { disc_uid: 100 })
        );

        // Duplicate disc slot on one agent fails.
        let dup_slot = full_inventory(
            vec![agent(1021, 0, &[100, 101])],
            vec![valid_disc(100, 1), valid_disc(101, 1)],
            vec![],
        );
        assert_eq!(
            validate_inventory(&dup_slot, maps),
            Err(ValidationError::DuplicateDiscSlot {
                agent_id: 1021,
                slot: Slot::One
            })
        );
    }

    #[test]
    fn unknown_items_are_all_named_once_ahead_of_other_errors_and_shortened() {
        let maps = IdMaps::get();
        let error = |agents, discs, wengines| {
            validate_inventory(&full_inventory(agents, discs, wengines), maps)
                .unwrap_err()
                .to_string()
        };
        let new_disc = |uid, id| DiscInfo {
            id,
            ..valid_disc(uid, 1)
        };
        let new_wengine = |uid, id| WeaponInfo {
            id,
            ..valid_wengine(uid)
        };

        // Discs and W-Engines are named by set or model, not by the copy's
        // uid. The missing W-Engine 77 would otherwise be reported first.
        assert_eq!(
            error(
                vec![agent(1021, 77, &[]), agent(9999, 0, &[])],
                vec![new_disc(1, 39941), new_disc(2, 39951)],
                vec![new_wengine(5, 14999), new_wengine(6, 14999)],
            ),
            "This version of ZZZ-Fetcher doesn't know Agent 9999, W-Engine 14999 and Drive Disc set 39900 yet"
        );
        assert_eq!(
            error(vec![agent(9999, 0, &[])], vec![], vec![]),
            "This version of ZZZ-Fetcher doesn't know Agent 9999 yet"
        );
        let many = |count| (0..count).map(|n| agent(9990 + n, 0, &[])).collect();
        assert!(
            error(many(4), vec![], vec![])
                .contains("Agent 9990, Agent 9991, Agent 9992 and 1 more item yet")
        );
        assert!(
            error(many(8), vec![], vec![])
                .contains("Agent 9990, Agent 9991, Agent 9992 and 5 more items yet")
        );

        // An id outside the game's numbering is damage, not a new item: a disc
        // with an impossible rarity or slot, a W-Engine without a rank, or an
        // Agent id of the wrong length.
        for (section, damaged) in [
            (
                Section::Discs,
                full_inventory(vec![], vec![new_disc(1, 39999)], vec![]),
            ),
            (
                Section::Discs,
                full_inventory(vec![], vec![new_disc(1, 39940)], vec![]),
            ),
            (
                Section::Wengines,
                full_inventory(vec![], vec![], vec![new_wengine(1, 99)]),
            ),
            (
                Section::Agents,
                full_inventory(vec![agent(99_999, 0, &[])], vec![], vec![]),
            ),
        ] {
            let error = validate_inventory(&damaged, maps).unwrap_err();
            assert!(
                matches!(&error, ValidationError::InvalidItem { section: found, .. } if *found == section),
                "{error}"
            );
        }
    }

    #[test]
    fn validated_inventory_keeps_unknown_flags_none_matches_build_zood_and_diffs() {
        let maps = IdMaps::get();
        let inv1 = full_inventory(
            vec![agent(1011, 0, &[]), agent(1021, 55, &[100])],
            vec![valid_disc(100, 1), valid_disc(101, 2)],
            vec![valid_wengine(55)],
        );
        let val1 = validate_inventory(&inv1, maps).unwrap();

        assert_eq!(val1.discs[&100].lock, None);
        assert_eq!(val1.discs[&100].trash, None);
        assert_eq!(val1.discs[&100].location, "Nekomata");
        assert_eq!(val1.discs[&101].location, "");
        assert_eq!(val1.discs[&100].live_id(), "disc:100");
        assert_eq!(val1.wengines[&55].lock, None);
        assert_eq!(val1.wengines[&55].live_id(), "wengine:55");
        assert_eq!(val1.agents[&1021].potential, None);
        assert_eq!(val1.agents[&1021].id, "Nekomata");

        // to_zood produces the exact same JSON as build_zood.
        let (expected_zood, report) = super::build_zood(&inv1, maps, "test-source");
        assert!(report.messages.is_empty());
        assert_eq!(
            serde_json::to_value(val1.to_zood("test-source")).unwrap(),
            serde_json::to_value(expected_zood).unwrap()
        );

        // Identical diff is empty.
        assert!(val1.diff(&val1).is_empty());

        // Swap disc 100 from Nekomata to Anby, upgrade disc 101 level, unequip weapon 55, remove disc 101 -> check diff.
        let mut nekomata = agent(1021, 0, &[]);
        nekomata.level = 60;
        let mut anby = agent(1011, 0, &[100]);
        anby.level = 55;
        let inv2 = full_inventory(
            vec![anby, nekomata],
            vec![valid_disc(100, 1)],
            vec![valid_wengine(55)],
        );
        let val2 = validate_inventory(&inv2, maps).unwrap();
        let delta = val1.diff(&val2);
        assert!(!delta.is_empty());
        assert_eq!(delta.upserted_discs.len(), 1);
        assert_eq!(delta.upserted_discs[0].uid, 100);
        assert_eq!(delta.upserted_discs[0].location, "Anby");
        assert_eq!(delta.removed_discs, vec![101]);
        assert_eq!(delta.upserted_wengines.len(), 1);
        assert_eq!(delta.upserted_wengines[0].uid, 55);
        assert_eq!(delta.upserted_wengines[0].location, "");
        assert_eq!(delta.upserted_agents.len(), 1);
        assert_eq!(delta.upserted_agents[0].key, "Anby");
        assert!(delta.removed_agents.is_empty());
        assert!(delta.removed_wengines.is_empty());
    }
}
