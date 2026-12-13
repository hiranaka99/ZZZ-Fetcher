//! Assets embedded in the executable: the protocol pair and optimizer metadata.
//!
//! The protocol pair (`datamine.json` + `nap.json`) changes with every game
//! patch; the `protocol-pair` crate parses and checks it, and
//! `cargo xtask update-assets` refreshes it (see `assets/README.md`).

use protocol_pair::ProtocolPair;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::LazyLock;

/// Game version targeted by the protocol pair embedded in this executable.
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

/// The protocol pair embedded in this executable, parsed and checked once.
pub fn embedded_pair() -> &'static ProtocolPair {
    static PAIR: LazyLock<ProtocolPair> = LazyLock::new(|| {
        ProtocolPair::parse(
            include_bytes!("../assets/datamine.json"),
            include_bytes!("../assets/nap.json"),
        )
        .unwrap_or_else(|err| panic!("bundled protocol pair is inconsistent: {err}"))
    });
    &PAIR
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

#[derive(Debug, Deserialize)]
pub struct CharacterMetadata {
    pub key: String,
    pub specialty: Specialty,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize)]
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
    #[test]
    fn embedded_pair_loads() {
        assert!(super::embedded_pair().regions().next().is_some());
    }
}
