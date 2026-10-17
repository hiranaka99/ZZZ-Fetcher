"""Reproduce pinned assets, or validate them offline: python scripts/update_assets.py --check."""
import argparse
import hashlib
import json
import re
import tempfile
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ASSETS = ROOT / "assets"
LOCK = ASSETS / "lock.json"
ROLES = {"attack", "stun", "anomaly", "support", "defense", "rupture", "armorer"}


def encoded(value):
    return (json.dumps(value, indent=2, ensure_ascii=False) + "\n").encode()


def digest(data):
    return hashlib.sha256(data).hexdigest()


def array(source, name):
    match = re.search(r"export const " + name + r"\s*=\s*\[([\s\S]*?)\]\s*as const", source)
    if not match:
        raise ValueError(f"upstream array changed: {name}")
    return re.findall(r"'([^']+)'", re.sub(r"//[^\n]*", "", match[1]))


def contract(disc_source, char_source, common_source):
    """Extract actual consumer rules; fail when the upstream shape changes."""
    elements = array(disc_source, "allElementalDmgMainStatKeys")
    slots = {}
    for key, body in re.findall(r"'([1-6])':\s*\[([^\]]+)\]", disc_source):
        slots[key] = re.findall(r"'([^']+)'", body)
        if "...allElementalDmgMainStatKeys" in body:
            slots[key].extend(elements)
    level_table = re.search(r"export const discMaxLevel[\s\S]*?=\s*\{([^}]+)\}", disc_source)
    if not level_table:
        raise ValueError("upstream disc level table changed")
    levels = dict((rank, int(level)) for rank, level in re.findall(r"([SAB]):\s*(\d+),", level_table[1]))
    rolls = {rank: {"low": int(low), "high": int(high), "numUpgrades": int(upgrades)}
             for rank, low, high, upgrades in re.findall(r"([SAB]):\s*\{\s*low:\s*(\d+),\s*high:\s*(\d+),\s*numUpgrades:\s*(\d+)\s*\}", disc_source)}
    if len(slots) != 6 or len(levels) != 3 or len(rolls) != 3:
        raise ValueError("upstream disc rules changed; review contract extraction")
    milestone_table = re.search(r"export const milestoneMaxLevelLow\s*=\s*\[([^\]]+)\]", common_source)
    if not milestone_table:
        raise ValueError("upstream promotion limits changed")
    milestones = [int(value) for value in re.findall(r"\d+", milestone_table[1])] + [60]

    def caps(function):
        body = re.search(r"export function " + function + r"\([^)]*\)\s*\{([^}]+)\}", common_source)
        if not body:
            raise ValueError(f"upstream skill limits changed: {function}")
        thresholds = [(int(level), int(value)) for level, value in re.findall(r"if \(level < (\d+)\) return (\d+)", body[1])]
        final = re.search(r"return (\d+)\s*$", body[1].strip())
        if not thresholds or not final:
            raise ValueError(f"upstream skill limit shape changed: {function}")
        return [next((value for threshold, value in thresholds if level < threshold), int(final[1])) for level in range(1, 61)]

    return {"discMaxLevel": levels, "discRolls": rolls, "mainStatsBySlot": slots,
            "substats": array(disc_source, "allDiscSubStatKeys"),
            "specialties": array(char_source, "allSpecialityKeys"),
            "milestoneMaxLevel": milestones, "skillCapsByLevel": caps("skillByLevel"), "coreCapsByLevel": caps("coreByLevel")}


def validate(files):
    load = lambda name: json.loads(files[name])
    dm, entries = load("datamine.json"), load("nap.json")
    by_name = {e["name"]: e for e in entries}
    commands = [e for e in entries if e.get("cmd_id") is not None]
    by_cmd = {e["cmd_id"]: e for e in commands}
    if len(by_name) != len(entries) or len(by_cmd) != len(commands):
        raise ValueError("duplicate protocol names/commands")
    visited = set()

    def walk(entry):
        if entry["name"] in visited:
            return
        visited.add(entry["name"])
        for field in entry["fields"]:
            if not field.get("is_native_type") and not field.get("is_enum"):
                walk(by_name[field["type"]])

    layouts = [("cmdGetEquipDataScRsp", "equipData", "discs", "discInfo"),
               ("cmdGetWeaponDataScRsp", "weaponData", "weapons", "weaponInfo"),
               ("cmdGetAvatarDataScRsp", "agentData", "agents", "agentInfo")]
    walk(by_cmd[dm["cmdPlayerGetTokenScRsp"]])
    for command, wrapper, items, layout in layouts:
        entry = by_cmd[dm[command]]
        walk(entry)
        if sum(f["type"] == "int32" for f in entry["fields"]) != 1:
            raise ValueError(f"ambiguous status field in {command}")
        nested = next(f for f in entry["fields"] if f["number"] == dm[wrapper][items])
        fields = {f["number"]: f for f in by_name[nested["type"]]["fields"]}
        if not set(dm[layout].values()) <= fields.keys():
            raise ValueError(f"datamine field mismatch in {layout}")
        # Check all nested layouts used by extraction, not just the root list.
        for name, kind in [("mainStat", "discStat"), ("subStats", "discStat"), ("skills", "agentSkill"), ("dressed_equips", "agentEquip")]:
            if name in dm[layout]:
                child = by_name[fields[dm[layout][name]]["type"]]
                if not set(dm[kind].values()) <= {f["number"] for f in child["fields"]}:
                    raise ValueError(f"datamine field mismatch in {kind}")
    characters = load("characterMap.json")
    for key, metadata in characters.items():
        if not key.isdigit() or not metadata["key"] or metadata["specialty"] not in ROLES:
            raise ValueError(f"invalid character metadata {key}")
    for name in ["discIdMap.json", "wengineIdMap.json"]:
        if any(not k.isdigit() or not v for k, v in load(name).items()):
            raise ValueError(f"invalid ID map {name}")
    rules = load("optimizer-contract.json")
    if any(m["specialty"] not in rules["specialties"] for m in characters.values()):
        raise ValueError("character specialty absent from consumer contract")


def refresh(lock, accept_hashes):
    sources = {}
    for name, pin in lock["sources"].items():
        request = urllib.request.Request(pin["url"], headers={"User-Agent": "zzz-fetcher-asset-update"})
        with urllib.request.urlopen(request, timeout=60) as response:
            data = response.read()
        checksum = digest(data)
        if not accept_hashes and pin.get("sha256") != checksum:
            raise ValueError(f"source checksum changed: {name}; review pins before --accept-new-hashes")
        pin["sha256"] = checksum
        sources[name] = data
    keys = json.loads(sources["characterIds"])
    metadata = {game_id: {"key": key, "specialty": role}
                for key, game_id, role in re.findall(r'"([^"\\]+)":\{"id":"(\d+)","rarity":"[AS]","attribute":"[^"\\]+","specialty":"([^"\\]+)"', sources["optimizerBundle"].decode())
                if keys.get(game_id) == key}
    if set(metadata) != set(keys):
        raise ValueError("optimizer bundle character coverage changed; update extractor")
    files = {"datamine.json": sources["datamine"], "nap.json": sources["protocol"],
             "discIdMap.json": sources["discIds"], "wengineIdMap.json": sources["wengineIds"],
             "characterMap.json": encoded(dict(sorted(metadata.items(), key=lambda item: int(item[0])))),
             "optimizer-contract.json": encoded(contract(sources["discRules"].decode(), sources["characterRules"].decode(), sources["commonRules"].decode()))}
    files = {name: data.replace(b"\r\n", b"\n") for name, data in files.items()}
    validate(files)
    lock["files"] = {name: digest(data) for name, data in files.items()}
    # Download and validate the whole snapshot before touching any bundled file.
    # The lock is committed last; --check detects interrupted replacements.
    with tempfile.TemporaryDirectory(dir=ASSETS) as stage:
        for name, data in files.items():
            Path(stage, name).write_bytes(data)
        for name in files:
            Path(stage, name).replace(ASSETS / name)
        staged_lock = Path(stage, "lock.json")
        staged_lock.write_bytes(encoded(lock))
        staged_lock.replace(LOCK)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true", help="validate the snapshot offline")
    mode.add_argument("--refresh", action="store_true", help="download the pinned snapshot")
    parser.add_argument("--accept-new-hashes", action="store_true", help="explicitly accept reviewed source changes during refresh")
    args = parser.parse_args()
    lock = json.loads(LOCK.read_text(encoding="utf-8"))
    for name, pin in lock["sources"].items():
        revision = lock["protocolRevision"] if name in {"datamine", "protocol"} else lock["optimizerRevision"]
        if name != "optimizerBundle" and revision not in pin["url"]:
            raise ValueError(f"source URL does not match its pinned revision: {name}")
    if args.refresh:
        refresh(lock, args.accept_new_hashes)
    else:
        if args.accept_new_hashes:
            parser.error("--accept-new-hashes requires --refresh")
        files = {name: (ASSETS / name).read_bytes() for name in lock["files"]}
        for name, expected in lock["files"].items():
            if digest(files[name]) != expected:
                raise ValueError(f"bundled asset checksum mismatch: {name}")
        validate(files)
    print("Asset checksums, metadata coverage, and protocol layouts verified.")


if __name__ == "__main__":
    main()
