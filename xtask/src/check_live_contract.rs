//! Verify the Live Import v1 contract schema, documentation, optimizer alignment, and examples.

use crate::Result;
use live_import_contract::{
    ALLOWED_ORIGINS, ContractError, DEFAULT_ENDPOINT_URL, ENDPOINT_PATH, LeaseRole,
    PROTOCOL_VERSION, ServerMessage, SessionState, StatusMessage, is_allowed_origin,
    parse_and_validate_client_message, parse_and_validate_server_message,
};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;

const EXAMPLE_FILES: [&str; 10] = [
    "01-initial-connection.json",
    "02-late-connection.json",
    "03-equipment-swap-and-unequip.json",
    "04-upgrade-and-progression.json",
    "05-confirmed-removal.json",
    "06-interrupted-capture-and-resync.json",
    "07-new-login-and-account-switch.json",
    "08-competing-tabs-and-handover.json",
    "09-invalid-messages.json",
    "10-account-data.json",
];

fn read_json(path: &Path) -> Result<Value> {
    let text = fs::read_to_string(path)
        .map_err(|err| format!("failed to read {}: {err}", path.display()))?;
    serde_json::from_str(&text).map_err(|err| format!("invalid JSON in {}: {err}", path.display()))
}

fn check_schema_alignment(schema: &Value, optimizer: &Value) -> Result {
    if schema.get("$schema").and_then(Value::as_str)
        != Some("https://json-schema.org/draft/2020-12/schema")
    {
        return Err("schema.json must use JSON Schema Draft 2020-12".to_owned());
    }
    if schema
        .pointer("/$defs/ProtocolVersion/const")
        .and_then(Value::as_u64)
        != Some(u64::from(PROTOCOL_VERSION))
    {
        return Err("schema.json ProtocolVersion mismatch".to_owned());
    }

    let origins: Vec<&str> = schema
        .pointer("/$defs/AllowedOrigin/enum")
        .and_then(Value::as_array)
        .ok_or("schema.json missing $defs.AllowedOrigin.enum")?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    if origins != ALLOWED_ORIGINS {
        return Err(format!(
            "schema.json AllowedOrigin mismatch: {origins:?} != {ALLOWED_ORIGINS:?}"
        ));
    }

    let schema_subs = schema
        .pointer("/$defs/DiscSubstatKey/enum")
        .ok_or("schema.json missing DiscSubstatKey.enum")?;
    if schema_subs != &optimizer["substats"] {
        return Err(
            "schema.json DiscSubstatKey does not match assets/optimizer-contract.json".to_owned(),
        );
    }

    let schema_roles = schema
        .pointer("/$defs/Specialty/enum")
        .ok_or("schema.json missing Specialty.enum")?;
    if schema_roles != &optimizer["specialties"] {
        return Err(
            "schema.json Specialty does not match assets/optimizer-contract.json".to_owned(),
        );
    }

    let max_s = optimizer["discMaxLevel"]["S"]
        .as_u64()
        .ok_or("optimizer-contract.json missing discMaxLevel.S")?;
    if schema
        .pointer("/$defs/LiveDisc/properties/level/maximum")
        .and_then(Value::as_u64)
        != Some(max_s)
    {
        return Err(
            "schema.json LiveDisc max level does not match optimizer-contract.json".to_owned(),
        );
    }

    let disc_rules = schema
        .pointer("/$defs/LiveDisc/allOf")
        .and_then(Value::as_array)
        .ok_or("schema.json missing LiveDisc.allOf")?;
    for (rarity, expected_max) in optimizer["discMaxLevel"]
        .as_object()
        .ok_or("optimizer-contract.json discMaxLevel is not an object")?
    {
        let matched = disc_rules.iter().any(|rule| {
            rule.pointer("/if/properties/rarity/const")
                .and_then(Value::as_str)
                == Some(rarity.as_str())
                && rule.pointer("/then/properties/level/maximum") == Some(expected_max)
        });
        if !matched {
            return Err(format!(
                "schema.json LiveDisc missing/mismatched max level rule for rarity {rarity}"
            ));
        }
    }
    for (slot, expected_stats) in optimizer["mainStatsBySlot"]
        .as_object()
        .ok_or("optimizer-contract.json mainStatsBySlot is not an object")?
    {
        let expected_set: BTreeSet<&str> = expected_stats
            .as_array()
            .ok_or_else(|| format!("mainStatsBySlot[{slot}] is not an array"))?
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let rule = disc_rules
            .iter()
            .find(|r| {
                r.pointer("/if/properties/slotKey/const")
                    .and_then(Value::as_str)
                    == Some(slot.as_str())
            })
            .ok_or_else(|| {
                format!("schema.json LiveDisc missing mainStatKey rule for slot {slot}")
            })?;
        let schema_set: BTreeSet<&str> = if let Some(single) = rule
            .pointer("/then/properties/mainStatKey/const")
            .and_then(Value::as_str)
        {
            BTreeSet::from([single])
        } else {
            rule.pointer("/then/properties/mainStatKey/enum")
                .and_then(Value::as_array)
                .ok_or_else(|| format!("schema.json slot {slot} missing enum/const"))?
                .iter()
                .filter_map(Value::as_str)
                .collect()
        };
        if schema_set != expected_set {
            return Err(format!(
                "schema.json mainStatsBySlot[{slot}] mismatch: {schema_set:?} != {expected_set:?}"
            ));
        }
    }

    Ok(())
}

pub fn validate_contract_files(root: &Path) -> Result<usize> {
    let doc_path = root.join("docs/live-import-contract.md");
    let doc = fs::read_to_string(&doc_path)
        .map_err(|err| format!("failed to read {}: {err}", doc_path.display()))?;
    for token in [
        DEFAULT_ENDPOINT_URL,
        "protocolVersion",
        "4000",
        "4001",
        "1001",
        "1003",
        "requiresNewLogin",
    ]
    .into_iter()
    .chain(ALLOWED_ORIGINS)
    {
        if !doc.contains(token) {
            return Err(format!(
                "{} is missing required normative token {token:?}",
                doc_path.display()
            ));
        }
    }

    let schema = read_json(&root.join("contracts/live-import/v1/schema.json"))?;
    let optimizer = read_json(&root.join("assets/optimizer-contract.json"))?;
    check_schema_alignment(&schema, &optimizer)?;

    let examples_dir = root.join("contracts/live-import/v1/examples");
    let mut actual_files = BTreeSet::new();
    for entry in fs::read_dir(&examples_dir)
        .map_err(|err| format!("failed to list {}: {err}", examples_dir.display()))?
    {
        let entry = entry.map_err(|err| format!("failed reading examples dir entry: {err}"))?;
        if entry.path().extension().and_then(|e| e.to_str()) == Some("json")
            && let Some(name) = entry.file_name().to_str()
        {
            actual_files.insert(name.to_owned());
        }
    }
    let expected_files: BTreeSet<String> = EXAMPLE_FILES.iter().map(|s| (*s).to_owned()).collect();
    if actual_files != expected_files {
        return Err(format!(
            "example fixture mismatch: expected {expected_files:?}, found {actual_files:?}"
        ));
    }

    let mut total_items = 0usize;
    for filename in EXAMPLE_FILES {
        let scenario = read_json(&examples_dir.join(filename))?;
        let count = if filename == "09-invalid-messages.json" {
            check_rejections(&scenario)
        } else {
            check_steps(&scenario)
        };
        total_items += count.map_err(|err| format!("{filename}: {err}"))?;
    }
    Ok(total_items)
}

fn required<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .ok_or_else(|| format!("expected string {key}"))
}

fn check_rejections(scenario: &Value) -> Result<usize> {
    let cases = scenario["cases"]
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or("expected non-empty cases")?;
    for case in cases {
        let name = required(case, "name")?;
        let expected = required(case, "expectedRejection")?;
        let direction = required(case, "direction")?;
        let actual = match direction {
            "handshake" => {
                let origin = required(case, "origin")?;
                let path = required(case, "path")?;
                if !is_allowed_origin(origin) {
                    "http_403".to_owned()
                } else if path != ENDPOINT_PATH {
                    "http_404".to_owned()
                } else {
                    return Err(format!("{name}: handshake was accepted"));
                }
            }
            "server_to_client" | "client_to_server" => {
                let raw = case.get("message").ok_or("missing message")?.to_string();
                let error = if direction == "server_to_client" {
                    parse_and_validate_server_message(&raw).err()
                } else {
                    parse_and_validate_client_message(&raw).err()
                }
                .ok_or_else(|| format!("{name}: invalid message was accepted"))?;
                format!("close_{}", error.close_code())
            }
            _ => return Err(format!("{name}: unexpected direction {direction}")),
        };
        if actual != expected {
            return Err(format!("{name}: expected {expected}, got {actual}"));
        }
    }
    Ok(cases.len())
}

fn round_trip<T: serde::Serialize + PartialEq>(
    message: &Value,
    parse: fn(&str) -> std::result::Result<T, ContractError>,
) -> Result<T> {
    let parsed = parse(&message.to_string()).map_err(|e| e.to_string())?;
    let encoded = serde_json::to_string(&parsed).map_err(|e| e.to_string())?;
    if parse(&encoded).map_err(|e| e.to_string())? != parsed {
        return Err("message changed during serialization".into());
    }
    Ok(parsed)
}

#[derive(Default)]
enum Tab {
    // Partial scenarios can start with a delta or resync already in progress.
    #[default]
    Streaming,
    Standby,
    AwaitingStatus,
    WaitingForInventory,
    AwaitingSnapshot(StatusMessage),
}

impl Tab {
    fn observe(&mut self, message: ServerMessage) -> Result {
        use ServerMessage::{AccountData, Delta, Lease, Snapshot, Status};
        *self = match (&*self, message) {
            (Self::AwaitingStatus, ref msg) if !matches!(msg, Status(_)) => {
                return Err("expected status after active lease".into());
            }
            (Self::AwaitingSnapshot(status), Snapshot(snapshot)) => {
                if snapshot.run_id != status.run_id
                    || snapshot.capture_session != status.capture_session
                    || Some(&snapshot.account) != status.account.as_ref()
                    || Some(snapshot.seq) != status.latest_seq
                {
                    return Err("snapshot does not match ready status".into());
                }
                Self::Streaming
            }
            (Self::AwaitingSnapshot(_), _) => {
                return Err("expected snapshot after ready status".into());
            }
            (_, Lease(lease)) => match lease.role {
                LeaseRole::Active => Self::AwaitingStatus,
                LeaseRole::Standby => Self::Standby,
            },
            (Self::Standby, Snapshot(_) | Delta(_) | AccountData(_)) => {
                return Err("inventory sent to standby tab".into());
            }
            (Self::Standby, _) => return Ok(()),
            (_, Status(status)) if status.state == SessionState::Ready => {
                Self::AwaitingSnapshot(status)
            }
            (_, Status(_)) => Self::WaitingForInventory,
            (Self::WaitingForInventory, Snapshot(_) | Delta(_)) => {
                return Err("inventory before ready status".into());
            }
            _ => return Ok(()),
        };
        Ok(())
    }
}

fn check_steps(scenario: &Value) -> Result<usize> {
    let steps = scenario["steps"]
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or("expected non-empty steps")?;
    let mut tabs = HashMap::<&str, Tab>::new();
    for step in steps {
        let number = step["step"].as_u64().ok_or("missing step number")?;
        let origin = required(step, "origin")?;
        if !is_allowed_origin(origin) {
            return Err(format!("step {number}: disallowed origin {origin:?}"));
        }
        let tab = required(step, "tab")?;
        let raw = &step["message"];
        match required(step, "direction")? {
            "server_to_client" => round_trip(raw, parse_and_validate_server_message)
                .and_then(|message| tabs.entry(tab).or_default().observe(message)),
            "client_to_server" => round_trip(raw, parse_and_validate_client_message).map(|_| ()),
            direction => Err(format!("unexpected direction {direction}")),
        }
        .map_err(|e| format!("step {number} ({tab}): {e}"))?;
    }
    for (name, state) in tabs {
        if matches!(state, Tab::AwaitingStatus | Tab::AwaitingSnapshot(_)) {
            return Err(format!("incomplete status or snapshot delivery to {name}"));
        }
    }
    Ok(steps.len())
}

pub fn run(root: &Path) -> Result {
    let count = validate_contract_files(root)?;

    let verify_script = root.join("contracts/live-import/v1/verify.mjs");
    match Command::new("node")
        .arg(&verify_script)
        .current_dir(root)
        .status()
    {
        Ok(status) if status.success() => {}
        Ok(status) => {
            return Err(format!(
                "verify.mjs failed (exit code {})",
                status.code().unwrap_or(-1)
            ));
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            println!("node not found on PATH; skipping verify.mjs cross-check.");
        }
        Err(err) => return Err(format!("failed running node verify.mjs: {err}")),
    }

    println!(
        "Live Import v1 contract verified ({count} steps/cases across {} example files).",
        EXAMPLE_FILES.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_import_contract_and_examples_pass() {
        let root = crate::repo_root();
        let count = validate_contract_files(&root)
            .expect("Live Import v1 schema, docs, and examples should validate");
        assert!(
            count >= 60,
            "expected >= 60 verified steps/cases, got {count}"
        );
    }

    #[test]
    fn rejects_wrong_snapshot_sequence_and_missing_handover_status() {
        let examples = crate::repo_root().join("contracts/live-import/v1/examples");
        let mut late = read_json(&examples.join("02-late-connection.json")).unwrap();
        late["steps"][3]["message"]["seq"] = 2.into();
        assert!(
            check_steps(&late)
                .unwrap_err()
                .contains("does not match ready status")
        );

        let mut handover =
            read_json(&examples.join("08-competing-tabs-and-handover.json")).unwrap();
        handover["steps"].as_array_mut().unwrap().remove(13);
        assert!(
            check_steps(&handover)
                .unwrap_err()
                .contains("expected status after active lease")
        );
    }

    #[test]
    fn rejects_unknown_rejection_codes_and_missing_handshake_data() {
        let invalid = serde_json::json!({"cases": [{
            "name": "typo", "direction": "client_to_server",
            "message": {"type": "ping"}, "expectedRejection": "close_typo"
        }]});
        assert!(
            check_rejections(&invalid)
                .unwrap_err()
                .contains("close_typo")
        );
        let missing = serde_json::json!({"cases": [{
            "name": "missing", "direction": "handshake",
            "path": "/ws", "expectedRejection": "http_403"
        }]});
        assert!(check_rejections(&missing).unwrap_err().contains("origin"));
    }
}
