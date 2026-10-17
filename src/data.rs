//! Extraction of discs, agents and wengines from decoded game messages.
//!
//! Field numbers come from the datamine; nested messages are already de-XORed
//! by the time we see them (the protocol transform recurses into them).

use crate::assets::{Datamine, IdMaps};
use crate::proto::{UfsField, get_repeated_bytes, parse_strict};

// ---------------------------------------------------------------------------
// Game objects
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct DiscStat {
    pub key: u32,
    #[allow(dead_code)]
    pub base_value: u32,
    /// Number of upgrades rolled on this substat (0 for the main stat).
    pub add_value: u32,
}

#[derive(Debug, Clone, Default)]
pub struct DiscInfo {
    pub uid: u32,
    pub id: u32,
    pub level: u32,
    pub main_stat: DiscStat,
    pub sub_stats: Vec<DiscStat>,
}

impl DiscInfo {
    /// Rarity tier derived from the item id (tens digit): 3=B, 4=A, 5=S.
    #[must_use]
    pub fn rarity(&self) -> u32 {
        self.id / 10 % 10 + 1
    }

    /// Slot within the set: 1..=6 (ones digit of the id).
    #[must_use]
    pub fn slot(&self) -> u32 {
        self.id % 10
    }

    /// The disc set's base id (e.g. 31041 -> 31000).
    #[must_use]
    pub fn set_id(&self) -> u32 {
        self.id / 100 * 100
    }
}

#[derive(Debug, Clone, Default)]
pub struct AgentSkill {
    pub skill_type: u32,
    pub level: u32,
}

#[derive(Debug, Clone, Default)]
pub struct DressedEquip {
    pub uid: u32,
    #[allow(dead_code)]
    pub slot: u32,
}

#[derive(Debug, Clone, Default)]
pub struct AgentInfo {
    pub id: u32,
    pub level: u32,
    /// 1-based in game traffic; the ZOD export uses 0-based.
    pub promotion: u32,
    pub weapon_uid: u32,
    pub mindscape: u32,
    /// Fixed order as sent by the server:
    /// `[basic, special, dodge, chain, core, assist]`.
    pub skills: Vec<AgentSkill>,
    pub dressed_equips: Vec<DressedEquip>,
}

#[derive(Debug, Clone, Default)]
pub struct WeaponInfo {
    pub id: u32,
    pub uid: u32,
    pub level: u32,
    pub phase: u32,
    pub modification: u32,
}

// ---------------------------------------------------------------------------
// Extraction
// ---------------------------------------------------------------------------

fn parse_nested(bytes: &[u8]) -> Vec<UfsField> {
    parse_strict(bytes).unwrap_or_default()
}

impl DiscStat {
    fn from_fields(fields: &[UfsField], dm: &Datamine) -> Self {
        let mut s = DiscStat::default();
        for f in fields {
            match f.number {
                n if n == dm.disc_stat.key => s.key = f.as_u32().unwrap_or(0),
                n if n == dm.disc_stat.base_value => s.base_value = f.as_u32().unwrap_or(0),
                n if n == dm.disc_stat.add_value => s.add_value = f.as_u32().unwrap_or(0),
                _ => {}
            }
        }
        s
    }
}

impl DiscInfo {
    fn from_fields(fields: &[UfsField], dm: &Datamine) -> Self {
        let mut d = DiscInfo {
            main_stat: DiscStat::default(),
            ..Default::default()
        };
        for f in fields {
            match f.number {
                n if n == dm.disc_info.uid => d.uid = f.as_u32().unwrap_or(0),
                n if n == dm.disc_info.id => d.id = f.as_u32().unwrap_or(0),
                n if n == dm.disc_info.level => d.level = f.as_u32().unwrap_or(0),
                n if n == dm.disc_info.main_stat => {
                    if let Some(bytes) = f.as_bytes() {
                        d.main_stat = DiscStat::from_fields(&parse_nested(bytes), dm);
                    }
                }
                n if n == dm.disc_info.sub_stats => {
                    if let Some(bytes) = f.as_bytes() {
                        d.sub_stats
                            .push(DiscStat::from_fields(&parse_nested(bytes), dm));
                    }
                }
                _ => {}
            }
        }
        d
    }

    /// Extract all discs from a `GetEquipDataScRsp` message body.
    #[must_use]
    pub fn from_message(fields: &[UfsField], dm: &Datamine) -> Vec<Self> {
        get_repeated_bytes(fields, dm.equip_data.discs)
            .map(|b| Self::from_fields(&parse_nested(b), dm))
            .filter(|d| d.id != 0)
            .collect()
    }
}

impl AgentSkill {
    fn from_fields(fields: &[UfsField], dm: &Datamine) -> Self {
        let mut s = AgentSkill::default();
        for f in fields {
            match f.number {
                n if n == dm.agent_skill.skill_type => s.skill_type = f.as_u32().unwrap_or(0),
                n if n == dm.agent_skill.level => s.level = f.as_u32().unwrap_or(0),
                _ => {}
            }
        }
        s
    }
}

impl DressedEquip {
    fn from_fields(fields: &[UfsField], dm: &Datamine) -> Self {
        let mut e = DressedEquip::default();
        for f in fields {
            match f.number {
                n if n == dm.agent_equip.uid => e.uid = f.as_u32().unwrap_or(0),
                n if n == dm.agent_equip.slot => e.slot = f.as_u32().unwrap_or(0),
                _ => {}
            }
        }
        e
    }
}

impl AgentInfo {
    fn from_fields(fields: &[UfsField], dm: &Datamine) -> Self {
        let mut a = AgentInfo {
            skills: Vec::new(),
            dressed_equips: Vec::new(),
            ..Default::default()
        };
        for f in fields {
            match f.number {
                n if n == dm.agent_info.id => a.id = f.as_u32().unwrap_or(0),
                n if n == dm.agent_info.level => a.level = f.as_u32().unwrap_or(0),
                n if n == dm.agent_info.promotion => a.promotion = f.as_u32().unwrap_or(0),
                n if n == dm.agent_info.weapon_uid => a.weapon_uid = f.as_u32().unwrap_or(0),
                n if n == dm.agent_info.mindscape => a.mindscape = f.as_u32().unwrap_or(0),
                n if n == dm.agent_info.skills => {
                    if let Some(bytes) = f.as_bytes() {
                        a.skills
                            .push(AgentSkill::from_fields(&parse_nested(bytes), dm));
                    }
                }
                n if n == dm.agent_info.dressed_equips => {
                    if let Some(bytes) = f.as_bytes() {
                        a.dressed_equips
                            .push(DressedEquip::from_fields(&parse_nested(bytes), dm));
                    }
                }
                _ => {}
            }
        }
        a
    }

    /// Extract all agents from a `GetAvatarDataScRsp` message body.
    #[must_use]
    pub fn from_message(fields: &[UfsField], dm: &Datamine) -> Vec<Self> {
        get_repeated_bytes(fields, dm.agent_data.agents)
            .map(|b| Self::from_fields(&parse_nested(b), dm))
            .filter(|a| a.id != 0)
            .collect()
    }
}

impl WeaponInfo {
    fn from_fields(fields: &[UfsField], dm: &Datamine) -> Self {
        let mut w = WeaponInfo::default();
        for f in fields {
            match f.number {
                n if n == dm.weapon_info.id => w.id = f.as_u32().unwrap_or(0),
                n if n == dm.weapon_info.uid => w.uid = f.as_u32().unwrap_or(0),
                n if n == dm.weapon_info.level => w.level = f.as_u32().unwrap_or(0),
                n if n == dm.weapon_info.phase => w.phase = f.as_u32().unwrap_or(0),
                n if n == dm.weapon_info.modification => w.modification = f.as_u32().unwrap_or(0),
                _ => {}
            }
        }
        w
    }

    /// Extract all wengines from a `GetWeaponDataScRsp` message body.
    #[must_use]
    pub fn from_message(fields: &[UfsField], dm: &Datamine) -> Vec<Self> {
        get_repeated_bytes(fields, dm.weapon_data.weapons)
            .map(|b| Self::from_fields(&parse_nested(b), dm))
            .filter(|w| w.id != 0)
            .collect()
    }
}

/// Resolve a game id to its ZOD key via the vendored datamine maps.
#[must_use]
pub fn zod_key(maps: &IdMaps, kind: KeyKind, id: u32) -> Option<&str> {
    match kind {
        KeyKind::Character => maps.characters.get(&id).map(String::as_str),
        KeyKind::DiscSet => maps.disc_sets.get(&id).map(String::as_str),
        KeyKind::Wengine => maps.wengines.get(&id).map(String::as_str),
    }
}

#[derive(Debug, Clone, Copy)]
pub enum KeyKind {
    Character,
    DiscSet,
    Wengine,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{write_tag, write_varint};

    fn varint_field(number: u32, value: u64) -> Vec<u8> {
        let mut v = Vec::new();
        write_tag(&mut v, number, 0);
        write_varint(&mut v, value);
        v
    }

    fn bytes_field(number: u32, payload: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        write_tag(&mut v, number, 2);
        write_varint(&mut v, payload.len() as u64);
        v.extend_from_slice(payload);
        v
    }

    fn disc_stat_bytes(dm: &Datamine, key: u32, add_value: u32) -> Vec<u8> {
        let mut v = varint_field(dm.disc_stat.key, key as u64);
        v.extend(varint_field(dm.disc_stat.add_value, add_value as u64));
        v
    }

    #[test]
    fn extracts_discs() {
        let dm = Datamine::load();

        // discInfo: uid=100, id=31041 (WoodpeckerElectro S slot 1), level=15,
        // mainStat key=12103 (atk), subStats: crit_ x2, atk_ x1
        let mut disc = varint_field(dm.disc_info.uid, 100);
        disc.extend(varint_field(dm.disc_info.id, 31041));
        disc.extend(varint_field(dm.disc_info.level, 15));
        disc.extend(bytes_field(
            dm.disc_info.main_stat,
            &disc_stat_bytes(&dm, 12103, 0),
        ));
        disc.extend(bytes_field(
            dm.disc_info.sub_stats,
            &disc_stat_bytes(&dm, 20103, 2),
        ));
        disc.extend(bytes_field(
            dm.disc_info.sub_stats,
            &disc_stat_bytes(&dm, 12102, 1),
        ));

        let mut body = Vec::new();
        body.extend(bytes_field(dm.equip_data.discs, &disc));

        let fields = parse_strict(&body).unwrap();
        let discs = DiscInfo::from_message(&fields, &dm);
        assert_eq!(discs.len(), 1);
        let d = &discs[0];
        assert_eq!(d.uid, 100);
        assert_eq!(d.id, 31041);
        assert_eq!(d.level, 15);
        assert_eq!(d.slot(), 1);
        assert_eq!(d.set_id(), 31000);
        assert_eq!(d.rarity(), 5); // S
        assert_eq!(d.main_stat.key, 12103);
        assert_eq!(d.sub_stats.len(), 2);
        assert_eq!(d.sub_stats[0].key, 20103);
        assert_eq!(d.sub_stats[0].add_value, 2);
    }

    #[test]
    fn extracts_agents() {
        let dm = Datamine::load();

        // agentInfo: id=1021 (Nekomata), level=60, promotion=5, weaponUid=77,
        // mindscape=3, skills[6], dressedEquips[1]
        let mut skills = Vec::new();
        for (i, lvl) in [3u32, 4, 2, 5, 1, 6].into_iter().enumerate() {
            let mut s = varint_field(dm.agent_skill.skill_type, i as u64);
            s.extend(varint_field(dm.agent_skill.level, lvl as u64));
            skills.push(bytes_field(dm.agent_info.skills, &s));
        }
        let mut equip = varint_field(dm.agent_equip.uid, 100);
        equip.extend(varint_field(dm.agent_equip.slot, 1));

        let mut agent = varint_field(dm.agent_info.id, 1021);
        agent.extend(varint_field(dm.agent_info.level, 60));
        agent.extend(varint_field(dm.agent_info.promotion, 5));
        agent.extend(varint_field(dm.agent_info.weapon_uid, 77));
        agent.extend(varint_field(dm.agent_info.mindscape, 3));
        for s in skills {
            agent.extend(s);
        }
        agent.extend(bytes_field(dm.agent_info.dressed_equips, &equip));

        let mut body = Vec::new();
        body.extend(bytes_field(dm.agent_data.agents, &agent));

        let fields = parse_strict(&body).unwrap();
        let agents = AgentInfo::from_message(&fields, &dm);
        assert_eq!(agents.len(), 1);
        let a = &agents[0];
        assert_eq!(a.id, 1021);
        assert_eq!(a.level, 60);
        assert_eq!(a.promotion, 5);
        assert_eq!(a.weapon_uid, 77);
        assert_eq!(a.mindscape, 3);
        assert_eq!(a.skills.len(), 6);
        assert_eq!(a.skills[4].level, 1); // core
        assert_eq!(a.dressed_equips.len(), 1);
        assert_eq!(a.dressed_equips[0].uid, 100);
    }

    #[test]
    fn extracts_wengines() {
        let dm = Datamine::load();

        // weaponInfo: id=12001, uid=55, level=60, phase=5, modification=3
        let mut w = varint_field(dm.weapon_info.id, 12001);
        w.extend(varint_field(dm.weapon_info.uid, 55));
        w.extend(varint_field(dm.weapon_info.level, 60));
        w.extend(varint_field(dm.weapon_info.phase, 5));
        w.extend(varint_field(dm.weapon_info.modification, 3));

        let mut body = Vec::new();
        body.extend(bytes_field(dm.weapon_data.weapons, &w));

        let fields = parse_strict(&body).unwrap();
        let weapons = WeaponInfo::from_message(&fields, &dm);
        assert_eq!(weapons.len(), 1);
        assert_eq!(weapons[0].id, 12001);
        assert_eq!(weapons[0].uid, 55);
        assert_eq!(weapons[0].level, 60);
        assert_eq!(weapons[0].phase, 5);
        assert_eq!(weapons[0].modification, 3);
    }

    #[test]
    fn id_maps_resolve_known_ids() {
        let maps = IdMaps::load();
        assert_eq!(zod_key(&maps, KeyKind::Character, 1021), Some("Nekomata"));
        assert_eq!(
            zod_key(&maps, KeyKind::DiscSet, 31000),
            Some("WoodpeckerElectro")
        );
        assert_eq!(
            zod_key(&maps, KeyKind::Wengine, 12001),
            Some("LunarPleniluna")
        );
        assert_eq!(zod_key(&maps, KeyKind::Character, 9999), None);
    }

    #[test]
    fn empty_message_yields_nothing() {
        let dm = Datamine::load();
        let fields: Vec<UfsField> = vec![];
        assert!(DiscInfo::from_message(&fields, &dm).is_empty());
        assert!(AgentInfo::from_message(&fields, &dm).is_empty());
        assert!(WeaponInfo::from_message(&fields, &dm).is_empty());
    }
}
