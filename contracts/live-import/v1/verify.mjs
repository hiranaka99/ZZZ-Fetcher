#!/usr/bin/env node
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const HERE = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(HERE, '..', '..', '..');

const ENDPOINT_PATH = '/ws';
const PROTOCOL_VERSION = 1;

const EXPECTED_EXAMPLES = [
  '01-initial-connection.json',
  '02-late-connection.json',
  '03-equipment-swap-and-unequip.json',
  '04-upgrade-and-progression.json',
  '05-confirmed-removal.json',
  '06-interrupted-capture-and-resync.json',
  '07-new-login-and-account-switch.json',
  '08-competing-tabs-and-handover.json',
  '09-invalid-messages.json',
  '10-account-data.json',
];

function readJson(relPath) {
  const fullPath = resolve(REPO_ROOT, relPath);
  return JSON.parse(readFileSync(fullPath, 'utf8'));
}

function resolvePointer(root, ref) {
  if (!ref.startsWith('#/')) {
    throw new Error(`Unsupported $ref ${ref}`);
  }
  const parts = ref
    .slice(2)
    .split('/')
    .map((p) => p.replace(/~1/g, '/').replace(/~0/g, '~'));
  let cur = root;
  for (const part of parts) {
    if (cur == null || typeof cur !== 'object' || !(part in cur)) {
      throw new Error(`Unresolvable $ref ${ref}`);
    }
    cur = cur[part];
  }
  return cur;
}

function jsonTypeMatches(value, expectedType) {
  switch (expectedType) {
    case 'object':
      return value !== null && typeof value === 'object' && !Array.isArray(value);
    case 'array':
      return Array.isArray(value);
    case 'string':
      return typeof value === 'string';
    case 'integer':
      return typeof value === 'number' && Number.isInteger(value);
    case 'number':
      return typeof value === 'number' && Number.isFinite(value);
    case 'boolean':
      return typeof value === 'boolean';
    case 'null':
      return value === null;
    default:
      throw new Error(`Unsupported schema type ${expectedType}`);
  }
}

function deepEqual(a, b) {
  if (a === b) return true;
  if (typeof a !== typeof b || a === null || b === null) return false;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  if (Array.isArray(a)) {
    return a.length === b.length && a.every((v, i) => deepEqual(v, b[i]));
  }
  if (typeof a === 'object') {
    const ka = Object.keys(a);
    const kb = Object.keys(b);
    return ka.length === kb.length && ka.every((k) => k in b && deepEqual(a[k], b[k]));
  }
  return false;
}

function validateSchema(rootSchema, schema, value, path = '$') {
  const errors = [];
  if (!schema || typeof schema !== 'object') {
    return [`${path}: invalid schema node`];
  }

  if (schema.$ref) {
    const target = resolvePointer(rootSchema, schema.$ref);
    errors.push(...validateSchema(rootSchema, target, value, path));
  }

  if ('const' in schema && !deepEqual(value, schema.const)) {
    errors.push(`${path}: expected const ${JSON.stringify(schema.const)}, got ${JSON.stringify(value)}`);
  }

  if (schema.enum && !schema.enum.some((opt) => deepEqual(value, opt))) {
    errors.push(`${path}: value ${JSON.stringify(value)} not in enum ${JSON.stringify(schema.enum)}`);
  }

  if (schema.type !== undefined) {
    const types = Array.isArray(schema.type) ? schema.type : [schema.type];
    if (!types.some((t) => jsonTypeMatches(value, t))) {
      errors.push(`${path}: expected type ${types.join('|')}, got ${Array.isArray(value) ? 'array' : value === null ? 'null' : typeof value}`);
      return errors;
    }
  }

  if (typeof value === 'string') {
    if (schema.minLength !== undefined && value.length < schema.minLength) {
      errors.push(`${path}: string shorter than minLength ${schema.minLength}`);
    }
    if (schema.pattern !== undefined) {
      const re = new RegExp(schema.pattern);
      if (!re.test(value)) {
        errors.push(`${path}: string ${JSON.stringify(value)} does not match /${schema.pattern}/`);
      }
    }
  }

  if (typeof value === 'number') {
    if (schema.minimum !== undefined && value < schema.minimum) {
      errors.push(`${path}: number ${value} < minimum ${schema.minimum}`);
    }
    if (schema.maximum !== undefined && value > schema.maximum) {
      errors.push(`${path}: number ${value} > maximum ${schema.maximum}`);
    }
  }

  if (Array.isArray(value)) {
    if (schema.minItems !== undefined && value.length < schema.minItems) {
      errors.push(`${path}: array length ${value.length} < minItems ${schema.minItems}`);
    }
    if (schema.maxItems !== undefined && value.length > schema.maxItems) {
      errors.push(`${path}: array length ${value.length} > maxItems ${schema.maxItems}`);
    }
    if (schema.items) {
      value.forEach((item, idx) => {
        errors.push(...validateSchema(rootSchema, schema.items, item, `${path}[${idx}]`));
      });
    }
  }

  if (value !== null && typeof value === 'object' && !Array.isArray(value)) {
    if (schema.required) {
      for (const reqKey of schema.required) {
        if (!(reqKey in value)) {
          errors.push(`${path}: missing required property ${reqKey}`);
        }
      }
    }
    if (schema.properties) {
      for (const [k, propSchema] of Object.entries(schema.properties)) {
        if (k in value) {
          errors.push(...validateSchema(rootSchema, propSchema, value[k], `${path}.${k}`));
        }
      }
    }
    if (schema.additionalProperties === false && schema.properties) {
      for (const k of Object.keys(value)) {
        if (!(k in schema.properties)) {
          errors.push(`${path}: unknown property ${k}`);
        }
      }
    }
  }

  if (schema.allOf) {
    for (const sub of schema.allOf) {
      errors.push(...validateSchema(rootSchema, sub, value, path));
    }
  }

  if (schema.anyOf) {
    const anyPassed = schema.anyOf.some((sub) => validateSchema(rootSchema, sub, value, path).length === 0);
    if (!anyPassed) {
      errors.push(`${path}: failed anyOf constraint`);
    }
  }

  if (schema.oneOf) {
    const matches = schema.oneOf.filter((sub) => validateSchema(rootSchema, sub, value, path).length === 0).length;
    if (matches !== 1) {
      errors.push(`${path}: expected exactly 1 oneOf match, got ${matches}`);
    }
  }

  if (schema.not) {
    if (validateSchema(rootSchema, schema.not, value, path).length === 0) {
      errors.push(`${path}: matched forbidden 'not' subschema`);
    }
  }

  if (schema.if) {
    const condOk = validateSchema(rootSchema, schema.if, value, path).length === 0;
    if (condOk && schema.then) {
      errors.push(...validateSchema(rootSchema, schema.then, value, path));
    } else if (!condOk && schema.else) {
      errors.push(...validateSchema(rootSchema, schema.else, value, path));
    }
  }

  return errors;
}

function validateLevelMilestone(level, milestone, label) {
  if (level < 1 || level > 60) {
    return `level ${level} outside 1..60`;
  }
  if (milestone < 0 || milestone > 5) {
    return `${label} ${milestone} outside 0..5`;
  }
  const min = milestone * 10;
  const max = min + 10;
  if (level < min || level > max) {
    return `level ${level} and ${label} ${milestone} disagree`;
  }
  return null;
}

function validateDiscSemantics(disc, contract) {
  const maxLevel = contract.discMaxLevel[disc.rarity];
  if (disc.level > maxLevel) {
    return `disc ${disc.id}: level ${disc.level} > ${maxLevel} for rarity ${disc.rarity}`;
  }
  const allowedMains = contract.mainStatsBySlot[disc.slotKey];
  if (!allowedMains.includes(disc.mainStatKey)) {
    return `disc ${disc.id}: mainStatKey ${disc.mainStatKey} invalid for slot ${disc.slotKey}`;
  }
  const seen = new Set();
  let rolls = 0;
  const maxSubUpgrades = Math.floor(maxLevel / 3) + 1;
  for (const sub of disc.substats) {
    if (!contract.substats.includes(sub.key)) {
      return `disc ${disc.id}: invalid substat ${sub.key}`;
    }
    if (sub.key === disc.mainStatKey) {
      return `disc ${disc.id}: substat ${sub.key} matches mainStatKey`;
    }
    if (seen.has(sub.key)) {
      return `disc ${disc.id}: duplicate substat ${sub.key}`;
    }
    seen.add(sub.key);
    if (sub.upgrades < 1 || sub.upgrades > maxSubUpgrades) {
      return `disc ${disc.id}: substat ${sub.key} upgrades ${sub.upgrades} outside 1..${maxSubUpgrades}`;
    }
    rolls += sub.upgrades;
  }
  const low = contract.discRolls[disc.rarity].low + Math.floor(disc.level / 3);
  const high = low + 1;
  const minSubs = Math.min(low, 4);
  if (rolls < low || rolls > high || disc.substats.length < minSubs || disc.substats.length > 4) {
    return `disc ${disc.id}: substats ${disc.substats.length} / rolls ${rolls} invalid for level ${disc.level} rarity ${disc.rarity}`;
  }
  if (disc.substats.length < 4 && disc.substats.some((s) => s.upgrades > 1)) {
    return `disc ${disc.id}: substat upgraded before all four unlocked`;
  }
  return null;
}

function validateAgentSemantics(agent, contract) {
  if (agent.id !== agent.key) {
    return `agent id ${agent.id} !== key ${agent.key}`;
  }
  const err = validateLevelMilestone(agent.level, agent.promotion, 'promotion');
  if (err) return `agent ${agent.key}: ${err}`;
  if (!contract.specialties.includes(agent.specialty)) {
    return `agent ${agent.key}: invalid specialty ${agent.specialty}`;
  }
  const coreMax = contract.coreCapsByLevel[agent.level - 1];
  const skillMax = contract.skillCapsByLevel[agent.level - 1];
  if (agent.core > coreMax) {
    return `agent ${agent.key}: core ${agent.core} > cap ${coreMax}`;
  }
  for (const skill of ['basic', 'special', 'dodge', 'chain', 'assist']) {
    if (agent[skill] < 1 || agent[skill] > skillMax) {
      return `agent ${agent.key}: ${skill} ${agent[skill]} outside 1..${skillMax}`;
    }
  }
  return null;
}

function validateWengineSemantics(wengine) {
  const err = validateLevelMilestone(wengine.level, wengine.modification, 'modification');
  if (err) return `wengine ${wengine.id}: ${err}`;
  return null;
}

function validateMessageSemantics(direction, msg, contract, rootSchema) {
  if (direction !== 'client_to_server' && direction !== 'server_to_client') {
    throw new Error(`Unexpected message direction ${direction}`);
  }
  if (msg == null || typeof msg !== 'object' || Array.isArray(msg)) {
    return { kind: 'close_4001', reason: 'message is not an object' };
  }
  if (!('protocolVersion' in msg)) {
    return { kind: 'close_4001', reason: 'missing protocolVersion' };
  }
  if (Number.isInteger(msg.protocolVersion) && msg.protocolVersion !== PROTOCOL_VERSION) {
    return { kind: 'close_4000', reason: `unsupported protocolVersion ${msg.protocolVersion}` };
  }

  const defName = direction === 'server_to_client' ? 'ServerMessage' : 'ClientMessage';
  const schemaErrs = validateSchema(rootSchema, rootSchema.$defs[defName], msg);
  if (schemaErrs.length > 0) {
    return { kind: 'close_4001', reason: schemaErrs.join('; ') };
  }

  if (msg.account && msg.account.status === 'verified') {
    if (msg.account.id !== `${msg.account.region}:${msg.account.uid}`) {
      return { kind: 'close_4001', reason: 'verified account id mismatch' };
    }
  }

  if (msg.type === 'snapshot') {
    const agentKeys = new Set();
    for (const agent of msg.agents) {
      const err = validateAgentSemantics(agent, contract);
      if (err) return { kind: 'close_4001', reason: err };
      if (agentKeys.has(agent.key)) return { kind: 'close_4001', reason: `duplicate agent ${agent.key}` };
      agentKeys.add(agent.key);
    }
    const discIds = new Set();
    const equippedSlots = new Set();
    for (const disc of msg.discs) {
      const err = validateDiscSemantics(disc, contract);
      if (err) return { kind: 'close_4001', reason: err };
      if (discIds.has(disc.id)) return { kind: 'close_4001', reason: `duplicate disc ${disc.id}` };
      discIds.add(disc.id);
      if (disc.location) {
        if (!agentKeys.has(disc.location)) {
          return { kind: 'close_4001', reason: `disc ${disc.id} equipped on unknown agent ${disc.location}` };
        }
        const slotTag = `${disc.location}:${disc.slotKey}`;
        if (equippedSlots.has(slotTag)) {
          return { kind: 'close_4001', reason: `duplicate equipped slot ${slotTag}` };
        }
        equippedSlots.add(slotTag);
      }
    }
    const wengineIds = new Set();
    const equippedWengines = new Set();
    for (const wengine of msg.wengines) {
      const err = validateWengineSemantics(wengine);
      if (err) return { kind: 'close_4001', reason: err };
      if (wengineIds.has(wengine.id)) return { kind: 'close_4001', reason: `duplicate wengine ${wengine.id}` };
      wengineIds.add(wengine.id);
      if (wengine.location) {
        if (!agentKeys.has(wengine.location)) {
          return { kind: 'close_4001', reason: `wengine ${wengine.id} equipped on unknown agent ${wengine.location}` };
        }
        if (equippedWengines.has(wengine.location)) {
          return { kind: 'close_4001', reason: `multiple wengines equipped on ${wengine.location}` };
        }
        equippedWengines.add(wengine.location);
      }
    }
  }

  if (msg.type === 'delta') {
    if (msg.seq !== msg.baseSeq + 1) {
      return { kind: 'close_4001', reason: `delta seq ${msg.seq} !== baseSeq + 1 (${msg.baseSeq + 1})` };
    }
    let totalChanges = 0;
    for (const sectionName of ['discs', 'wengines', 'agents']) {
      const sec = msg[sectionName];
      if (!sec) continue;
      const upsert = sec.upsert ?? [];
      const remove = sec.remove ?? [];
      totalChanges += upsert.length + remove.length;
      const upIds = new Set();
      for (const item of upsert) {
        let err = null;
        if (sectionName === 'discs') err = validateDiscSemantics(item, contract);
        if (sectionName === 'wengines') err = validateWengineSemantics(item);
        if (sectionName === 'agents') err = validateAgentSemantics(item, contract);
        if (err) return { kind: 'close_4001', reason: err };
        if (upIds.has(item.id)) return { kind: 'close_4001', reason: `duplicate upsert ${item.id}` };
        upIds.add(item.id);
      }
      if (sectionName === 'discs') {
        const slots = new Set();
        for (const d of upsert) {
          if (d.location) {
            const key = `${d.location}:${d.slotKey}`;
            if (slots.has(key)) return { kind: 'close_4001', reason: `delta equips duplicate slot ${key}` };
            slots.add(key);
          }
        }
      }
      if (sectionName === 'wengines') {
        const locs = new Set();
        for (const w of upsert) {
          if (w.location) {
            if (locs.has(w.location)) return { kind: 'close_4001', reason: `delta equips multiple wengines on ${w.location}` };
            locs.add(w.location);
          }
        }
      }
      const remIds = new Set();
      for (const id of remove) {
        if (remIds.has(id)) return { kind: 'close_4001', reason: `duplicate remove ${id}` };
        remIds.add(id);
        if (upIds.has(id)) return { kind: 'close_4001', reason: `${id} in both upsert and remove` };
      }
    }
    if (totalChanges === 0) {
      return { kind: 'close_4001', reason: 'delta contains no changes' };
    }
  }

  return null;
}

function checkSchemaMatchesOptimizerContract(schema, contract) {
  const assertEq = (label, a, b) => {
    if (!deepEqual(a, b)) {
      throw new Error(`Schema/optimizer-contract mismatch for ${label}: ${JSON.stringify(a)} !== ${JSON.stringify(b)}`);
    }
  };
  assertEq('substats', schema.$defs.DiscSubstatKey.enum, contract.substats);
  assertEq('specialties', schema.$defs.Specialty.enum, contract.specialties);
  const allMainStats = Array.from(new Set(Object.values(contract.mainStatsBySlot).flat())).sort();
  assertEq('mainStats', [...schema.$defs.DiscMainStatKey.enum].sort(), allMainStats);
  assertEq('discMaxLevel.S', schema.$defs.LiveDisc.properties.level.maximum, contract.discMaxLevel.S);
  for (const [slot, expectedStats] of Object.entries(contract.mainStatsBySlot)) {
    const rule = schema.$defs.LiveDisc.allOf.find(
      (entry) => entry.if?.properties?.slotKey?.const === slot
    );
    if (!rule) {
      throw new Error(`LiveDisc schema missing mainStatKey rule for slot ${slot}`);
    }
    const schemaStats = rule.then.properties.mainStatKey.enum ?? [rule.then.properties.mainStatKey.const];
    assertEq(`mainStatsBySlot[${slot}]`, [...schemaStats].sort(), [...expectedStats].sort());
  }
  for (const [rarity, maxLevel] of Object.entries(contract.discMaxLevel)) {
    const { low, high, numUpgrades } = contract.discRolls[rarity];
    assertEq(`discRolls[${rarity}].high`, high, low + 1);
    assertEq(`discRolls[${rarity}].numUpgrades`, numUpgrades, Math.floor(maxLevel / 3));
    const rule = schema.$defs.LiveDisc.allOf.find(
      (entry) => entry.if?.properties?.rarity?.const === rarity
    );
    if (!rule || rule.then.properties.level.maximum !== maxLevel) {
      throw new Error(`LiveDisc schema missing/mismatched max level for rarity ${rarity}`);
    }
  }
}

function main() {
  const schema = readJson('contracts/live-import/v1/schema.json');
  const allowedOrigins = schema.$defs.AllowedOrigin.enum;
  const contract = readJson('assets/optimizer-contract.json');

  if (schema.$schema !== 'https://json-schema.org/draft/2020-12/schema') {
    throw new Error(`Unexpected schema dialect: ${schema.$schema}`);
  }
  checkSchemaMatchesOptimizerContract(schema, contract);

  let totalSteps = 0;
  for (const filename of EXPECTED_EXAMPLES) {
    const data = readJson(`contracts/live-import/v1/examples/${filename}`);
    if (filename === '09-invalid-messages.json') {
      if (!Array.isArray(data.cases) || data.cases.length === 0) {
        throw new Error(`${filename}: expected non-empty cases array`);
      }
      for (const c of data.cases) {
        if (typeof c.name !== 'string') throw new Error(`${filename}: invalid case name`);
        if (c.direction === 'handshake') {
          if (typeof c.origin !== 'string' || typeof c.path !== 'string') {
            throw new Error(`${filename} case ${c.name}: invalid handshake metadata`);
          }
          const originOk = allowedOrigins.includes(c.origin);
          const pathOk = c.path === ENDPOINT_PATH;
          const actual = !originOk ? 'http_403' : !pathOk ? 'http_404' : 'accepted';
          if (actual === 'accepted' || actual !== c.expectedRejection) {
            throw new Error(`${filename} case ${c.name}: expected ${c.expectedRejection}, got ${actual}`);
          }
        } else {
          if (!('message' in c)) throw new Error(`${filename} case ${c.name}: missing message`);
          const err = validateMessageSemantics(c.direction, c.message, contract, schema);
          if (!err || err.kind !== c.expectedRejection) {
            throw new Error(
              `${filename} case ${c.name}: expected ${c.expectedRejection}, got ${err ? `${err.kind} (${err.reason})` : 'ACCEPTED'}`
            );
          }
        }
        totalSteps += 1;
      }
      continue;
    }

    if (!Array.isArray(data.steps) || data.steps.length === 0) {
      throw new Error(`${filename}: expected non-empty steps array`);
    }
    const pending = new Map();
    for (const step of data.steps) {
      if (typeof step.tab !== 'string' || !Number.isSafeInteger(step.step) || step.step < 0) {
        throw new Error(`${filename}: invalid step number or tab`);
      }
      if (!allowedOrigins.includes(step.origin)) {
        throw new Error(`${filename} step ${step.step}: disallowed origin ${step.origin}`);
      }
      const err = validateMessageSemantics(step.direction, step.message, contract, schema);
      if (err) {
        throw new Error(`${filename} step ${step.step} (${step.message?.type}): ${err.reason}`);
      }
      totalSteps += 1;
      if (step.direction !== 'server_to_client') continue;

      // Some examples start mid-run. Require a specific next message only when
      // the example includes an active lease or ready status for this tab.
      const { tab, message: msg } = step;
      const previous = pending.get(tab);
      if (previous?.role === 'active' && msg.type !== 'status') {
        throw new Error(`${filename} step ${step.step}: expected status after active lease`);
      }
      if (previous?.state === 'ready') {
        if (msg.type !== 'snapshot' || msg.seq !== previous.latestSeq ||
            msg.runId !== previous.runId || msg.captureSession !== previous.captureSession ||
            !deepEqual(msg.account, previous.account)) {
          throw new Error(`${filename} step ${step.step}: expected snapshot matching ready status`);
        }
        pending.delete(tab);
      } else if (msg.type === 'lease' || (msg.type === 'status' && previous?.role !== 'standby')) {
        pending.set(tab, msg);
      } else if (previous && (msg.type === 'snapshot' || msg.type === 'delta')) {
        throw new Error(`${filename} step ${step.step}: unexpected inventory on tab ${tab}`);
      }
    }
    for (const [tab, msg] of pending) {
      if (msg.role === 'active' || msg.state === 'ready') {
        throw new Error(`${filename}: incomplete status or snapshot delivery to ${tab}`);
      }
    }
  }

  console.log(
    `Verified Live Import v1 schema, optimizer contract alignment, and ${EXPECTED_EXAMPLES.length} scenario files (${totalSteps} steps/cases).`
  );
}

main();
