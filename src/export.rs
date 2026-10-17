//! ZOD (zenless-optimizer) JSON export.
//!
//! Output shape (accepted by zenless-optimizer's upload/import):
//! ```json
//! { "format": "ZOD", "version": 1, "source": "...",
//!   "characters": [...], "discs": [...], "wengines": [...] }
//! ```

use crate::assets::IdMaps;
use crate::data::{AgentInfo, DiscInfo, KeyKind, WeaponInfo, zod_key};
use serde::Serialize;
use std::collections::HashMap;

/// Game stat id -> ZOD stat key (port of the reference scanner's statMap).
const STAT_KEYS: &[(u32, &str)] = &[
    (11102, "hp_"),
    (11103, "hp"),
    (12102, "atk_"),
    (12103, "atk"),
    (12202, "impact_"),
    (13102, "def_"),
    (13103, "def"),
    (20103, "crit_"),
    (21103, "crit_dmg_"),
    (23103, "pen_"),
    (23203, "pen"),
    (30502, "enerRegen_"),
    (31203, "anomProf"),
    (31402, "anomMas_"),
    (31503, "physical_dmg_"),
    (31603, "fire_dmg_"),
    (31703, "ice_dmg_"),
    (31803, "electric_dmg_"),
    (31903, "ether_dmg_"),
    (32303, "wind_dmg_"),
];

fn stat_key(id: u32) -> Option<&'static str> {
    STAT_KEYS.iter().find(|(n, _)| *n == id).map(|(_, k)| *k)
}

/// Rarity tier (from `DiscInfo::rarity`) to ZOD rarity key.
fn rarity_key(rarity: u32) -> Option<&'static str> {
    match rarity {
        3 => Some("B"),
        4 => Some("A"),
        5 => Some("S"),
        _ => None,
    }
}

#[derive(Debug, Serialize)]
pub struct Substat {
    pub key: String,
    pub upgrades: u32,
}

#[derive(Debug, Serialize)]
pub struct ZodDisc {
    #[serde(rename = "setKey")]
    pub set_key: String,
    #[serde(rename = "slotKey")]
    pub slot_key: String,
    pub level: u8,
    pub rarity: &'static str,
    #[serde(rename = "mainStatKey")]
    pub main_stat_key: String,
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
    pub specialty: String,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub characters: Option<Vec<ZodCharacter>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discs: Option<Vec<ZodDisc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wengines: Option<Vec<ZodWengine>>,
}

/// Warnings collected while building the export (unknown ids, bad stats...).
#[derive(Debug, Default)]
pub struct ExportReport {
    pub skipped_discs: usize,
    pub skipped_characters: usize,
    pub skipped_wengines: usize,
    pub messages: Vec<String>,
}

impl ExportReport {
    fn warn(&mut self, msg: String) {
        self.messages.push(msg);
    }
}

/// Build the ZOD export from extracted game objects.
#[must_use]
pub fn build_zood(
    agents: &[AgentInfo],
    discs: &[DiscInfo],
    wengines: &[WeaponInfo],
    maps: &IdMaps,
    source: &str,
) -> (Zood, ExportReport) {
    let mut report = ExportReport::default();

    // Equipment lookups: disc uid / wengine uid -> character ZOD key.
    let mut disc_location: HashMap<u32, String> = HashMap::new();
    let mut wengine_location: HashMap<u32, String> = HashMap::new();
    for agent in agents {
        let Some(key) = zod_key(maps, KeyKind::Character, agent.id) else {
            continue;
        };
        for equip in &agent.dressed_equips {
            disc_location.insert(equip.uid, key.to_string());
        }
        if agent.weapon_uid != 0 {
            wengine_location.insert(agent.weapon_uid, key.to_string());
        }
    }

    // --- characters -----------------------------------------------------
    let mut characters: Vec<ZodCharacter> = Vec::new();
    for agent in agents {
        let Some(key) = zod_key(maps, KeyKind::Character, agent.id) else {
            report.skipped_characters += 1;
            report.warn(format!("unknown agent id {} — character skipped", agent.id));
            continue;
        };
        let Some(specialty) = maps.character_specialties.get(&agent.id) else {
            report.skipped_characters += 1;
            report.warn(format!(
                "unknown specialty for agent id {} — character skipped",
                agent.id
            ));
            continue;
        };

        // Server sends skills in fixed order: [basic, special, dodge, chain, core, assist].
        let skill = |idx: usize| -> u8 {
            agent
                .skills
                .get(idx)
                .map(|s| s.level.min(255) as u8)
                .unwrap_or(1)
        };

        characters.push(ZodCharacter {
            equipped_engine: String::new(),
            key: key.to_string(),
            specialty: specialty.clone(),
            level: agent.level.clamp(1, 60) as u8,
            mindscape: agent.mindscape.min(6) as u8,
            // Game promotion is 1-based; ZOD expects 0-based.
            promotion: agent.promotion.saturating_sub(1).min(5) as u8,
            core: skill(4).saturating_sub(1),
            dodge: skill(2),
            basic: skill(0),
            chain: skill(3),
            special: skill(1),
            assist: skill(5),
            potential: 0,
            id: key.to_string(),
        });
    }

    // --- discs ----------------------------------------------------------
    let mut out_discs: Vec<ZodDisc> = Vec::new();
    for disc in discs {
        let Some(set_key) = zod_key(maps, KeyKind::DiscSet, disc.set_id()) else {
            report.skipped_discs += 1;
            report.warn(format!(
                "unknown disc set id {} (disc uid {}) — skipped",
                disc.set_id(),
                disc.uid
            ));
            continue;
        };
        let Some(rarity) = rarity_key(disc.rarity()) else {
            report.skipped_discs += 1;
            report.warn(format!(
                "disc id {} has no valid rarity tier — skipped",
                disc.id
            ));
            continue;
        };
        let Some(main_stat) = stat_key(disc.main_stat.key) else {
            report.skipped_discs += 1;
            report.warn(format!(
                "disc uid {} has unknown main stat {} — skipped",
                disc.uid, disc.main_stat.key
            ));
            continue;
        };

        let mut substats = Vec::new();
        for sub in &disc.sub_stats {
            match stat_key(sub.key) {
                Some(k) if k != main_stat => substats.push(Substat {
                    key: k.to_string(),
                    upgrades: sub.add_value.min(6),
                }),
                Some(_) => {
                    // Same as the main stat — the optimizer rejects such discs.
                }
                None => report.warn(format!(
                    "disc uid {} has unknown substat {} — dropped",
                    disc.uid, sub.key
                )),
            }
        }

        out_discs.push(ZodDisc {
            set_key: set_key.to_string(),
            slot_key: disc.slot().to_string(),
            level: disc.level.min(15) as u8,
            rarity,
            main_stat_key: main_stat.to_string(),
            location: disc_location.get(&disc.uid).cloned().unwrap_or_default(),
            lock: false,
            trash: false,
            substats,
        });
    }

    // --- wengines -------------------------------------------------------
    let mut out_wengines: Vec<ZodWengine> = Vec::new();
    for w in wengines {
        let Some(key) = zod_key(maps, KeyKind::Wengine, w.id) else {
            report.skipped_wengines += 1;
            report.warn(format!("unknown wengine id {} — skipped", w.id));
            continue;
        };
        out_wengines.push(ZodWengine {
            key: key.to_string(),
            // Unleveled weapons can omit the protobuf level field (zero).
            // The optimizer represents these as level 1, and requires phase 1..5.
            level: w.level.clamp(1, 60) as u8,
            modification: w.modification.min(5) as u8,
            phase: w.phase.clamp(1, 5) as u8,
            location: wengine_location.get(&w.uid).cloned().unwrap_or_default(),
            lock: false,
            id: format!("zzz_wengine_{}", w.uid),
        });
    }

    (
        Zood {
            format: "ZOD",
            version: 1,
            source: source.to_string(),
            characters: Some(characters),
            discs: Some(out_discs),
            wengines: Some(out_wengines),
        },
        report,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{AgentSkill, DiscStat, DressedEquip};

    fn agent(id: u32, weapon_uid: u32, disc_uids: &[u32]) -> AgentInfo {
        AgentInfo {
            id,
            level: 60,
            promotion: 5,
            weapon_uid,
            mindscape: 3,
            skills: (0..6)
                .map(|i| AgentSkill {
                    skill_type: i,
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
        let discs = vec![disc(100, 31041, 12103, &[(20103, 2), (12102, 1)])];
        let wengines = vec![WeaponInfo {
            id: 12001,
            uid: 55,
            level: 60,
            phase: 5,
            modification: 3,
        }];

        let (zood, report) = build_zood(&agents, &discs, &wengines, &maps, "zzz-fetcher");
        assert!(report.messages.is_empty(), "{:?}", report.messages);

        let char_ = zood.characters.as_ref().unwrap();
        assert_eq!(char_.len(), 1);
        assert_eq!(char_[0].key, "Nekomata");
        assert_eq!(char_[0].specialty, "attack");
        assert_eq!(char_[0].promotion, 4); // 5 - 1
        assert_eq!(char_[0].core, 4); // skill(4)=5 -> 5-1

        let d = zood.discs.as_ref().unwrap();
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].set_key, "WoodpeckerElectro");
        assert_eq!(d[0].slot_key, "1");
        assert_eq!(d[0].rarity, "S");
        assert_eq!(d[0].main_stat_key, "atk");
        assert_eq!(d[0].location, "Nekomata");
        assert_eq!(d[0].substats.len(), 2);

        let w = zood.wengines.as_ref().unwrap();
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
        assert!(zood.characters.as_ref().unwrap().is_empty());
        assert!(zood.discs.as_ref().unwrap().is_empty());
        assert!(zood.wengines.as_ref().unwrap().is_empty());
    }

    #[test]
    fn substat_matching_main_stat_is_dropped() {
        let maps = IdMaps::load();
        // atk main stat with an atk substat -> substat must be dropped.
        let discs = vec![disc(1, 31041, 12103, &[(12103, 3), (20103, 1)])];
        let (zood, _) = build_zood(&[], &discs, &[], &maps, "test");
        let d = zood.discs.as_ref().unwrap();
        assert_eq!(d[0].substats.len(), 1);
        assert_eq!(d[0].substats[0].key, "crit_");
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
        let weapon = &zod.wengines.as_ref().unwrap()[0];
        assert_eq!(weapon.level, 1);
        assert_eq!(weapon.phase, 1);
        assert_eq!(weapon.modification, 0);
    }

    #[test]
    fn missing_specialty_is_reported_instead_of_exporting_invalid_character() {
        let mut maps = IdMaps::load();
        maps.character_specialties.remove(&1021);
        let (zod, report) = build_zood(&[agent(1021, 0, &[])], &[], &[], &maps, "test");
        assert!(zod.characters.unwrap().is_empty());
        assert_eq!(report.skipped_characters, 1);
        assert!(report.messages[0].contains("specialty"));
    }
}
