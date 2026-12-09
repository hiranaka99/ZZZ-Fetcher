//! Embedded game assets: field numbers, command IDs and per-region XOR-pad seeds.
//!
//! `datamine.json` is a vendored snapshot of the protocol datamine maintained by
//! AleXu224/zzz_packet_capture. When the game updates its protocol these values
//! may change; refresh the file (and `nap.json`) to keep the fetcher working.

use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::LazyLock;

/// Game version targeted by the protocol assets embedded in this executable.
#[cfg(windows)]
pub fn game_version() -> &'static str {
    #[derive(Deserialize)]
    struct VersionMetadata<'a> {
        #[serde(rename = "gameVersion")]
        game_version: &'a str,
    }
    static VERSION: LazyLock<&str> = LazyLock::new(|| {
        serde_json::from_str::<VersionMetadata<'_>>(include_str!("../assets/lock.json"))
            .expect("invalid game version in assets/lock.json")
            .game_version
    });
    *VERSION
}

#[derive(Debug, Deserialize)]
pub struct Datamine {
    #[serde(rename = "xorSeeds")]
    pub xor_seeds: BTreeMap<String, String>,

    #[serde(rename = "cmdPlayerGetTokenScRsp")]
    pub cmd_player_get_token_sc_rsp: u16,
    #[serde(rename = "cmdGetEquipDataScRsp")]
    pub cmd_get_equip_data_sc_rsp: u16,
    #[serde(rename = "cmdGetWeaponDataScRsp")]
    pub cmd_get_weapon_data_sc_rsp: u16,
    #[serde(rename = "cmdGetAvatarDataScRsp")]
    pub cmd_get_avatar_data_sc_rsp: u16,

    #[serde(rename = "agentData")]
    pub agent_data: AgentData,
    #[serde(rename = "agentInfo")]
    pub agent_info: AgentInfo,
    #[serde(rename = "agentSkill")]
    pub agent_skill: AgentSkill,
    #[serde(rename = "agentEquip")]
    pub agent_equip: AgentEquip,

    #[serde(rename = "equipData")]
    pub equip_data: EquipData,
    #[serde(rename = "discInfo")]
    pub disc_info: DiscInfo,
    #[serde(rename = "discStat")]
    pub disc_stat: DiscStat,

    #[serde(rename = "weaponData")]
    pub weapon_data: WeaponData,
    #[serde(rename = "weaponInfo")]
    pub weapon_info: WeaponInfo,
}

#[derive(Debug, Deserialize)]
pub struct AgentData {
    pub agents: u32,
}

#[derive(Debug, Deserialize)]
pub struct AgentInfo {
    pub id: u32,
    pub level: u32,
    pub promotion: u32,
    #[serde(rename = "weaponUid")]
    pub weapon_uid: u32,
    pub mindscape: u32,
    pub skills: u32,
    #[serde(rename = "dressed_equips", alias = "dressedEquips")]
    pub dressed_equips: u32,
}

#[derive(Debug, Deserialize)]
pub struct AgentSkill {
    pub skill_type: u32,
    pub level: u32,
}

#[derive(Debug, Deserialize)]
pub struct AgentEquip {
    pub uid: u32,
}

#[derive(Debug, Deserialize)]
pub struct EquipData {
    pub discs: u32,
}

#[derive(Debug, Deserialize)]
pub struct DiscInfo {
    pub uid: u32,
    pub id: u32,
    pub level: u32,
    #[serde(rename = "mainStat")]
    pub main_stat: u32,
    #[serde(rename = "subStats")]
    pub sub_stats: u32,
}

#[derive(Debug, Deserialize)]
pub struct DiscStat {
    pub key: u32,
    pub add_value: u32,
}

#[derive(Debug, Deserialize)]
pub struct WeaponData {
    pub weapons: u32,
}

#[derive(Debug, Deserialize)]
pub struct WeaponInfo {
    pub id: u32,
    pub uid: u32,
    pub level: u32,
    pub phase: u32,
    pub modification: u32,
}

impl Datamine {
    /// The embedded datamine, parsed once.
    #[must_use]
    pub fn get() -> &'static Self {
        static DATAMINE: LazyLock<Datamine> = LazyLock::new(|| {
            serde_json::from_str(include_str!("../assets/datamine.json"))
                .expect("invalid datamine.json")
        });
        &DATAMINE
    }
}

/// ID -> ZOD key maps, vendored from the zenless-optimizer datamine
/// (`libs/zzz/dm/src/dm/{character,disc,wengine}` in hiranaka99/zzz-optimizer).
/// These are the exact keys the optimizer's schemas accept; refresh them from
/// that repo when new content ships.
#[derive(Debug)]
pub struct IdMaps {
    pub characters: BTreeMap<u32, CharacterMetadata>,
    pub disc_sets: BTreeMap<u32, String>,
    pub wengines: BTreeMap<u32, String>,
}

#[derive(Debug, serde::Deserialize)]
pub struct CharacterMetadata {
    pub key: String,
    pub specialty: Specialty,
}
#[derive(Debug, Clone, Copy, serde::Deserialize, serde::Serialize)]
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

impl IdMaps {
    /// The embedded ID maps, parsed once.
    pub fn get() -> &'static Self {
        static MAPS: LazyLock<IdMaps> = LazyLock::new(|| IdMaps {
            characters: serde_json::from_str(include_str!("../assets/characterMap.json"))
                .expect("invalid character metadata"),
            disc_sets: serde_json::from_str(include_str!("../assets/discIdMap.json"))
                .expect("invalid disc IDs"),
            wengines: serde_json::from_str(include_str!("../assets/wengineIdMap.json"))
                .expect("invalid W-Engine IDs"),
        });
        &MAPS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_embedded_datamine() {
        let d = Datamine::get();
        let proto = crate::proto::Protocol::get();
        for cmd in [
            d.cmd_player_get_token_sc_rsp,
            d.cmd_get_equip_data_sc_rsp,
            d.cmd_get_weapon_data_sc_rsp,
            d.cmd_get_avatar_data_sc_rsp,
        ] {
            assert!(
                proto.entry_by_cmd(cmd).is_some(),
                "datamine command {cmd} absent from nap.json"
            );
        }
        assert!(!d.xor_seeds.is_empty());
        let equip = proto.entry_by_cmd(d.cmd_get_equip_data_sc_rsp).unwrap();
        let disc_type = &equip
            .fields
            .iter()
            .find(|f| f.number == d.equip_data.discs)
            .unwrap()
            .ty;
        let disc = proto.entry_by_name(disc_type).unwrap();
        for number in [
            d.disc_info.uid,
            d.disc_info.id,
            d.disc_info.level,
            d.disc_info.main_stat,
            d.disc_info.sub_stats,
        ] {
            assert!(disc.fields.iter().any(|f| f.number == number));
        }
    }
}
