//! Rules pinned to Zenless Optimizer 1.15.0+zo (see assets/lock.json).
use crate::data::{AgentInfo, DiscInfo};
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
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
impl Stat {
    pub fn from_game(id: u32) -> Result<Self, String> {
        Ok(match id {
            11102 => Self::HpPercent,
            11103 => Self::Hp,
            12102 => Self::AtkPercent,
            12103 => Self::Atk,
            12202 => Self::Impact,
            13102 => Self::DefPercent,
            13103 => Self::Def,
            20103 => Self::Crit,
            21103 => Self::CritDamage,
            23103 => Self::PenPercent,
            23203 => Self::Pen,
            30502 => Self::EnergyRegen,
            31203 => Self::AnomalyProficiency,
            31402 => Self::AnomalyMastery,
            31503 => Self::Physical,
            31603 => Self::Fire,
            31703 => Self::Ice,
            31803 => Self::Electric,
            31903 => Self::Ether,
            32303 => Self::Wind,
            _ => return Err(format!("unknown stat {id}")),
        })
    }
    fn is_substat(self) -> bool {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Rarity {
    B,
    A,
    S,
}
impl Rarity {
    pub fn from_game(value: u32) -> Result<Self, String> {
        match value {
            3 => Ok(Self::B),
            4 => Ok(Self::A),
            5 => Ok(Self::S),
            _ => Err(format!("invalid disc rarity {value}")),
        }
    }
    /// A W-Engine's rank, which the game encodes in the thousands digit of
    /// its id (12xxx B, 13xxx A, 14xxx S). `None` for an id outside that scheme.
    pub fn of_wengine(id: u32) -> Option<Self> {
        match id / 1000 {
            12 => Some(Self::B),
            13 => Some(Self::A),
            14 => Some(Self::S),
            _ => None,
        }
    }
    pub fn max_level(self) -> u32 {
        match self {
            Self::B => 9,
            Self::A => 12,
            Self::S => 15,
        }
    }
    fn initial_rolls(self) -> u32 {
        match self {
            Self::B => 1,
            Self::A => 2,
            Self::S => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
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
impl Slot {
    pub fn from_game(value: u32) -> Result<Self, String> {
        match value {
            1 => Ok(Self::One),
            2 => Ok(Self::Two),
            3 => Ok(Self::Three),
            4 => Ok(Self::Four),
            5 => Ok(Self::Five),
            6 => Ok(Self::Six),
            _ => Err(format!("invalid disc slot {value}")),
        }
    }
    fn allows(self, stat: Stat) -> bool {
        use Stat::*;
        match self {
            Self::One => stat == Hp,
            Self::Two => stat == Atk,
            Self::Three => stat == Def,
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

pub fn bounded(name: &str, value: u32, min: u32, max: u32) -> Result<u8, String> {
    if !(min..=max).contains(&value) {
        return Err(format!("{name} {value} outside {min}..={max}"));
    }
    u8::try_from(value).map_err(|_| format!("{name} {value} exceeds {}", u8::MAX))
}

/// The level cap shared by agents and W-Engines.
pub const MAX_LEVEL: u32 = 60;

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
    let level = bounded("disc level", disc.level, 0, rarity.max_level())?;
    let main = Stat::from_game(disc.main_stat.key)?;
    if !slot.allows(main) {
        return Err("main stat is invalid for this slot".into());
    }
    let mut keys = BTreeSet::new();
    let mut subs = Vec::new();
    let mut rolls = 0;
    for sub in &disc.sub_stats {
        let key = Stat::from_game(sub.key)?;
        if !key.is_substat() || key == main || !keys.insert(key) {
            return Err("invalid or duplicate substat".into());
        }
        let upgrades = bounded(
            "substat rolls",
            sub.add_value,
            1,
            rarity.max_level() / 3 + 1,
        )?;
        rolls += u32::from(upgrades);
        subs.push(super::Substat { key, upgrades });
    }
    let low = rarity.initial_rolls() + u32::from(level) / 3;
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
        let entries = agent
            .skills
            .iter()
            .filter(|s| s.skill_type == self.id())
            .collect::<Vec<_>>();
        if entries.len() != 1 {
            return Err(format!("missing or duplicate skill {}", self.id()));
        }
        let thresholds = [15, 25, 35, 45, 55, 60];
        let core_max: u32 = thresholds
            .iter()
            .map(|&t| u32::from(agent.level >= t))
            .sum();
        let skill_max = if agent.level >= 60 {
            12
        } else {
            core_max * 2 + 1
        };
        if matches!(self, Self::Core) {
            let wire_level = bounded("core skill", entries[0].level, 1, core_max + 1)?;
            Ok(wire_level - 1)
        } else {
            bounded("skill level", entries[0].level, 1, skill_max)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::DiscStat;

    #[test]
    fn slot_and_rarity_rules_match_the_pinned_optimizer_source() {
        let pinned: serde_json::Value =
            serde_json::from_str(include_str!("../../assets/optimizer-contract.json")).unwrap();
        let ids = [
            11102, 11103, 12102, 12103, 12202, 13102, 13103, 20103, 21103, 23103, 23203, 30502,
            31203, 31402, 31503, 31603, 31703, 31803, 31903, 32303,
        ];
        for slot in 1..=6 {
            let slot_value = Slot::from_game(slot).unwrap();
            for id in ids {
                let stat = Stat::from_game(id).unwrap();
                let json = serde_json::to_value(stat).unwrap();
                assert_eq!(
                    slot_value.allows(stat),
                    pinned["mainStatsBySlot"][slot.to_string()]
                        .as_array()
                        .unwrap()
                        .contains(&json)
                );
                assert_eq!(
                    stat.is_substat(),
                    pinned["substats"].as_array().unwrap().contains(&json)
                );
            }
        }
        for rarity in [Rarity::B, Rarity::A, Rarity::S] {
            let rank = serde_json::to_value(rarity).unwrap();
            let rank = rank.as_str().unwrap();
            assert_eq!(
                rarity.max_level(),
                u32::try_from(pinned["discMaxLevel"][rank].as_u64().unwrap()).unwrap()
            );
            assert_eq!(
                rarity.initial_rolls(),
                u32::try_from(pinned["discRolls"][rank]["low"].as_u64().unwrap()).unwrap()
            );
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
        assert!(Slot::from_game(0).is_err());
        assert!(Slot::from_game(7).is_err());
    }

    #[test]
    fn skill_and_promotion_limits_match_the_pinned_optimizer_source() {
        let pinned: serde_json::Value =
            serde_json::from_str(include_str!("../../assets/optimizer-contract.json")).unwrap();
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
