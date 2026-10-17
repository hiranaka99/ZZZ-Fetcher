"""Generate synthetic reference traffic, independently of the Rust decoder."""
import argparse
import base64
import json
import struct
from pathlib import Path

root = Path(__file__).resolve().parents[1]
dm = json.loads((root / 'assets/datamine.json').read_text(encoding="utf-8"))
entries = json.loads((root / 'assets/nap.json').read_text(encoding="utf-8"))
by_cmd = {e['cmd_id']: e for e in entries if e.get('cmd_id') is not None}
by_name = {e['name']: e for e in entries}

def varint(n):
    out = bytearray()
    while n > 127:
        out.append((n & 127) | 128)
        n >>= 7
    out.append(n)
    return bytes(out)

def message(entry, values):
    out = bytearray()
    fields = {f['number']: f for f in entry['fields']}
    for number, value in values:
        field = fields[number]
        if isinstance(value, list):
            value = message(by_name[field['type']], value)
        if isinstance(value, bytes):
            out.extend(varint((number << 3) | 2) + varint(len(value)) + value)
        else:
            out.extend(varint(number << 3) + varint(value ^ (field.get('xor_value') or 0)))
    return bytes(out)

def mt_pad(seed, big_endian):
    mask = (1 << 64) - 1
    mt = [seed]
    for i in range(1, 312):
        mt.append((6364136223846793005 * (mt[-1] ^ (mt[-1] >> 62)) + i) & mask)
    pad = bytearray()
    for i in range(512):
        if i % 312 == 0:
            for j in range(312):
                x = (mt[j] & 0xffffffff80000000) | (mt[(j + 1) % 312] & 0x7fffffff)
                mt[j] = mt[(j + 156) % 312] ^ (x >> 1) ^ (0xb5026f5aa96619e9 if x & 1 else 0)
        x = mt[i % 312]
        x ^= (x >> 29) & 0x5555555555555555
        x ^= (x << 17) & 0x71d67fffeda60000
        x ^= (x << 37) & 0xfff7eee000000000
        x ^= x >> 43
        pad.extend(x.to_bytes(8, 'big' if big_endian else 'little'))
    return pad

anchor = 1700000000
server_key = 0x1122334455667788
# First output of System.Random(seed), independently obtained with PowerShell.
seed = (62135596800 + anchor) & 0xffffffff
client_key = (1520837169 << 32) | seed
initial_pad = mt_pad(int(dm['xorSeeds']['Europe'], 16), False)
session_pad = mt_pad(server_key ^ client_key, True)

rsa_source = (root / 'src/crypto/rsa.rs').read_text(encoding="utf-8")
modulus_text = rsa_source.split('const MODULUS_HEX: &str = "', 1)[1].split('";', 1)[0]
modulus = int(''.join(modulus_text.replace('\\', '').split()), 16)
em = b'\x00\x02' + b'\xab' * 117 + b'\x00' + server_key.to_bytes(8, 'little')
ciphertext = pow(int.from_bytes(em, 'big'), 65537, modulus).to_bytes(128, 'big')
token_entry = by_cmd[dm['cmdPlayerGetTokenScRsp']]
token_field = next(f['number'] for f in token_entry['fields'] if f['type'] == 'string')
token = message(token_entry, [(token_field, base64.b64encode(ciphertext))])

weapon = [(dm['weaponInfo'][key], value) for key, value in
          [('id', 12001), ('uid', 55), ('level', 60), ('phase', 5), ('modification', 5)]]
weapon_body = message(by_cmd[dm['cmdGetWeaponDataScRsp']], [(dm['weaponData']['weapons'], weapon)])
def stat(key, rolls):
    return [(dm['discStat']['key'], key), (dm['discStat']['add_value'], rolls)]
disc = [(dm['discInfo'][key], value) for key, value in [('uid', 100), ('id', 31041), ('level', 15)]]
disc += [(dm['discInfo']['mainStat'], stat(11103, 0)),
         (dm['discInfo']['subStats'], stat(20103, 2)), (dm['discInfo']['subStats'], stat(12102, 1)),
         (dm['discInfo']['subStats'], stat(13103, 2)), (dm['discInfo']['subStats'], stat(13102, 3))]
disc_body = message(by_cmd[dm['cmdGetEquipDataScRsp']], [(dm['equipData']['discs'], disc)])
agent = [(dm['agentInfo'][key], value) for key, value in
         [('id', 1021), ('level', 60), ('promotion', 6), ('weaponUid', 55), ('mindscape', 3)]]
for kind, level in enumerate([3, 4, 2, 5, 1, 6]):
    agent.append((dm['agentInfo']['skills'], [(dm['agentSkill']['skill_type'], [0, 1, 2, 3, 5, 6][kind]),
                                           (dm['agentSkill']['level'], level)]))
agent.append((dm['agentInfo']['dressed_equips'], [(dm['agentEquip']['uid'], 100),
                                                (dm['agentEquip']['slot'], 1)]))
agent_body = message(by_cmd[dm['cmdGetAvatarDataScRsp']], [(dm['agentData']['agents'], agent)])

def framed(cmd, body, pad):
    return b'ZZZ!' + struct.pack('>HHI', cmd, 0, len(body)) + bytes(b ^ pad[i % 4096] for i, b in enumerate(body))

def packet(sn, frg, body):
    kcp = struct.pack('<IIBBHIIII', 1, 2, 81, frg, 10, 1000, sn, 0, len(body)) + body
    udp = struct.pack('>HHHH', 20501, 50000, 8 + len(kcp), 0) + kcp
    ip = struct.pack('>BBHHHBBH4s4s', 0x45, 0, 20 + len(udp), 0, 0, 64, 17, 0,
                     bytes([1, 2, 3, 4]), bytes([5, 6, 7, 8])) + udp
    return (b'\x00' * 12 + b'\x08\x00' + ip).hex()

token_frame = framed(dm['cmdPlayerGetTokenScRsp'], token, initial_pad)
weapon_frame = framed(dm['cmdGetWeaponDataScRsp'], weapon_body, session_pad)
disc_frame = framed(dm['cmdGetEquipDataScRsp'], disc_body, session_pad)
agent_frame = framed(dm['cmdGetAvatarDataScRsp'], agent_body, session_pad)
assert len(weapon_body) < 32 <= len(disc_body)
split = len(agent_frame) // 2
fixture = {
    'description': 'Synthetic reference traffic; contains no account data. Includes a short response, duplicates, fragmentation and delayed data.',
    'upstreamCommit': json.loads((root / 'assets/lock.json').read_text(encoding='utf-8'))['protocolRevision'],
    'anchor': anchor,
    'packets': [packet(7, 0, token_frame), packet(8, 0, weapon_frame), packet(8, 0, weapon_frame),
                packet(9, 0, disc_frame), packet(10, 1, agent_frame[:split]),
                packet(11, 0, agent_frame[split:]), packet(11, 0, agent_frame[split:])],
    'expected': {
        'format': 'ZOD', 'version': 1, 'source': 'fixture',
        'characters': [{'equippedEngine': '', 'key': 'Nekomata', 'specialty': 'attack', 'level': 60, 'mindscape': 3,
                        'promotion': 5, 'core': 0, 'dodge': 2, 'basic': 3, 'chain': 5, 'special': 4,
                        'assist': 6, 'potential': 0, 'id': 'Nekomata'}],
        'discs': [{'setKey': 'WoodpeckerElectro', 'slotKey': '1', 'level': 15, 'rarity': 'S',
                   'mainStatKey': 'hp', 'location': 'Nekomata', 'lock': False, 'trash': False,
                   'substats': [{'key': 'crit_', 'upgrades': 2}, {'key': 'atk_', 'upgrades': 1}, {'key': 'def', 'upgrades': 2}, {'key': 'def_', 'upgrades': 3}]}],
        'wengines': [{'key': 'LunarPleniluna', 'level': 60, 'modification': 5, 'phase': 5,
                     'location': 'Nekomata', 'lock': False, 'id': 'zzz_wengine_55'}]
    }
}
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--check', action='store_true', help='fail if the checked-in fixture differs')
parser.add_argument('--export', type=Path, help='also write the synthetic expected optimizer export')
args = parser.parse_args()
fixture_path = root / 'tests/fixtures/inventory.json'
expected_bytes = (json.dumps(fixture, indent=2) + '\n').encode('utf-8')
if args.check:
    if fixture_path.read_bytes() != expected_bytes:
        raise SystemExit('Fixture is stale; run python scripts/generate_fixture.py')
    print('Synthetic fixture matches its independent generator.')
else:
    fixture_path.write_bytes(expected_bytes)
    print(f'Wrote {fixture_path}')
if args.export:
    args.export.write_text(json.dumps(fixture['expected'], indent=2) + '\n', encoding='utf-8')
    print(f'Wrote synthetic optimizer export {args.export}')
