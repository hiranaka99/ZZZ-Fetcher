//! Validated Zenless Optimizer export. Protocol extraction has no optimizer dependencies.
mod contract;
use crate::assets::IdMaps;
use crate::data::{AgentInfo, DiscInfo, WeaponInfo};
use crate::inventory::Inventory;
use contract::{Rarity, Skill, Slot, Stat, bounded, disc_stats, level_and_promotion};
use serde::Serialize;
use std::collections::HashMap;

#[derive(Debug, Serialize)]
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
    pub potential: u8,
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

/// Warnings collected while building the export (unknown ids, bad stats...).
#[derive(Debug, Default)]
pub struct ExportReport {
    pub skipped_discs: usize,
    pub skipped_characters: usize,
    pub skipped_wengines: usize,
    pub messages: Vec<String>,
}

pub fn build_zood(inventory: &Inventory, maps: &IdMaps, source: &str) -> (Zood, ExportReport) {
    let mut report = ExportReport::default();
    let mut characters = Vec::new();
    let mut disc_locations = HashMap::new();
    let mut engine_locations = HashMap::new();
    for agent in inventory.agents.iter().flat_map(|m| m.values()) {
        match character(agent, maps) {
            Ok(character) => {
                for equip in &agent.dressed_equips {
                    disc_locations.insert(equip.uid, character.key.clone());
                }
                if agent.weapon_uid != 0 {
                    engine_locations.insert(agent.weapon_uid, character.key.clone());
                }
                characters.push(character);
            }
            Err(error) => {
                report.skipped_characters += 1;
                report
                    .messages
                    .push(format!("agent {} skipped: {error}", agent.id));
            }
        }
    }
    let mut discs = Vec::new();
    for disc in inventory.discs.iter().flat_map(|m| m.values()) {
        match drive_disc(
            disc,
            maps,
            disc_locations.get(&disc.uid).cloned().unwrap_or_default(),
        ) {
            Ok(disc) => discs.push(disc),
            Err(error) => {
                report.skipped_discs += 1;
                report
                    .messages
                    .push(format!("disc {} skipped: {error}", disc.uid));
            }
        }
    }
    let mut wengines = Vec::new();
    for engine in inventory.wengines.iter().flat_map(|m| m.values()) {
        match wengine(
            engine,
            maps,
            engine_locations
                .get(&engine.uid)
                .cloned()
                .unwrap_or_default(),
        ) {
            Ok(engine) => wengines.push(engine),
            Err(error) => {
                report.skipped_wengines += 1;
                report
                    .messages
                    .push(format!("W-Engine {} skipped: {error}", engine.uid));
            }
        }
    }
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

fn character(agent: &AgentInfo, maps: &IdMaps) -> Result<ZodCharacter, String> {
    let metadata = maps
        .characters
        .get(&agent.id)
        .ok_or("unknown character metadata")?;
    let (level, promotion) = level_and_promotion(agent.level, agent.promotion.max(1) - 1)?;
    Ok(ZodCharacter {
        equipped_engine: String::new(),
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
        potential: 0,
        id: metadata.key.clone(),
    })
}
fn drive_disc(disc: &DiscInfo, maps: &IdMaps, location: String) -> Result<ZodDisc, String> {
    let set_key = maps
        .disc_sets
        .get(&disc.set_id())
        .ok_or("unknown disc set")?;
    let rarity = Rarity::from_game(disc.rarity())?;
    let slot_key = Slot::from_game(disc.slot())?;
    let (main_stat_key, substats) = disc_stats(disc, rarity, slot_key)?;
    Ok(ZodDisc {
        set_key: set_key.clone(),
        slot_key,
        level: disc.level as u8,
        rarity,
        main_stat_key,
        location,
        lock: false,
        trash: false,
        substats,
    })
}
fn wengine(engine: &WeaponInfo, maps: &IdMaps, location: String) -> Result<ZodWengine, String> {
    let key = maps.wengines.get(&engine.id).ok_or("unknown W-Engine")?;
    let (level, modification) = level_and_promotion(engine.level, engine.modification)?;
    Ok(ZodWengine {
        key: key.clone(),
        level,
        modification,
        phase: bounded("phase", engine.phase.max(1), 1, 5)?,
        location,
        lock: false,
        id: format!("zzz_wengine_{}", engine.uid),
    })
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
        let mut inventory = Inventory::default();
        inventory.apply(crate::inventory::InventoryEvent::Agents(agents.to_vec()));
        inventory.apply(crate::inventory::InventoryEvent::Discs(discs.to_vec()));
        inventory.apply(crate::inventory::InventoryEvent::Wengines(
            wengines.to_vec(),
        ));
        super::build_zood(&inventory, maps, source)
    }

    fn agent(id: u32, weapon_uid: u32, disc_uids: &[u32]) -> AgentInfo {
        AgentInfo {
            id,
            level: 60,
            promotion: 6,
            weapon_uid,
            mindscape: 3,
            skills: (0..6)
                .map(|i| AgentSkill {
                    skill_type: [0, 1, 2, 3, 5, 6][i as usize],
                    level: i + 1,
                })
                .collect(),
            dressed_equips: disc_uids
                .iter()
                .enumerate()
                .map(|(i, uid)| DressedEquip {
                    uid: *uid,
                    slot: i as u32 + 1,
                })
                .collect(),
        }
    }

    fn disc(uid: u32, id: u32, main: u32, subs: &[(u32, u32)]) -> DiscInfo {
        DiscInfo {
            uid,
            id,
            level: 15,
            main_stat: DiscStat {
                key: main,
                base_value: 0,
                add_value: 0,
            },
            sub_stats: subs
                .iter()
                .map(|(k, v)| DiscStat {
                    key: *k,
                    base_value: 0,
                    add_value: *v,
                })
                .collect(),
        }
    }

    #[test]
    fn builds_full_export() {
        let maps = IdMaps::load();
        let agents = vec![agent(1021, 55, &[100, 101])];
        let discs = vec![disc(
            100,
            31041,
            11103,
            &[(20103, 2), (12102, 1), (13103, 2), (13102, 3)],
        )];
        let wengines = vec![WeaponInfo {
            id: 12001,
            uid: 55,
            level: 60,
            phase: 5,
            modification: 5,
        }];

        let (zood, report) = build_zood(&agents, &discs, &wengines, &maps, "zzz-fetcher");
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
    fn unknown_ids_are_skipped_with_warnings() {
        let maps = IdMaps::load();
        let agents = vec![agent(9999, 0, &[])];
        let discs = vec![disc(1, 39999, 12103, &[]), disc(2, 31041, 99999, &[])];
        let wengines = vec![WeaponInfo {
            id: 99999,
            uid: 1,
            level: 1,
            phase: 1,
            modification: 0,
        }];

        let (zood, report) = build_zood(&agents, &discs, &wengines, &maps, "test");
        assert_eq!(report.skipped_characters, 1);
        assert_eq!(report.skipped_discs, 2); // unknown set + unknown main stat
        assert_eq!(report.skipped_wengines, 1);
        assert!(!report.messages.is_empty());
        assert!(zood.characters.is_empty());
        assert!(zood.discs.is_empty());
        assert!(zood.wengines.is_empty());
    }

    #[test]
    fn invalid_disc_is_reported_without_silently_repairing_stats() {
        let maps = IdMaps::load();
        let (export, report) = build_zood(
            &[],
            &[disc(1, 31041, 12103, &[(12103, 3)])],
            &[],
            &maps,
            "test",
        );
        assert!(export.discs.is_empty());
        assert_eq!(report.skipped_discs, 1);
    }

    #[test]
    fn json_roundtrip_shape() {
        let maps = IdMaps::load();
        let (zood, _) = build_zood(&[], &[], &[], &maps, "zzz-fetcher");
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
        let maps = IdMaps::load();
        let weapon = WeaponInfo {
            id: 12001,
            uid: 55,
            ..Default::default()
        };
        let (zod, report) = build_zood(&[], &[], &[weapon], &maps, "test");
        assert!(report.messages.is_empty());
        let weapon = &zod.wengines[0];
        assert_eq!(weapon.level, 1);
        assert_eq!(weapon.phase, 1);
        assert_eq!(weapon.modification, 0);
    }

    #[test]
    fn missing_character_metadata_is_reported() {
        let mut maps = IdMaps::load();
        maps.characters.remove(&1021);
        let (zod, report) = build_zood(&[agent(1021, 0, &[])], &[], &[], &maps, "test");
        assert!(zod.characters.is_empty());
        assert_eq!(report.skipped_characters, 1);
        assert!(report.messages[0].contains("metadata"));
    }

    #[test]
    fn skill_mapping_uses_identifiers_and_rejects_missing_skills() {
        let mut agent = agent(1021, 0, &[]);
        agent.skills.reverse();
        let expected = character(&agent, &IdMaps::load()).unwrap();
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
        assert!(character(&agent, &IdMaps::load()).is_err());
    }
}
