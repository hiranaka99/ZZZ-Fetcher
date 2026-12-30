//! Assets embedded in the executable: the protocol pair and optimizer metadata.
//!
//! The protocol pair (`datamine.json` + `nap.json`) changes with every game
//! patch; the `protocol-pair` crate parses and checks it, and
//! `cargo xtask update-assets` refreshes it (see `assets/README.md`).

use protocol_pair::ProtocolPair;
use serde::Deserialize;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::LazyLock;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LockMetadata<'a> {
    game_version: &'a str,
    optimizer_version: &'a str,
}

fn lock_metadata() -> &'static LockMetadata<'static> {
    static META: LazyLock<LockMetadata<'static>> = LazyLock::new(|| {
        serde_json::from_str::<LockMetadata<'_>>(include_str!("../../../assets/lock.json"))
            .expect("invalid version metadata in assets/lock.json")
    });
    &META
}

/// Game version targeted by the protocol pair embedded in this executable.
#[must_use]
pub fn game_version() -> &'static str {
    lock_metadata().game_version
}

/// Zenless Companion version pinned by `assets/lock.json`.
#[must_use]
pub fn optimizer_version() -> &'static str {
    lock_metadata().optimizer_version
}

/// The protocol pair embedded in this executable, parsed and checked once.
pub fn embedded_pair() -> &'static ProtocolPair {
    static PAIR: LazyLock<ProtocolPair> = LazyLock::new(|| {
        ProtocolPair::parse(
            include_bytes!("../../../assets/datamine.json"),
            include_bytes!("../../../assets/nap.json"),
        )
        .unwrap_or_else(|err| panic!("bundled protocol pair is inconsistent: {err}"))
    });
    &PAIR
}

/// ID -> ZOD key maps, vendored from the Zenless Companion datamine
/// (`libs/zzz/dm/src/dm/{character,disc,wengine}` in hiranaka99/zenless-companion).
/// These are the exact keys the optimizer's schemas accept; refresh them from
/// that repo when new content ships.
#[derive(Debug)]
pub struct IdMaps {
    pub characters: BTreeMap<u32, CharacterMetadata>,
    pub disc_sets: BTreeMap<u32, String>,
    pub wengines: BTreeMap<u32, String>,
}

#[derive(Debug, Deserialize)]
pub struct CharacterMetadata {
    pub key: String,
    pub specialty: Specialty,
}
pub use live_import_contract::Specialty;

impl IdMaps {
    /// The embedded ID maps, parsed once.
    pub fn get() -> &'static Self {
        static MAPS: LazyLock<IdMaps> = LazyLock::new(|| IdMaps {
            characters: serde_json::from_str(include_str!("../../../assets/characterMap.json"))
                .expect("invalid character metadata"),
            disc_sets: serde_json::from_str(include_str!("../../../assets/discIdMap.json"))
                .expect("invalid disc IDs"),
            wengines: serde_json::from_str(include_str!("../../../assets/wengineIdMap.json"))
                .expect("invalid W-Engine IDs"),
        });
        &MAPS
    }
}

/// Names that differ from their key split into words. New game content reads
/// well enough without an entry here.
const NAMES: &[(&str, &str)] = &[
    ("OrphieMagus", "Orphie & Magus"),
    ("Soldier0Anby", "Soldier 0 - Anby"),
    ("StarlightBilly", "Starlight - Billy"),
    ("BranchBladeSong", "Branch & Blade Song"),
    ("PhaethonsMelody", "Phaethon's Melody"),
    ("DawnsBloom", "Dawn's Bloom"),
    ("NotesFromTheChained", "Notes From the Chained"),
    ("LunarPleniluna", "[Lunar] Pleniluna"),
    ("LunarDecrescent", "[Lunar] Decrescent"),
    ("LunarNoviluna", "[Lunar] Noviluna"),
    ("LunarSemiluna", "[Lunar] Semiluna"),
    ("ReverbMarkI", "[Reverb] Mark I"),
    ("ReverbMarkII", "[Reverb] Mark II"),
    ("ReverbMarkIII", "[Reverb] Mark III"),
    ("VortexRevolver", "[Vortex] Revolver"),
    ("VortexArrow", "[Vortex] Arrow"),
    ("VortexHatchet", "[Vortex] Hatchet"),
    ("MagneticStormAlpha", "[Magnetic Storm] Alpha"),
    ("MagneticStormBravo", "[Magnetic Storm] Bravo"),
    ("MagneticStormCharlie", "[Magnetic Storm] Charlie"),
    ("IdentityBase", "[Identity] Base"),
    ("IdentityInflection", "[Identity] Inflection"),
    ("CinderCobalt", "[Cinder] Cobalt"),
    ("ElectroLipGloss", "Electro-Lip Gloss"),
    ("DrillRigRedAxis", "Drill Rig - Red Axis"),
    ("PeacekeeperSpecialized", "Peacekeeper - Specialized"),
    ("GrillOWisp", "Grill O'Wisp"),
    ("KrakensCradle", "Kraken's Cradle"),
    ("IceJadeTeapot", "Ice-Jade Teapot"),
    ("HalfSugarBunny", "Half-Sugar Bunny"),
    ("RoaringFurnace", "Roaring Fur-nace"),
    ("KnightsExtolment", "Knight's Extolment"),
];

/// The English name of an Agent, W-Engine or Drive Disc set, from its ZOD key.
pub fn display_name(key: &str) -> Cow<'static, str> {
    if let Some((_, name)) = NAMES.iter().find(|(named, _)| *named == key) {
        return (*name).into();
    }
    let characters: Vec<_> = key.chars().collect();
    let mut words = vec![String::new()];
    for (index, character) in characters.iter().enumerate() {
        let starts_word = index > 0 && {
            let previous = characters[index - 1];
            let next = characters.get(index + 1);
            (character.is_uppercase()
                && (!previous.is_uppercase() || next.is_some_and(|next| next.is_lowercase())))
                || (character.is_ascii_digit() && !previous.is_ascii_digit())
        };
        if starts_word {
            words.push(String::new());
        }
        words.last_mut().expect("one word").push(*character);
    }
    for word in words.iter_mut().skip(1) {
        if matches!(word.as_str(), "Of" | "The" | "In" | "To" | "And") {
            *word = word.to_lowercase();
        }
    }
    words.join(" ").into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_keys_read_as_the_names_in_the_game() {
        for (key, name) in [
            ("Hugo", "Hugo"),
            ("ZhuYuan", "Zhu Yuan"),
            ("Soldier11", "Soldier 11"),
            ("Soldier0Anby", "Soldier 0 - Anby"),
            ("KingOfTheSummit", "King of the Summit"),
            ("TheBrimstone", "The Brimstone"),
            ("DemaraBatteryMarkII", "Demara Battery Mark II"),
            ("RiotSuppressorMarkVI", "Riot Suppressor Mark VI"),
            ("KrakensCradle", "Kraken's Cradle"),
        ] {
            assert_eq!(display_name(key), name);
        }
        // An entry for a key the game data no longer has would go unnoticed.
        let maps = IdMaps::get();
        for (key, _) in NAMES {
            assert!(
                maps.characters.values().any(|agent| agent.key == *key)
                    || maps.disc_sets.values().any(|set| set == key)
                    || maps.wengines.values().any(|engine| engine == key),
                "{key}"
            );
        }
    }

    #[test]
    fn embedded_pair_loads() {
        assert!(super::embedded_pair().regions().next().is_some());
    }

    #[test]
    fn pinned_versions_load_from_lock() {
        let lock: serde_json::Value =
            serde_json::from_str(include_str!("../../../assets/lock.json")).unwrap();
        assert_eq!(super::game_version(), lock["gameVersion"].as_str().unwrap());
        assert_eq!(
            super::optimizer_version(),
            lock["optimizerVersion"].as_str().unwrap()
        );
        assert!(!super::game_version().trim().is_empty());
        assert!(!super::optimizer_version().trim().is_empty());
    }
}
