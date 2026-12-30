//! Generate synthetic reference traffic, independently of the `zzz-fetcher` decoder.

use crate::Result;
use base64::Engine as _;
use clap::Args as ClapArgs;
use num_bigint::BigUint;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(ClapArgs)]
pub struct Args {
    /// Fail if the checked-in fixture differs
    #[arg(long)]
    check: bool,
    /// Also write the synthetic expected optimizer export to PATH
    #[arg(long)]
    export: Option<PathBuf>,
}

#[derive(Deserialize)]
struct ProtoEntry {
    name: String,
    #[serde(default)]
    cmd_id: Option<u16>,
    #[serde(default)]
    fields: Vec<ProtoField>,
}

#[derive(Deserialize)]
struct ProtoField {
    number: u32,
    #[serde(rename = "type")]
    ty: String,
    #[serde(default)]
    xor_value: Option<u64>,
}

enum FieldVal {
    Int(u64),
    Bytes(Vec<u8>),
    Message(Vec<(u32, FieldVal)>),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Fixture {
    description: &'static str,
    upstream_commit: String,
    anchor: u64,
    packets: Vec<String>,
    expected: ExpectedExport,
}

#[derive(Serialize)]
struct ExpectedExport {
    format: &'static str,
    version: u32,
    source: &'static str,
    characters: Vec<ExpectedCharacter>,
    discs: Vec<ExpectedDisc>,
    wengines: Vec<ExpectedWengine>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExpectedCharacter {
    equipped_engine: &'static str,
    key: &'static str,
    specialty: &'static str,
    level: u32,
    mindscape: u32,
    promotion: u32,
    core: u32,
    dodge: u32,
    basic: u32,
    chain: u32,
    special: u32,
    assist: u32,
    potential: u32,
    id: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExpectedDisc {
    set_key: &'static str,
    slot_key: &'static str,
    level: u32,
    rarity: &'static str,
    main_stat_key: &'static str,
    location: &'static str,
    lock: bool,
    trash: bool,
    substats: Vec<ExpectedSubstat>,
}

#[derive(Serialize)]
struct ExpectedSubstat {
    key: &'static str,
    upgrades: u32,
}

#[derive(Serialize)]
struct ExpectedWengine {
    key: &'static str,
    level: u32,
    modification: u32,
    phase: u32,
    location: &'static str,
    lock: bool,
    id: &'static str,
}

fn encode_varint(mut n: u64, out: &mut Vec<u8>) {
    while n > 127 {
        out.push(((n & 127) as u8) | 128);
        n >>= 7;
    }
    out.push((n & 127) as u8);
}

fn encode_message(
    entry: &ProtoEntry,
    values: &[(u32, FieldVal)],
    by_name: &HashMap<&str, &ProtoEntry>,
) -> Result<Vec<u8>> {
    let fields: HashMap<u32, &ProtoField> = entry.fields.iter().map(|f| (f.number, f)).collect();
    let mut out = Vec::new();
    for (number, value) in values {
        let field = fields
            .get(number)
            .ok_or_else(|| format!("missing field {number} in {}", entry.name))?;
        match value {
            FieldVal::Message(children) => {
                let nested = by_name
                    .get(field.ty.as_str())
                    .ok_or_else(|| format!("missing nested type {}", field.ty))?;
                let bytes = encode_message(nested, children, by_name)?;
                encode_varint((u64::from(*number) << 3) | 2, &mut out);
                encode_varint(bytes.len() as u64, &mut out);
                out.extend_from_slice(&bytes);
            }
            FieldVal::Bytes(bytes) => {
                encode_varint((u64::from(*number) << 3) | 2, &mut out);
                encode_varint(bytes.len() as u64, &mut out);
                out.extend_from_slice(bytes);
            }
            FieldVal::Int(n) => {
                let xor = field.xor_value.unwrap_or(0);
                encode_varint(u64::from(*number) << 3, &mut out);
                encode_varint(n ^ xor, &mut out);
            }
        }
    }
    Ok(out)
}

fn mt_pad(seed: u64, big_endian: bool) -> Vec<u8> {
    let mut mt = [0u64; 312];
    mt[0] = seed;
    for i in 1..312 {
        let prev = mt[i - 1];
        mt[i] = 6_364_136_223_846_793_005u64
            .wrapping_mul(prev ^ (prev >> 62))
            .wrapping_add(i as u64);
    }
    let mut pad = Vec::with_capacity(512 * 8);
    for i in 0..512 {
        if i % 312 == 0 {
            for j in 0..312 {
                let x = (mt[j] & 0xffff_ffff_8000_0000) | (mt[(j + 1) % 312] & 0x7fff_ffff);
                mt[j] = mt[(j + 156) % 312]
                    ^ (x >> 1)
                    ^ if x & 1 != 0 { 0xb502_6f5a_a966_19e9 } else { 0 };
            }
        }
        let mut x = mt[i % 312];
        x ^= (x >> 29) & 0x5555_5555_5555_5555;
        x ^= (x << 17) & 0x71d6_7fff_eda6_0000;
        x ^= (x << 37) & 0xfff7_eee0_0000_0000;
        x ^= x >> 43;
        let bytes = if big_endian {
            x.to_be_bytes()
        } else {
            x.to_le_bytes()
        };
        pad.extend_from_slice(&bytes);
    }
    pad
}

fn len_u32(body: &[u8]) -> u32 {
    u32::try_from(body.len()).expect("fixture body length fits in u32")
}

fn len_u16(len: usize) -> u16 {
    u16::try_from(len).expect("fixture packet length fits in u16")
}

fn framed(cmd: u16, body: &[u8], pad: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + body.len());
    out.extend_from_slice(b"ZZZ!");
    out.extend_from_slice(&cmd.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&len_u32(body).to_be_bytes());
    for (i, &b) in body.iter().enumerate() {
        out.push(b ^ pad[i % 4096]);
    }
    out
}

fn packet_hex(sn: u32, frg: u8, body: &[u8]) -> String {
    let mut kcp = Vec::with_capacity(28 + body.len());
    kcp.extend_from_slice(&1u32.to_le_bytes());
    kcp.extend_from_slice(&2u32.to_le_bytes());
    kcp.push(81u8);
    kcp.push(frg);
    kcp.extend_from_slice(&10u16.to_le_bytes());
    kcp.extend_from_slice(&1000u32.to_le_bytes());
    kcp.extend_from_slice(&sn.to_le_bytes());
    kcp.extend_from_slice(&0u32.to_le_bytes());
    kcp.extend_from_slice(&len_u32(body).to_le_bytes());
    kcp.extend_from_slice(body);

    let mut udp = Vec::with_capacity(8 + kcp.len());
    udp.extend_from_slice(&20501u16.to_be_bytes());
    udp.extend_from_slice(&50000u16.to_be_bytes());
    udp.extend_from_slice(&len_u16(8 + kcp.len()).to_be_bytes());
    udp.extend_from_slice(&0u16.to_be_bytes());
    udp.extend_from_slice(&kcp);

    let mut ip = Vec::with_capacity(20 + udp.len());
    ip.push(0x45);
    ip.push(0x00);
    ip.extend_from_slice(&len_u16(20 + udp.len()).to_be_bytes());
    ip.extend_from_slice(&0u16.to_be_bytes());
    ip.extend_from_slice(&0u16.to_be_bytes());
    ip.push(64);
    ip.push(17);
    ip.extend_from_slice(&0u16.to_be_bytes());
    ip.extend_from_slice(&[1, 2, 3, 4]);
    ip.extend_from_slice(&[5, 6, 7, 8]);
    ip.extend_from_slice(&udp);

    let mut eth = Vec::with_capacity(14 + ip.len());
    eth.extend_from_slice(&[0u8; 12]);
    eth.extend_from_slice(&[0x08, 0x00]);
    eth.extend_from_slice(&ip);

    let mut hex = String::with_capacity(eth.len() * 2);
    for b in eth {
        use std::fmt::Write;
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

fn build_fixture(root: &Path) -> Result<Fixture> {
    let dm: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(root.join("assets/datamine.json"))
            .map_err(|err| format!("failed reading assets/datamine.json: {err}"))?,
    )
    .map_err(|err| format!("invalid assets/datamine.json: {err}"))?;

    let entries: Vec<ProtoEntry> = serde_json::from_str(
        &fs::read_to_string(root.join("assets/nap.json"))
            .map_err(|err| format!("failed reading assets/nap.json: {err}"))?,
    )
    .map_err(|err| format!("invalid assets/nap.json: {err}"))?;

    let by_cmd: HashMap<u16, &ProtoEntry> = entries
        .iter()
        .filter_map(|e| e.cmd_id.map(|id| (id, e)))
        .collect();
    let by_name: HashMap<&str, &ProtoEntry> =
        entries.iter().map(|e| (e.name.as_str(), e)).collect();

    let dm_u16 = |key: &str| -> Result<u16> {
        let val = dm
            .get(key)
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| format!("missing datamine.{key}"))?;
        u16::try_from(val).map_err(|_| format!("datamine.{key} out of u16 range"))
    };
    let dm_field = |group: &str, key: &str| -> Result<u32> {
        let val = dm
            .get(group)
            .and_then(|g| g.get(key))
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| format!("missing datamine.{group}.{key}"))?;
        u32::try_from(val).map_err(|_| format!("datamine.{group}.{key} out of u32 range"))
    };

    let anchor: u64 = 1_700_000_000;
    let server_key: u64 = 0x1122_3344_5566_7788;
    // First output of System.Random(seed), independently obtained with PowerShell.
    let seed = (62_135_596_800u64 + anchor) & 0xffff_ffff;
    let client_key = (1_520_837_169u64 << 32) | seed;

    let europe_seed_hex = dm
        .get("xorSeeds")
        .and_then(|s| s.get("Europe"))
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "missing datamine.xorSeeds.Europe".to_owned())?;
    let europe_seed = u64::from_str_radix(europe_seed_hex, 16)
        .map_err(|err| format!("invalid Europe xor seed: {err}"))?;
    let initial_pad = mt_pad(europe_seed, false);
    let session_pad = mt_pad(server_key ^ client_key, true);

    let rsa_source = fs::read_to_string(root.join("crates/fetcher-core/src/crypto/rsa.rs"))
        .map_err(|err| format!("failed reading crates/fetcher-core/src/crypto/rsa.rs: {err}"))?;
    let modulus_text = rsa_source
        .split_once("const MODULUS_HEX: &str = \"")
        .and_then(|(_, rest)| rest.split_once("\";"))
        .map(|(text, _)| text)
        .ok_or_else(|| {
            "could not locate MODULUS_HEX in crates/fetcher-core/src/crypto/rsa.rs".to_owned()
        })?;
    let modulus_hex: String = modulus_text
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '\\')
        .collect();
    let modulus = BigUint::parse_bytes(modulus_hex.as_bytes(), 16)
        .ok_or_else(|| "invalid MODULUS_HEX".to_owned())?;

    let mut em = Vec::with_capacity(128);
    em.extend_from_slice(&[0x00, 0x02]);
    em.extend(std::iter::repeat_n(0xab, 117));
    em.push(0x00);
    em.extend_from_slice(&server_key.to_le_bytes());

    let exponent = BigUint::from(65_537u32);
    let ct_raw = BigUint::from_bytes_be(&em)
        .modpow(&exponent, &modulus)
        .to_bytes_be();
    let mut ciphertext = vec![0u8; 128];
    let pad_len = 128usize
        .checked_sub(ct_raw.len())
        .ok_or_else(|| "RSA ciphertext exceeded 128 bytes".to_owned())?;
    ciphertext[pad_len..].copy_from_slice(&ct_raw);

    let token_cmd = dm_u16("cmdPlayerGetTokenScRsp")?;
    let token_entry = by_cmd
        .get(&token_cmd)
        .ok_or_else(|| format!("missing token command {token_cmd}"))?;
    let token_field = token_entry
        .fields
        .iter()
        .find(|f| f.ty == "string")
        .ok_or_else(|| "missing string field in token response".to_owned())?
        .number;
    let token_b64 = base64::engine::general_purpose::STANDARD.encode(&ciphertext);
    let token = encode_message(
        token_entry,
        &[(token_field, FieldVal::Bytes(token_b64.into_bytes()))],
        &by_name,
    )?;

    let weapon = vec![
        (dm_field("weaponInfo", "id")?, FieldVal::Int(12001)),
        (dm_field("weaponInfo", "uid")?, FieldVal::Int(55)),
        (dm_field("weaponInfo", "level")?, FieldVal::Int(60)),
        (dm_field("weaponInfo", "phase")?, FieldVal::Int(5)),
        (dm_field("weaponInfo", "modification")?, FieldVal::Int(5)),
    ];
    let weapon_cmd = dm_u16("cmdGetWeaponDataScRsp")?;
    let weapon_body = encode_message(
        by_cmd
            .get(&weapon_cmd)
            .ok_or_else(|| format!("missing weapon command {weapon_cmd}"))?,
        &[(
            dm_field("weaponData", "weapons")?,
            FieldVal::Message(weapon),
        )],
        &by_name,
    )?;

    let stat = |key: u64, rolls: u64| -> Result<FieldVal> {
        Ok(FieldVal::Message(vec![
            (dm_field("discStat", "key")?, FieldVal::Int(key)),
            (dm_field("discStat", "add_value")?, FieldVal::Int(rolls)),
        ]))
    };
    let disc = vec![
        (dm_field("discInfo", "uid")?, FieldVal::Int(100)),
        (dm_field("discInfo", "id")?, FieldVal::Int(31041)),
        (dm_field("discInfo", "level")?, FieldVal::Int(15)),
        (dm_field("discInfo", "mainStat")?, stat(11103, 0)?),
        (dm_field("discInfo", "subStats")?, stat(20103, 2)?),
        (dm_field("discInfo", "subStats")?, stat(12102, 1)?),
        (dm_field("discInfo", "subStats")?, stat(13103, 2)?),
        (dm_field("discInfo", "subStats")?, stat(13102, 3)?),
    ];
    let disc_cmd = dm_u16("cmdGetEquipDataScRsp")?;
    let disc_body = encode_message(
        by_cmd
            .get(&disc_cmd)
            .ok_or_else(|| format!("missing equip command {disc_cmd}"))?,
        &[(dm_field("equipData", "discs")?, FieldVal::Message(disc))],
        &by_name,
    )?;

    let mut agent = vec![
        (dm_field("agentInfo", "id")?, FieldVal::Int(1021)),
        (dm_field("agentInfo", "level")?, FieldVal::Int(60)),
        (dm_field("agentInfo", "promotion")?, FieldVal::Int(6)),
        (dm_field("agentInfo", "weaponUid")?, FieldVal::Int(55)),
        (dm_field("agentInfo", "mindscape")?, FieldVal::Int(3)),
    ];
    for (skill_type, level) in [(0, 3), (1, 4), (2, 2), (3, 5), (5, 1), (6, 6)] {
        agent.push((
            dm_field("agentInfo", "skills")?,
            FieldVal::Message(vec![
                (
                    dm_field("agentSkill", "skill_type")?,
                    FieldVal::Int(skill_type),
                ),
                (dm_field("agentSkill", "level")?, FieldVal::Int(level)),
            ]),
        ));
    }
    agent.push((
        dm_field("agentInfo", "dressed_equips")?,
        FieldVal::Message(vec![
            (dm_field("agentEquip", "uid")?, FieldVal::Int(100)),
            (dm_field("agentEquip", "slot")?, FieldVal::Int(1)),
        ]),
    ));
    let agent_cmd = dm_u16("cmdGetAvatarDataScRsp")?;
    let agent_body = encode_message(
        by_cmd
            .get(&agent_cmd)
            .ok_or_else(|| format!("missing avatar command {agent_cmd}"))?,
        &[(dm_field("agentData", "agents")?, FieldVal::Message(agent))],
        &by_name,
    )?;

    if !(weapon_body.len() < 32 && 32 <= disc_body.len()) {
        return Err(format!(
            "unexpected payload sizes: weapon={} disc={}",
            weapon_body.len(),
            disc_body.len()
        ));
    }

    let token_frame = framed(token_cmd, &token, &initial_pad);
    let weapon_frame = framed(weapon_cmd, &weapon_body, &session_pad);
    let disc_frame = framed(disc_cmd, &disc_body, &session_pad);
    let agent_frame = framed(agent_cmd, &agent_body, &session_pad);
    let split = agent_frame.len() / 2;

    let lock: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(root.join("assets/lock.json"))
            .map_err(|err| format!("failed reading assets/lock.json: {err}"))?,
    )
    .map_err(|err| format!("invalid assets/lock.json: {err}"))?;
    let upstream_commit = lock
        .get("protocolRevision")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "missing protocolRevision in assets/lock.json".to_owned())?
        .to_owned();

    Ok(Fixture {
        description: "Synthetic reference traffic; contains no account data. Includes a short response, duplicates, fragmentation and delayed data.",
        upstream_commit,
        anchor,
        packets: vec![
            packet_hex(7, 0, &token_frame),
            packet_hex(8, 0, &weapon_frame),
            packet_hex(8, 0, &weapon_frame),
            packet_hex(9, 0, &disc_frame),
            packet_hex(10, 1, &agent_frame[..split]),
            packet_hex(11, 0, &agent_frame[split..]),
            packet_hex(11, 0, &agent_frame[split..]),
        ],
        expected: ExpectedExport {
            format: "ZOD",
            version: 1,
            source: "fixture",
            characters: vec![ExpectedCharacter {
                equipped_engine: "",
                key: "Nekomata",
                specialty: "attack",
                level: 60,
                mindscape: 3,
                promotion: 5,
                core: 0,
                dodge: 2,
                basic: 3,
                chain: 5,
                special: 4,
                assist: 6,
                potential: 0,
                id: "Nekomata",
            }],
            discs: vec![ExpectedDisc {
                set_key: "WoodpeckerElectro",
                slot_key: "1",
                level: 15,
                rarity: "S",
                main_stat_key: "hp",
                location: "Nekomata",
                lock: false,
                trash: false,
                substats: vec![
                    ExpectedSubstat {
                        key: "crit_",
                        upgrades: 2,
                    },
                    ExpectedSubstat {
                        key: "atk_",
                        upgrades: 1,
                    },
                    ExpectedSubstat {
                        key: "def",
                        upgrades: 2,
                    },
                    ExpectedSubstat {
                        key: "def_",
                        upgrades: 3,
                    },
                ],
            }],
            wengines: vec![ExpectedWengine {
                key: "LunarPleniluna",
                level: 60,
                modification: 5,
                phase: 5,
                location: "Nekomata",
                lock: false,
                id: "zzz_wengine_55",
            }],
        },
    })
}

pub fn run(root: &Path, args: Args) -> Result {
    let fixture = build_fixture(root)?;
    let fixture_path = root.join("tests/fixtures/inventory.json");
    let mut expected_text = serde_json::to_string_pretty(&fixture)
        .map_err(|err| format!("failed to serialize fixture: {err}"))?;
    expected_text.push('\n');
    let expected_bytes = expected_text.as_bytes();

    if args.check {
        let actual_bytes = fs::read(&fixture_path)
            .map_err(|err| format!("failed to read {}: {err}", fixture_path.display()))?;
        if actual_bytes != expected_bytes {
            return Err("Fixture is stale; run cargo xtask generate-fixture".to_owned());
        }
        println!("Synthetic fixture matches its independent generator.");
    } else {
        fs::write(&fixture_path, expected_bytes)
            .map_err(|err| format!("failed to write {}: {err}", fixture_path.display()))?;
        println!("Wrote {}", fixture_path.display());
    }

    if let Some(export_path) = args.export {
        if let Some(parent) = export_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .map_err(|err| format!("failed to create {}: {err}", parent.display()))?;
        }
        let mut export_text = serde_json::to_string_pretty(&fixture.expected)
            .map_err(|err| format!("failed to serialize expected export: {err}"))?;
        export_text.push('\n');
        fs::write(&export_path, export_text)
            .map_err(|err| format!("failed to write {}: {err}", export_path.display()))?;
        println!("Wrote synthetic optimizer export {}", export_path.display());
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_fixture_matches_checked_in_file() {
        let root = crate::repo_root();
        run(
            &root,
            Args {
                check: true,
                export: None,
            },
        )
        .expect("checked-in synthetic fixture should match generator byte-for-byte");
    }
}
