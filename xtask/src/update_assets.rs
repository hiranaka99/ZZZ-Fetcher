use crate::Result;
use clap::Args as ClapArgs;
use indexmap::IndexMap;
use regex::Regex;
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

/// Per-character source: its URL holds `{key}` and is fetched once for every
/// character in `characterIds`. Its pinned hash covers the whole set.
const CHARACTER_STATS: &str = "characterStats";
const KEY_PLACEHOLDER: &str = "{key}";

const ROLES: &[&str] = &[
    "attack", "stun", "anomaly", "support", "defense", "rupture", "armorer",
];

#[derive(ClapArgs)]
pub struct Args {
    /// Validate the bundled snapshot offline
    #[arg(long, conflicts_with = "refresh", required_unless_present = "refresh")]
    check: bool,
    /// Download and regenerate the pinned snapshot
    #[arg(long, conflicts_with = "check", required_unless_present = "check")]
    refresh: bool,
    /// Explicitly accept reviewed upstream source checksum changes during --refresh
    #[arg(long)]
    accept_new_hashes: bool,
}

// Keep the pinned order on disk. A duplicate must never silently replace a checksum.
fn unique_map<'de, D: Deserializer<'de>, V: Deserialize<'de>>(
    deserializer: D,
) -> std::result::Result<IndexMap<String, V>, D::Error> {
    struct MapVisitor<V>(std::marker::PhantomData<V>);
    impl<'de, V: Deserialize<'de>> Visitor<'de> for MapVisitor<V> {
        type Value = IndexMap<String, V>;
        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a JSON object with unique keys")
        }
        fn visit_map<A: MapAccess<'de>>(
            self,
            mut access: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            let mut entries = IndexMap::new();
            while let Some((key, value)) = access.next_entry::<String, V>()? {
                if entries.insert(key, value).is_some() {
                    return Err(serde::de::Error::custom("duplicate asset key"));
                }
            }
            Ok(entries)
        }
    }
    deserializer.deserialize_map(MapVisitor(std::marker::PhantomData))
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LockFile {
    game_version: String,
    optimizer_version: String,
    protocol_revision: String,
    optimizer_revision: String,
    #[serde(deserialize_with = "unique_map")]
    sources: IndexMap<String, SourcePin>,
    #[serde(deserialize_with = "unique_map")]
    files: IndexMap<String, String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct SourcePin {
    url: String,
    #[serde(default)]
    sha256: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct CharacterMeta {
    key: String,
    specialty: String,
}

/// The fields read from an optimizer `Data/Characters/<Key>.json` stats file.
#[derive(Debug, Deserialize)]
struct CharacterStats {
    id: String,
    specialty: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiscRollRule {
    low: u32,
    high: u32,
    num_upgrades: u32,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OptimizerContract {
    #[serde(deserialize_with = "unique_map")]
    disc_max_level: IndexMap<String, u32>,
    #[serde(deserialize_with = "unique_map")]
    disc_rolls: IndexMap<String, DiscRollRule>,
    #[serde(deserialize_with = "unique_map")]
    main_stats_by_slot: IndexMap<String, Vec<String>>,
    substats: Vec<String>,
    specialties: Vec<String>,
    milestone_max_level: Vec<u32>,
    skill_caps_by_level: Vec<u32>,
    core_caps_by_level: Vec<u32>,
}

pub fn run(root: &Path, args: Args) -> Result {
    if args.check && args.accept_new_hashes {
        return Err("--accept-new-hashes requires --refresh".to_owned());
    }

    let assets_dir = root.join("assets");
    let lock_path = assets_dir.join("lock.json");
    let lock_text = fs::read_to_string(&lock_path)
        .map_err(|err| format!("failed to read {}: {err}", lock_path.display()))?;
    let mut lock: LockFile = serde_json::from_str(&lock_text)
        .map_err(|err| format!("invalid {}: {err}", lock_path.display()))?;

    for (name, pin) in lock.sources.iter() {
        let revision = if matches!(name.as_str(), "datamine" | "protocol") {
            &lock.protocol_revision
        } else {
            &lock.optimizer_revision
        };
        if !pin.url.contains(revision.as_str()) {
            return Err(format!(
                "source URL does not match its pinned revision: {name}"
            ));
        }
        if (name == CHARACTER_STATS) != pin.url.contains(KEY_PLACEHOLDER) {
            return Err(format!(
                "only {CHARACTER_STATS} may use the {KEY_PLACEHOLDER} URL placeholder: {name}"
            ));
        }
    }

    if args.refresh {
        refresh(&assets_dir, &lock_path, &mut lock, args.accept_new_hashes)?;
    } else {
        let mut files = IndexMap::new();
        for (name, expected) in lock.files.iter() {
            let data = fs::read(assets_dir.join(name))
                .map_err(|err| format!("failed to read assets/{name}: {err}"))?;
            if digest(&data) != *expected {
                return Err(format!("bundled asset checksum mismatch: {name}"));
            }
            files.insert(name.to_owned(), data);
        }
        validate(&files)?;
    }

    println!("Asset checksums, metadata coverage, and protocol layouts verified.");
    Ok(())
}

fn encoded<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    let mut out = serde_json::to_string_pretty(value)
        .map_err(|err| format!("JSON serialization failed: {err}"))?;
    out.push('\n');
    Ok(out.into_bytes())
}

fn digest(data: &[u8]) -> String {
    let hash = Sha256::digest(data);
    let mut hex = String::with_capacity(hash.len() * 2);
    for byte in hash {
        use std::fmt::Write;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn normalize_lf(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        if data[i] == b'\r' && i + 1 < data.len() && data[i + 1] == b'\n' {
            out.push(b'\n');
            i += 2;
        } else {
            out.push(data[i]);
            i += 1;
        }
    }
    out
}

fn extract_ts_array(source: &str, name: &str) -> Result<Vec<String>> {
    let pattern = format!(
        r"export const {}\s*=\s*\[([\s\S]*?)\]\s*as const",
        regex::escape(name)
    );
    let re = Regex::new(&pattern).map_err(|err| err.to_string())?;
    let body = re
        .captures(source)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str())
        .ok_or_else(|| format!("upstream array changed: {name}"))?;
    let comment_re = Regex::new(r"//[^\n]*").map_err(|err| err.to_string())?;
    let cleaned = comment_re.replace_all(body, "");
    let item_re = Regex::new(r"'([^']+)'").map_err(|err| err.to_string())?;
    Ok(item_re
        .captures_iter(&cleaned)
        .map(|c| c[1].to_owned())
        .collect())
}

fn extract_contract(
    disc_source: &str,
    char_source: &str,
    common_source: &str,
) -> Result<OptimizerContract> {
    let elements = extract_ts_array(disc_source, "allElementalDmgMainStatKeys")?;
    let slot_re = Regex::new(r"'([1-6])':\s*\[([^\]]+)\]").map_err(|err| err.to_string())?;
    let quote_re = Regex::new(r"'([^']+)'").map_err(|err| err.to_string())?;

    let mut slots = IndexMap::new();
    for cap in slot_re.captures_iter(disc_source) {
        let key = cap[1].to_owned();
        let body = &cap[2];
        let mut stats: Vec<String> = quote_re
            .captures_iter(body)
            .map(|c| c[1].to_owned())
            .collect();
        if body.contains("...allElementalDmgMainStatKeys") {
            stats.extend(elements.iter().cloned());
        }
        slots.insert(key, stats);
    }

    let level_table_re = Regex::new(r"export const discMaxLevel[\s\S]*?=\s*\{([^}]+)\}")
        .map_err(|err| err.to_string())?;
    let level_table = level_table_re
        .captures(disc_source)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str())
        .ok_or_else(|| "upstream disc level table changed".to_owned())?;
    let level_re = Regex::new(r"([SAB]):\s*(\d+),").map_err(|err| err.to_string())?;
    let mut levels = IndexMap::new();
    for cap in level_re.captures_iter(level_table) {
        let rank = cap[1].to_owned();
        let level: u32 = cap[2].parse().map_err(|err| format!("bad level: {err}"))?;
        levels.insert(rank, level);
    }

    let rolls_re =
        Regex::new(r"([SAB]):\s*\{\s*low:\s*(\d+),\s*high:\s*(\d+),\s*numUpgrades:\s*(\d+)\s*\}")
            .map_err(|err| err.to_string())?;
    let mut rolls = IndexMap::new();
    for cap in rolls_re.captures_iter(disc_source) {
        let rank = cap[1].to_owned();
        let rule = DiscRollRule {
            low: cap[2].parse().map_err(|err| format!("bad low: {err}"))?,
            high: cap[3].parse().map_err(|err| format!("bad high: {err}"))?,
            num_upgrades: cap[4]
                .parse()
                .map_err(|err| format!("bad numUpgrades: {err}"))?,
        };
        rolls.insert(rank, rule);
    }

    if slots.len() != 6 || levels.len() != 3 || rolls.len() != 3 {
        return Err("upstream disc rules changed; review contract extraction".to_owned());
    }

    let milestone_re = Regex::new(r"export const milestoneMaxLevelLow\s*=\s*\[([^\]]+)\]")
        .map_err(|err| err.to_string())?;
    let milestone_body = milestone_re
        .captures(common_source)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str())
        .ok_or_else(|| "upstream promotion limits changed".to_owned())?;
    let num_re = Regex::new(r"\d+").map_err(|err| err.to_string())?;
    let mut milestones: Vec<u32> = num_re
        .find_iter(milestone_body)
        .map(|m| m.as_str().parse::<u32>())
        .collect::<std::result::Result<_, _>>()
        .map_err(|err| format!("bad milestone number: {err}"))?;
    milestones.push(60);

    let extract_caps = |function: &str| -> Result<Vec<u32>> {
        let fn_re = Regex::new(&format!(
            r"export function {}\([^)]*\)\s*\{{([^}}]+)\}}",
            regex::escape(function)
        ))
        .map_err(|err| err.to_string())?;
        let body = fn_re
            .captures(common_source)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str())
            .ok_or_else(|| format!("upstream skill limits changed: {function}"))?;
        let threshold_re =
            Regex::new(r"if \(level < (\d+)\) return (\d+)").map_err(|err| err.to_string())?;
        let thresholds: Vec<(u32, u32)> = threshold_re
            .captures_iter(body)
            .map(|c| {
                let threshold = c[1].parse::<u32>()?;
                let value = c[2].parse::<u32>()?;
                Ok((threshold, value))
            })
            .collect::<std::result::Result<_, std::num::ParseIntError>>()
            .map_err(|err| format!("bad threshold in {function}: {err}"))?;
        let final_re = Regex::new(r"return (\d+)\s*$").map_err(|err| err.to_string())?;
        let final_val: u32 = final_re
            .captures(body.trim())
            .and_then(|c| c.get(1))
            .ok_or_else(|| format!("upstream skill limit shape changed: {function}"))?
            .as_str()
            .parse()
            .map_err(|err| format!("bad final value in {function}: {err}"))?;
        if thresholds.is_empty() {
            return Err(format!("upstream skill limit shape changed: {function}"));
        }
        Ok((1..=60)
            .map(|level| {
                thresholds
                    .iter()
                    .find(|(threshold, _)| level < *threshold)
                    .map_or(final_val, |(_, value)| *value)
            })
            .collect())
    };

    Ok(OptimizerContract {
        disc_max_level: levels,
        disc_rolls: rolls,
        main_stats_by_slot: slots,
        substats: extract_ts_array(disc_source, "allDiscSubStatKeys")?,
        specialties: extract_ts_array(char_source, "allSpecialtyKeys")?,
        milestone_max_level: milestones,
        skill_caps_by_level: extract_caps("skillByLevel")?,
        core_caps_by_level: extract_caps("coreByLevel")?,
    })
}

fn validate_rolls(rules: &OptimizerContract) -> Result {
    for rank in ["S", "A", "B"] {
        let (Some(rule), Some(max)) = (rules.disc_rolls.get(rank), rules.disc_max_level.get(rank))
        else {
            return Err(format!("missing disc rules for {rank}"));
        };
        if rule.low.checked_add(1) != Some(rule.high) || rule.num_upgrades != max / 3 {
            return Err(format!(
                "disc roll limits for {rank} changed, review optimizer validation"
            ));
        }
    }
    Ok(())
}

fn validate(files: &IndexMap<String, Vec<u8>>) -> Result {
    let bundled = |name: &str| -> Result<&[u8]> {
        files
            .get(name)
            .map(Vec::as_slice)
            .ok_or_else(|| format!("missing bundled asset: {name}"))
    };
    // The app runs the same check on the pair it embeds.
    protocol_pair::ProtocolPair::parse(bundled("datamine.json")?, bundled("nap.json")?)
        .map_err(|err| format!("incompatible protocol pair: {err}"))?;

    let characters: BTreeMap<String, CharacterMeta> = serde_json::from_slice(
        files
            .get("characterMap.json")
            .ok_or_else(|| "missing characterMap.json".to_owned())?,
    )
    .map_err(|err| format!("invalid characterMap.json: {err}"))?;
    for (key, metadata) in &characters {
        let valid_key = !key.is_empty() && key.bytes().all(|b| b.is_ascii_digit());
        if !valid_key || metadata.key.is_empty() || !ROLES.contains(&metadata.specialty.as_str()) {
            return Err(format!("invalid character metadata {key}"));
        }
    }

    for name in ["discIdMap.json", "wengineIdMap.json"] {
        let map: BTreeMap<String, String> =
            serde_json::from_slice(files.get(name).ok_or_else(|| format!("missing {name}"))?)
                .map_err(|err| format!("invalid {name}: {err}"))?;
        if map
            .iter()
            .any(|(k, v)| k.is_empty() || !k.bytes().all(|b| b.is_ascii_digit()) || v.is_empty())
        {
            return Err(format!("invalid ID map {name}"));
        }
    }

    let rules: OptimizerContract = serde_json::from_slice(
        files
            .get("optimizer-contract.json")
            .ok_or_else(|| "missing optimizer-contract.json".to_owned())?,
    )
    .map_err(|err| format!("invalid optimizer-contract.json: {err}"))?;
    if rules.disc_max_level.len() != 3
        || rules.disc_rolls.len() != 3
        || rules.main_stats_by_slot.len() != 6
    {
        return Err("invalid optimizer-contract.json dimensions".to_owned());
    }
    validate_rolls(&rules)?;
    if characters
        .values()
        .any(|meta| !rules.specialties.contains(&meta.specialty))
    {
        return Err("character specialty absent from consumer contract".to_owned());
    }

    Ok(())
}

fn fetch_bytes(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>> {
    let response = agent
        .get(url)
        .header("User-Agent", "zzz-fetcher-asset-update")
        .call()
        .map_err(|err| format!("HTTP request failed for {url}: {err}"))?;
    let mut bytes = Vec::new();
    response
        .into_body()
        .into_reader()
        .read_to_end(&mut bytes)
        .map_err(|err| format!("failed reading response body for {url}: {err}"))?;
    Ok(bytes)
}

/// Records a fetched source's checksum, refusing an unreviewed change.
fn accept_checksum(name: &str, pin: &mut SourcePin, checksum: String, accept: bool) -> Result {
    if !accept && pin.sha256.as_deref() != Some(checksum.as_str()) {
        return Err(format!(
            "source checksum changed: {name}; review pins before --accept-new-hashes"
        ));
    }
    pin.sha256 = Some(checksum);
    Ok(())
}

fn refresh(
    assets_dir: &Path,
    lock_path: &Path,
    lock: &mut LockFile,
    accept_hashes: bool,
) -> Result {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .build();
    let agent = ureq::Agent::new_with_config(config);

    let mut sources: HashMap<String, Vec<u8>> = HashMap::new();
    for (name, pin) in lock.sources.iter_mut() {
        if name == CHARACTER_STATS {
            continue;
        }
        let data = fetch_bytes(&agent, &pin.url)?;
        accept_checksum(name, pin, digest(&data), accept_hashes)?;
        sources.insert(name.to_owned(), data);
    }

    let char_ids_bytes = sources
        .get("characterIds")
        .ok_or_else(|| "missing source characterIds".to_owned())?;
    let keys: BTreeMap<String, String> = serde_json::from_slice(char_ids_bytes)
        .map_err(|err| format!("invalid characterIds JSON: {err}"))?;

    let stats_pin = lock
        .sources
        .get_mut(CHARACTER_STATS)
        .ok_or_else(|| format!("missing source {CHARACTER_STATS}"))?;
    let mut manifest = String::new();
    let mut metadata = IndexMap::with_capacity(keys.len());
    for (game_id, key) in &keys {
        let url = stats_pin.url.replace(KEY_PLACEHOLDER, key);
        let data = fetch_bytes(&agent, &url)
            .map_err(|err| format!("no optimizer stats for character {key} ({game_id}): {err}"))?;
        let stats: CharacterStats = serde_json::from_slice(&data)
            .map_err(|err| format!("invalid optimizer stats for {key}: {err}"))?;
        if stats.id != *game_id {
            return Err(format!(
                "optimizer stats for {key} name game id {}, expected {game_id}",
                stats.id
            ));
        }
        manifest.push_str(&format!("{key} {}\n", digest(&data)));
        metadata.insert(
            game_id.to_owned(),
            CharacterMeta {
                key: key.to_owned(),
                specialty: stats.specialty,
            },
        );
    }
    accept_checksum(
        CHARACTER_STATS,
        stats_pin,
        digest(manifest.as_bytes()),
        accept_hashes,
    )?;

    metadata.sort_by_key(|id, _| id.parse::<u64>().unwrap_or(u64::MAX));
    let character_map_bytes = encoded(&metadata)?;

    let disc_rules = std::str::from_utf8(
        sources
            .get("discRules")
            .ok_or_else(|| "missing source discRules".to_owned())?,
    )
    .map_err(|err| format!("discRules is not valid UTF-8: {err}"))?;
    let char_rules = std::str::from_utf8(
        sources
            .get("characterRules")
            .ok_or_else(|| "missing source characterRules".to_owned())?,
    )
    .map_err(|err| format!("characterRules is not valid UTF-8: {err}"))?;
    let common_rules = std::str::from_utf8(
        sources
            .get("commonRules")
            .ok_or_else(|| "missing source commonRules".to_owned())?,
    )
    .map_err(|err| format!("commonRules is not valid UTF-8: {err}"))?;
    let contract_bytes = encoded(&extract_contract(disc_rules, char_rules, common_rules)?)?;

    let ordered_files = IndexMap::from([
        (
            "datamine.json".to_owned(),
            normalize_lf(
                sources
                    .get("datamine")
                    .ok_or_else(|| "missing source datamine".to_owned())?,
            ),
        ),
        (
            "nap.json".to_owned(),
            normalize_lf(
                sources
                    .get("protocol")
                    .ok_or_else(|| "missing source protocol".to_owned())?,
            ),
        ),
        (
            "discIdMap.json".to_owned(),
            normalize_lf(
                sources
                    .get("discIds")
                    .ok_or_else(|| "missing source discIds".to_owned())?,
            ),
        ),
        (
            "wengineIdMap.json".to_owned(),
            normalize_lf(
                sources
                    .get("wengineIds")
                    .ok_or_else(|| "missing source wengineIds".to_owned())?,
            ),
        ),
        (
            "characterMap.json".to_owned(),
            normalize_lf(&character_map_bytes),
        ),
        (
            "optimizer-contract.json".to_owned(),
            normalize_lf(&contract_bytes),
        ),
    ]);
    validate(&ordered_files)?;
    lock.files = ordered_files
        .iter()
        .map(|(name, data)| (name.clone(), digest(data)))
        .collect();
    let lock_bytes = encoded(lock)?;

    // Download and validate the whole snapshot before touching any bundled file.
    // The lock is committed last; --check detects interrupted replacements.
    let stage = tempfile::tempdir_in(assets_dir)
        .map_err(|err| format!("failed to create asset staging directory: {err}"))?;
    for (name, data) in &ordered_files {
        fs::write(stage.path().join(name), data)
            .map_err(|err| format!("failed writing staged {name}: {err}"))?;
    }
    for (name, _) in &ordered_files {
        fs::rename(stage.path().join(name), assets_dir.join(name))
            .map_err(|err| format!("failed committing assets/{name}: {err}"))?;
    }
    let staged_lock = stage.path().join("lock.json");
    fs::write(&staged_lock, &lock_bytes)
        .map_err(|err| format!("failed writing staged lock.json: {err}"))?;
    fs::rename(&staged_lock, lock_path)
        .map_err(|err| format!("failed committing assets/lock.json: {err}"))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_asset_check_passes() {
        let root = crate::repo_root();
        run(
            &root,
            Args {
                check: true,
                refresh: false,
                accept_new_hashes: false,
            },
        )
        .expect("bundled assets should validate cleanly");
    }

    #[test]
    fn asset_maps_preserve_pinned_bytes_and_reject_duplicate_keys() {
        fn round_trip<T: serde::de::DeserializeOwned + Serialize>(name: &str) {
            let bytes = fs::read(crate::repo_root().join("assets").join(name)).unwrap();
            let parsed: T = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(encoded(&parsed).unwrap(), normalize_lf(&bytes), "{name}");
        }
        round_trip::<LockFile>("lock.json");
        round_trip::<OptimizerContract>("optimizer-contract.json");
        round_trip::<IndexMap<String, CharacterMeta>>("characterMap.json");
        let lock = fs::read_to_string(crate::repo_root().join("assets/lock.json")).unwrap();
        let duplicate = lock.replace(r#""files": {"#, r#""files": {"nap.json":"changed","#);
        assert!(
            serde_json::from_str::<LockFile>(&duplicate)
                .unwrap_err()
                .to_string()
                .contains("duplicate asset key")
        );
    }

    #[test]
    fn rejects_drift_in_derived_roll_limits_for_every_rarity() {
        let data = fs::read(crate::repo_root().join("assets/optimizer-contract.json")).unwrap();
        for rank in ["S", "A", "B"] {
            let mut rules: OptimizerContract = serde_json::from_slice(&data).unwrap();
            rules.disc_rolls[rank].high += 1;
            assert!(validate_rolls(&rules).is_err());
            rules.disc_rolls[rank].high -= 1;
            rules.disc_rolls[rank].num_upgrades += 1;
            assert!(validate_rolls(&rules).is_err());
        }
    }

    #[test]
    fn normalize_lf_strips_carriage_returns() {
        assert_eq!(normalize_lf(b"a\r\nb\nc\r\n"), b"a\nb\nc\n");
    }

    #[test]
    fn extract_contract_parses_typescript_rules() {
        let disc_ts = r#"
export const allElementalDmgMainStatKeys = [
  'electric_dmg_', // comment
  'fire_dmg_',
] as const
export const discSlotToMainStatKeys = {
  '1': ['hp'],
  '2': ['atk'],
  '3': ['def'],
  '4': ['crit_'],
  '5': ['pen_', ...allElementalDmgMainStatKeys],
  '6': ['impact_'],
}
export const discMaxLevel = {
  S: 15,
  A: 12,
  B: 9,
}
export const discSubstatRollData = {
  S: { low: 3, high: 4, numUpgrades: 5 },
  A: { low: 2, high: 3, numUpgrades: 4 },
  B: { low: 1, high: 2, numUpgrades: 3 },
}
export const allDiscSubStatKeys = ['hp', 'crit_'] as const
"#;
        let char_ts = "export const allSpecialtyKeys = ['attack', 'stun'] as const\n";
        let common_ts = r#"
export const milestoneMaxLevelLow = [10, 20, 30, 40, 50]
export function skillByLevel(level: number) {
  if (level < 20) return 3
  return 12
}
export function coreByLevel(level: number) {
  if (level < 15) return 0
  return 6
}
"#;
        let parsed = extract_contract(disc_ts, char_ts, common_ts).expect("parse contract");
        assert_eq!(parsed.disc_max_level.len(), 3);
        assert_eq!(parsed.main_stats_by_slot.len(), 6);
        assert_eq!(
            parsed.main_stats_by_slot["5"],
            vec!["pen_", "electric_dmg_", "fire_dmg_"]
        );
        assert_eq!(parsed.milestone_max_level, vec![10, 20, 30, 40, 50, 60]);
        assert_eq!(parsed.skill_caps_by_level.len(), 60);
        assert_eq!(parsed.skill_caps_by_level[0], 3);
        assert_eq!(parsed.skill_caps_by_level[19], 12);
        assert_eq!(parsed.core_caps_by_level[0], 0);
        assert_eq!(parsed.core_caps_by_level[14], 6);
    }
}
