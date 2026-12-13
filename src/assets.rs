//! Assets embedded in the executable: the protocol pair and optimizer metadata.
//!
//! The protocol pair (`datamine.json` + `nap.json`) changes with every game
//! patch; the `protocol-pair` crate parses and checks it, and
//! `cargo xtask update-assets` refreshes it (see `assets/README.md`).

use protocol_pair::ProtocolPair;
use serde::Deserialize;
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
        serde_json::from_str::<LockMetadata<'_>>(include_str!("../assets/lock.json"))
            .expect("invalid version metadata in assets/lock.json")
    });
    &META
}

/// Game version targeted by the protocol pair embedded in this executable.
#[must_use]
pub fn game_version() -> &'static str {
    lock_metadata().game_version
}

/// Zenless Optimizer version pinned by `assets/lock.json`.
#[must_use]
pub fn optimizer_version() -> &'static str {
    lock_metadata().optimizer_version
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

    #[test]
    fn pinned_versions_load_from_lock() {
        let lock: serde_json::Value =
            serde_json::from_str(include_str!("../assets/lock.json")).unwrap();
        assert_eq!(super::game_version(), lock["gameVersion"].as_str().unwrap());
        assert_eq!(
            super::optimizer_version(),
            lock["optimizerVersion"].as_str().unwrap()
        );
        assert!(!super::game_version().trim().is_empty());
        assert!(!super::optimizer_version().trim().is_empty());
    }
}
