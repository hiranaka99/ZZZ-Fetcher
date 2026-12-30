//! Rules pinned to Zenless Companion 1.15.0+zo (see assets/lock.json).
use crate::data::{AgentInfo, DiscInfo};
pub use live_import_contract::{Rarity, Slot, Stat};
use std::collections::BTreeSet;

pub fn stat_from_game(id: u32) -> Result<Stat, String> {
    Ok(match id {
        11102 => Stat::HpPercent,
        11103 => Stat::Hp,
        12102 => Stat::AtkPercent,
        12103 => Stat::Atk,
        12202 => Stat::Impact,
        13102 => Stat::DefPercent,
        13103 => Stat::Def,
        20103 => Stat::Crit,
        21103 => Stat::CritDamage,
        23103 => Stat::PenPercent,
        23203 => Stat::Pen,
        30502 => Stat::EnergyRegen,
        31203 => Stat::AnomalyProficiency,
        31402 => Stat::AnomalyMastery,
        31503 => Stat::Physical,
        31603 => Stat::Fire,
        31703 => Stat::Ice,
        31803 => Stat::Electric,
        31903 => Stat::Ether,
        32303 => Stat::Wind,
        _ => return Err(format!("unknown stat {id}")),
    })
}

pub fn rarity_from_game(value: u32) -> Result<Rarity, String> {
    match value {
        3 => Ok(Rarity::B),
        4 => Ok(Rarity::A),
        5 => Ok(Rarity::S),
        _ => Err(format!("invalid disc rarity {value}")),
    }
}
/// A W-Engine's rank, which the game encodes in the thousands digit of
/// its id (12xxx B, 13xxx A, 14xxx S). `None` for an id outside that scheme.
pub fn wengine_rarity(id: u32) -> Option<Rarity> {
    match id / 1000 {
        12 => Some(Rarity::B),
        13 => Some(Rarity::A),
        14 => Some(Rarity::S),
        _ => None,
    }
}

/// A pull's rank, as the history server numbers them.
pub fn pull_rarity(rank: u32) -> Option<Rarity> {
    match rank {
        2 => Some(Rarity::B),
        3 => Some(Rarity::A),
        4 => Some(Rarity::S),
        _ => None,
    }
}

pub fn slot_from_game(value: u32) -> Result<Slot, String> {
    match value {
        1 => Ok(Slot::One),
        2 => Ok(Slot::Two),
        3 => Ok(Slot::Three),
        4 => Ok(Slot::Four),
        5 => Ok(Slot::Five),
        6 => Ok(Slot::Six),
        _ => Err(format!("invalid disc slot {value}")),
    }
}

pub fn bounded(name: &str, value: u32, min: u32, max: u32) -> Result<u8, String> {
    if !(min..=max).contains(&value) {
        return Err(format!("{name} {value} outside {min}..={max}"));
    }
    u8::try_from(value).map_err(|_| format!("{name} {value} exceeds {}", u8::MAX))
}

/// The level cap shared by agents and W-Engines.
pub const MAX_LEVEL: u32 = live_import_contract::MAX_LEVEL as u32;

/// Only documented protobuf-zero defaults are normalized. Corrupt values fail.
pub fn level_and_promotion(level: u32, promotion: u32) -> Result<(u8, u8), String> {
    let level = bounded("level", level.max(1), 1, MAX_LEVEL)?;
    let promotion = bounded("promotion", promotion, 0, 5)?;
    let minimum = u32::from(promotion) * 10;
    let maximum = minimum + 10;
    if u32::from(level) < minimum || u32::from(level) > maximum {
        return Err("level and promotion disagree".into());
    }
    Ok((level, promotion))
}

/// A disc's level and stats, proven consistent with its rarity and slot.
pub struct DiscStats {
    pub level: u8,
    pub main: Stat,
    pub substats: Vec<super::Substat>,
}

pub fn disc_stats(disc: &DiscInfo, rarity: Rarity, slot: Slot) -> Result<DiscStats, String> {
    let level = bounded("disc level", disc.level, 0, u32::from(rarity.max_level()))?;
    let main = stat_from_game(disc.main_stat.key)?;
    if !slot.allows_main_stat(main) {
        return Err("main stat is invalid for this slot".into());
    }
    let mut keys = BTreeSet::new();
    let mut subs = Vec::new();
    let mut rolls = 0;
    for sub in &disc.sub_stats {
        let key = stat_from_game(sub.key)?;
        if !key.is_substat() || key == main || !keys.insert(key) {
            return Err("invalid or duplicate substat".into());
        }
        let upgrades = bounded(
            "substat rolls",
            sub.add_value,
            1,
            u32::from(rarity.max_level()) / 3 + 1,
        )?;
        rolls += u32::from(upgrades);
        subs.push(super::Substat { key, upgrades });
    }
    let low = u32::from(rarity.initial_rolls()) + u32::from(level) / 3;
    if !(low..=low + 1).contains(&rolls) || subs.len() > 4 || subs.len() < (low.min(4) as usize) {
        return Err(format!(
            "substats do not match disc level/rarity: {rolls} rolls, expected {low}..={}",
            low + 1
        ));
    }
    if subs.len() < 4 && subs.iter().any(|s| s.upgrades > 1) {
        return Err("substat upgraded before all four were unlocked".into());
    }
    Ok(DiscStats {
        level,
        main,
        substats: subs,
    })
}

#[derive(Clone, Copy)]
pub enum Skill {
    Basic,
    Special,
    Dodge,
    Chain,
    Core,
    Assist,
}
impl Skill {
    // Game skill IDs: https://seria.is-a.dev/enka-py/reference/zzz/enums/#enka.zzz.SkillType
    fn id(self) -> u32 {
        match self {
            Self::Basic => 0,
            Self::Special => 1,
            Self::Dodge => 2,
            Self::Chain => 3,
            Self::Core => 5,
            Self::Assist => 6,
        }
    }
    pub fn level(self, agent: &AgentInfo) -> Result<u8, String> {
        let mut entries = agent.skills.iter().filter(|s| s.skill_type == self.id());
        let (Some(entry), None) = (entries.next(), entries.next()) else {
            return Err(format!("missing or duplicate skill {}", self.id()));
        };
        let level = u8::try_from(agent.level).map_err(|_| "invalid agent level")?;
        let core_max = u32::from(live_import_contract::core_cap_by_level(level));
        let skill_max = u32::from(live_import_contract::skill_cap_by_level(level));
        if matches!(self, Self::Core) {
            let wire_level = bounded("core skill", entry.level, 1, core_max + 1)?;
            Ok(wire_level - 1)
        } else {
            bounded("skill level", entry.level, 1, skill_max)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::DiscStat;

    #[test]
    fn game_stat_ids_serialize_to_optimizer_keys_and_obey_pinned_slot_rules() {
        let pinned: serde_json::Value =
            serde_json::from_str(include_str!("../../../../assets/optimizer-contract.json"))
                .unwrap();
        for (id, key) in [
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
        ] {
            let stat = stat_from_game(id).unwrap();
            let json = serde_json::to_value(stat).unwrap();
            assert_eq!(json, key, "game stat {id}");
            assert_eq!(
                stat.is_substat(),
                pinned["substats"].as_array().unwrap().contains(&json)
            );
            for slot in 1..=6 {
                assert_eq!(
                    slot_from_game(slot).unwrap().allows_main_stat(stat),
                    pinned["mainStatsBySlot"][slot.to_string()]
                        .as_array()
                        .unwrap()
                        .contains(&json)
                );
            }
        }
    }

    #[test]
    fn rarity_rules_match_the_pinned_optimizer_source() {
        let pinned: serde_json::Value =
            serde_json::from_str(include_str!("../../../../assets/optimizer-contract.json"))
                .unwrap();
        for rarity in [Rarity::B, Rarity::A, Rarity::S] {
            let rank = serde_json::to_value(rarity).unwrap();
            let rank = rank.as_str().unwrap();
            let rolls = &pinned["discRolls"][rank];
            assert_eq!(pinned["discMaxLevel"][rank], rarity.max_level());
            assert_eq!(rolls["low"], rarity.initial_rolls());
            assert_eq!(rolls["high"], rarity.initial_rolls() + 1);
            assert_eq!(rolls["numUpgrades"], rarity.max_level() / 3);
        }
    }

    #[test]
    fn validates_roll_totals_duplicates_and_rarity_level_caps() {
        for (id, rarity, level, counts) in [
            (31021, Rarity::B, 9, [1, 1, 1, 1]),
            (31031, Rarity::A, 12, [1, 1, 1, 3]),
            (31041, Rarity::S, 15, [2, 1, 2, 3]),
        ] {
            let mut disc = DiscInfo {
                id,
                level,
                main_stat: DiscStat {
                    key: 11103,
                    ..Default::default()
                },
                sub_stats: [20103, 12102, 13103, 13102]
                    .into_iter()
                    .zip(counts)
                    .map(|(key, add_value)| DiscStat { key, add_value })
                    .collect(),
                ..Default::default()
            };
            assert!(disc_stats(&disc, rarity, Slot::One).is_ok());
            disc.level += 1;
            assert!(disc_stats(&disc, rarity, Slot::One).is_err());
            disc.level -= 1;
            disc.sub_stats[0].add_value = 0;
            assert!(disc_stats(&disc, rarity, Slot::One).is_err());
            disc.sub_stats[0].add_value = counts[0];
            disc.sub_stats[1].key = disc.sub_stats[0].key;
            assert!(disc_stats(&disc, rarity, Slot::One).is_err());
        }
        assert!(slot_from_game(0).is_err());
        assert!(slot_from_game(7).is_err());
    }

    #[test]
    fn skill_and_promotion_limits_match_the_pinned_optimizer_source() {
        let pinned: serde_json::Value =
            serde_json::from_str(include_str!("../../../../assets/optimizer-contract.json"))
                .unwrap();
        for level in 1..=60u32 {
            let cap = |key: &str| -> u8 {
                let cap = pinned[key][(level - 1) as usize].as_u64().unwrap();
                u8::try_from(cap).unwrap()
            };
            let (core_max, skill_max) = (cap("coreCapsByLevel"), cap("skillCapsByLevel"));
            let mut agent = AgentInfo {
                level,
                skills: vec![
                    crate::data::AgentSkill {
                        skill_type: 5,
                        level: u32::from(core_max) + 1,
                    },
                    crate::data::AgentSkill {
                        skill_type: 0,
                        level: u32::from(skill_max),
                    },
                ],
                ..Default::default()
            };
            assert_eq!(Skill::Core.level(&agent).unwrap(), core_max);
            assert_eq!(Skill::Basic.level(&agent).unwrap(), skill_max);
            agent.skills[0].level += 1;
            agent.skills[1].level += 1;
            assert!(Skill::Core.level(&agent).is_err());
            assert!(Skill::Basic.level(&agent).is_err());
        }
        for (promotion, max) in pinned["milestoneMaxLevel"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            let max = u32::try_from(max.as_u64().unwrap()).unwrap();
            let promotion = u32::try_from(promotion).unwrap();
            assert!(level_and_promotion(max, promotion).is_ok());
            assert!(level_and_promotion(max + 1, promotion).is_err());
        }
    }
}
