//! Verify the Live Import v1 contract schema, documentation, optimizer alignment, and examples.

use crate::Result;
use live_import_contract::{
    ALLOWED_ORIGINS, CLOSE_INCOMPATIBLE_VERSION, CLOSE_INVALID_MESSAGE, ENDPOINT_PATH, LeaseRole,
    PROTOCOL_VERSION, ServerMessage, is_allowed_origin, parse_and_validate_client_message,
    parse_and_validate_server_message,
};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;

const EXAMPLE_FILES: [&str; 9] = [
    "01-initial-connection.json",
    "02-late-connection.json",
    "03-equipment-swap-and-unequip.json",
    "04-upgrade-and-progression.json",
    "05-confirmed-removal.json",
    "06-interrupted-capture-and-resync.json",
    "07-new-login-and-account-switch.json",
    "08-competing-tabs-and-handover.json",
    "09-invalid-messages.json",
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
        "ws://127.0.0.1:23314/ws",
        "http://localhost:4200",
        "http://localhost:4300",
        "protocolVersion",
        "4000",
        "4001",
        "1001",
        "1003",
        "requiresNewLogin",
    ] {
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
        if filename == "09-invalid-messages.json" {
            let cases = scenario["cases"]
                .as_array()
                .ok_or("09-invalid-messages.json missing cases array")?;
            if cases.is_empty() {
                return Err("09-invalid-messages.json cases array is empty".to_owned());
            }
            for case in cases {
                let name = case["name"].as_str().unwrap_or("<unnamed>");
                let direction = case["direction"]
                    .as_str()
                    .ok_or_else(|| format!("{name}: missing direction"))?;
                let expected = case["expectedRejection"]
                    .as_str()
                    .ok_or_else(|| format!("{name}: missing expectedRejection"))?;
                match direction {
                    "handshake" => {
                        let origin = case["origin"].as_str().unwrap_or("");
                        let path = case["path"].as_str().unwrap_or("");
                        let actual = if !is_allowed_origin(origin) {
                            "http_403"
                        } else if path != ENDPOINT_PATH {
                            "http_404"
                        } else {
                            "accepted"
                        };
                        if actual != expected {
                            return Err(format!(
                                "{filename} case {name}: expected {expected}, got {actual}"
                            ));
                        }
                    }
                    "server_to_client" | "client_to_server" => {
                        let raw = case["message"].to_string();
                        let res = if direction == "server_to_client" {
                            parse_and_validate_server_message(&raw).map(|_| ())
                        } else {
                            parse_and_validate_client_message(&raw).map(|_| ())
                        };
                        let err = res.err().ok_or_else(|| {
                            format!("{filename} case {name}: invalid message was accepted")
                        })?;
                        let expected_code = if expected == "close_4000" {
                            CLOSE_INCOMPATIBLE_VERSION
                        } else {
                            CLOSE_INVALID_MESSAGE
                        };
                        if err.close_code() != expected_code {
                            return Err(format!(
                                "{filename} case {name}: expected close code {expected_code}, got {} ({err})",
                                err.close_code()
                            ));
                        }
                    }
                    other => {
                        return Err(format!(
                            "{filename} case {name}: unexpected direction {other}"
                        ));
                    }
                }
                total_items += 1;
            }
            continue;
        }

        let steps = scenario["steps"]
            .as_array()
            .ok_or_else(|| format!("{filename} missing steps array"))?;
        if steps.is_empty() {
            return Err(format!("{filename} steps array is empty"));
        }

        let mut tab_lease: HashMap<String, LeaseRole> = HashMap::new();
        let mut tab_has_snapshot: HashMap<String, bool> = HashMap::new();

        for step in steps {
            let step_num = step["step"].as_u64().unwrap_or(0);
            let origin = step["origin"]
                .as_str()
                .ok_or_else(|| format!("{filename} step {step_num}: missing origin"))?;
            if !is_allowed_origin(origin) {
                return Err(format!(
                    "{filename} step {step_num}: disallowed origin {origin:?}"
                ));
            }
            let tab = step["tab"]
                .as_str()
                .ok_or_else(|| format!("{filename} step {step_num}: missing tab"))?
                .to_owned();
            let direction = step["direction"]
                .as_str()
                .ok_or_else(|| format!("{filename} step {step_num}: missing direction"))?;
            let raw = step["message"].to_string();

            match direction {
                "server_to_client" => {
                    let parsed = parse_and_validate_server_message(&raw)
                        .map_err(|err| format!("{filename} step {step_num}: {err}"))?;
                    match &parsed {
                        ServerMessage::Lease(lease) => {
                            tab_lease.insert(tab.clone(), lease.role);
                            if lease.role == LeaseRole::Active {
                                tab_has_snapshot.insert(tab.clone(), false);
                            }
                        }
                        ServerMessage::Snapshot(_) => {
                            if tab_lease.get(&tab).is_some_and(|&r| r != LeaseRole::Active) {
                                return Err(format!(
                                    "{filename} step {step_num}: snapshot sent to standby tab {tab}"
                                ));
                            }
                            tab_has_snapshot.insert(tab, true);
                        }
                        ServerMessage::Delta(_) => {
                            if tab_lease.get(&tab).is_some_and(|&r| r != LeaseRole::Active) {
                                return Err(format!(
                                    "{filename} step {step_num}: delta sent to standby tab {tab}"
                                ));
                            }
                            if tab_has_snapshot.get(&tab).copied() == Some(false) {
                                return Err(format!(
                                    "{filename} step {step_num}: delta sent before snapshot on active tab {tab}"
                                ));
                            }
                        }
                        _ => {}
                    }
                }
                "client_to_server" => {
                    parse_and_validate_client_message(&raw)
                        .map_err(|err| format!("{filename} step {step_num}: {err}"))?;
                }
                other => {
                    return Err(format!(
                        "{filename} step {step_num}: unexpected direction {other}"
                    ));
                }
            }
            total_items += 1;
        }
    }

    Ok(total_items)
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
}
