//! The protocol pair: what ZZZ-Fetcher knows about one game version's protocol.
//!
//! `datamine.json` names the command IDs, the field numbers the fetcher reads
//! and the per-region XOR-pad seeds. `nap.json` describes every message and its
//! per-field XOR values. The two halves are only valid together, so the only
//! way to obtain a [`ProtocolPair`] is [`ProtocolPair::parse`], which checks
//! that they agree. The app and `cargo xtask update-assets` share this check,
//! so an asset refresh is accepted exactly when the app can decode it.

mod account_data;

pub use account_data::{
    AccountDataLayouts, BangbooLayout, ChannelsLayout, ChannelsResponse, ItemsLayout,
    PlayerLevelLayout, RecoveryLayout, WebKeyLayout,
};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;

/// Why a protocol pair was rejected; the message names the offending item.
#[derive(Debug)]
pub struct PairError(String);

impl fmt::Display for PairError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PairError {}

fn error(message: impl Into<String>) -> PairError {
    PairError(message.into())
}

/// One field of a message as described by `nap.json`.
#[derive(Debug, Deserialize)]
pub struct FieldSchema {
    pub number: u32,
    #[serde(default)]
    pub name: String,
    /// A protobuf scalar type, or the name of a message or enum.
    #[serde(rename = "type")]
    pub ty: String,
    /// The constant a scalar value is XORed with on the wire.
    pub xor_value: Option<u32>,
    #[serde(default)]
    pub repeated: bool,
    #[serde(default)]
    pub is_native_type: bool,
    #[serde(default)]
    pub is_enum: bool,
}

impl FieldSchema {
    /// Whether the field is a protobuf `map<K, V>` entry.
    #[must_use]
    pub fn is_map(&self) -> bool {
        self.ty.starts_with("map<")
    }

    /// Whether the field holds a nested message whose schema is named by `ty`.
    #[must_use]
    pub fn is_message(&self) -> bool {
        !self.is_native_type && !self.is_enum && !self.is_map()
    }
}

/// One message as described by `nap.json`.
#[derive(Debug, Deserialize)]
pub struct MessageSchema {
    pub name: String,
    #[serde(default)]
    cmd_id: Option<u16>,
    #[serde(default)]
    pub fields: Vec<FieldSchema>,
}

impl MessageSchema {
    #[must_use]
    pub fn field(&self, number: u32) -> Option<&FieldSchema> {
        self.fields.iter().find(|f| f.number == number)
    }
}

/// Field numbers of one Drive Disc.
#[derive(Debug, Clone, Copy)]
pub struct DiscLayout {
    pub uid: u32,
    pub id: u32,
    pub level: u32,
    pub lock: Option<u32>,
    pub trash: Option<u32>,
    pub main_stat: u32,
    pub sub_stats: u32,
    /// Shared by the main stat and every sub-stat.
    pub stat: DiscStatLayout,
}

/// Field numbers of one Drive Disc stat.
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct DiscStatLayout {
    pub key: u32,
    pub add_value: u32,
}

/// Field numbers of one Agent.
#[derive(Debug, Clone, Copy)]
pub struct AgentLayout {
    pub id: u32,
    pub level: u32,
    pub promotion: u32,
    pub weapon_uid: u32,
    pub mindscape: u32,
    /// Holds the ID of the reached Potential stage, not the level itself.
    pub potential: Option<u32>,
    pub skills: u32,
    pub dressed_equips: u32,
    pub skill: AgentSkillLayout,
    pub dressed_equip: DressedEquipLayout,
}

/// Field numbers of one Agent skill.
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct AgentSkillLayout {
    pub skill_type: u32,
    pub level: u32,
}

/// Field numbers of one Drive Disc equipped on an Agent.
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct DressedEquipLayout {
    pub uid: u32,
}

/// Field numbers of one W-Engine.
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct WengineLayout {
    pub id: u32,
    pub uid: u32,
    pub level: u32,
    pub phase: u32,
    pub modification: u32,
    #[serde(skip)]
    pub lock: Option<u32>,
}

/// One inventory response: its command, status field and repeated item field.
#[derive(Debug, Clone, Copy)]
pub struct InventoryResponse<L> {
    pub cmd: u16,
    /// Nonzero means the server refused the request.
    pub status_field: u32,
    /// The repeated field holding one message per item.
    pub items_field: u32,
    pub layout: L,
}

/// The three inventory responses a capture collects.
#[derive(Debug, Clone, Copy)]
pub struct InventoryResponses {
    pub discs: InventoryResponse<DiscLayout>,
    pub agents: InventoryResponse<AgentLayout>,
    pub wengines: InventoryResponse<WengineLayout>,
}

/// Field numbers for the login response (`PlayerGetTokenScRsp`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoginLayout {
    pub cmd: u16,
    pub status_field: Option<u32>,
    pub uid_field: Option<u32>,
}

/// Field numbers for `PlayerSyncScNotify`, derived structurally from `nap.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerSyncLayout {
    pub cmd: u16,
    pub bag_field: u32,
    pub discs_field: u32,
    pub wengines_field: u32,
    pub removed_discs_field: Option<u32>,
    pub removed_wengines_field: Option<u32>,
    pub agents_container_field: u32,
    pub agents_field: u32,
}

/// A checked protocol pair.
#[derive(Debug)]
pub struct ProtocolPair {
    schemas: Schemas,
    regions: Vec<(String, u64)>,
    login: LoginLayout,
    inventory: InventoryResponses,
    player_sync: Option<PlayerSyncLayout>,
    account_data: AccountDataLayouts,
}

impl ProtocolPair {
    /// Parse `datamine.json` and `nap.json` and check that they agree.
    ///
    /// Rejects the pair unless: message names and command IDs are unique; the
    /// login and inventory commands exist and every message type reachable
    /// from them resolves; every field number the fetcher reads exists, with
    /// nested items being messages; each inventory response has exactly one
    /// `int32` status field; and at least one region seed exists, all hex.
    pub fn parse(datamine: &[u8], nap: &[u8]) -> Result<Self, PairError> {
        let dm: RawDatamine = serde_json::from_slice(datamine)
            .map_err(|err| error(format!("invalid datamine.json: {err}")))?;
        let schemas = Schemas::index(
            serde_json::from_slice(nap).map_err(|err| error(format!("invalid nap.json: {err}")))?,
        )?;

        let regions = dm
            .xor_seeds
            .iter()
            .map(|(region, hex)| {
                u64::from_str_radix(hex, 16)
                    .map(|seed| (region.clone(), seed))
                    .map_err(|_| error(format!("xorSeeds.{region}: invalid seed {hex:?}")))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if regions.is_empty() {
            return Err(error("xorSeeds: no regions"));
        }

        let login_schema =
            schemas.command("cmdPlayerGetTokenScRsp", dm.cmd_player_get_token_sc_rsp)?;
        let inventory = InventoryResponses {
            discs: schemas.response(
                "cmdGetEquipDataScRsp",
                dm.cmd_get_equip_data_sc_rsp,
                "equipData.discs",
                dm.equip_data.discs,
                |disc| dm.disc_layout(&schemas, disc),
            )?,
            agents: schemas.response(
                "cmdGetAvatarDataScRsp",
                dm.cmd_get_avatar_data_sc_rsp,
                "agentData.agents",
                dm.agent_data.agents,
                |agent| dm.agent_layout(&schemas, agent),
            )?,
            wengines: schemas.response(
                "cmdGetWeaponDataScRsp",
                dm.cmd_get_weapon_data_sc_rsp,
                "weaponData.weapons",
                dm.weapon_data.weapons,
                |wengine| dm.wengine_layout(wengine),
            )?,
        };
        let login = derive_login_layout(
            dm.cmd_player_get_token_sc_rsp,
            login_schema,
            &schemas,
            &inventory,
        );
        let player_sync = derive_player_sync_layout(&schemas, &inventory);
        if let Some(sync) = player_sync {
            schemas.command("PlayerSyncScNotify", sync.cmd)?;
        }
        let account_data = AccountDataLayouts::derive(&schemas, &inventory, player_sync);

        Ok(Self {
            schemas,
            regions,
            login,
            inventory,
            player_sync,
            account_data,
        })
    }

    #[must_use]
    pub fn schema_by_cmd(&self, cmd: u16) -> Option<&MessageSchema> {
        self.schemas.by_cmd(cmd)
    }

    #[must_use]
    pub fn schema_by_name(&self, name: &str) -> Option<&MessageSchema> {
        self.schemas.by_name(name)
    }

    /// The command of the login response carrying the server's key.
    #[must_use]
    pub fn login_command(&self) -> u16 {
        self.login.cmd
    }

    /// Structural layout of the login response.
    #[must_use]
    pub fn login(&self) -> LoginLayout {
        self.login
    }

    /// Each region with the seed of its pre-login XOR pad, in display order.
    pub fn regions(&self) -> impl Iterator<Item = (&str, u64)> {
        self.regions
            .iter()
            .map(|(region, seed)| (region.as_str(), *seed))
    }

    #[must_use]
    pub fn inventory(&self) -> &InventoryResponses {
        &self.inventory
    }

    /// Structural layout of `PlayerSyncScNotify`, when uniquely identifiable.
    #[must_use]
    pub fn player_sync(&self) -> Option<PlayerSyncLayout> {
        self.player_sync
    }

    /// Layouts of the account data other than gear, each part when identifiable.
    #[must_use]
    pub fn account_data(&self) -> &AccountDataLayouts {
        &self.account_data
    }
}

/// `nap.json` indexed by name and command.
#[derive(Debug)]
struct Schemas {
    list: Vec<MessageSchema>,
    by_name: HashMap<String, usize>,
    by_cmd: HashMap<u16, usize>,
}

impl Schemas {
    fn index(list: Vec<MessageSchema>) -> Result<Self, PairError> {
        let mut by_name = HashMap::with_capacity(list.len());
        let mut by_cmd = HashMap::new();
        for (i, schema) in list.iter().enumerate() {
            if by_name.insert(schema.name.clone(), i).is_some() {
                return Err(error(format!(
                    "nap.json: duplicate message {}",
                    schema.name
                )));
            }
            if let Some(cmd) = schema.cmd_id
                && by_cmd.insert(cmd, i).is_some()
            {
                return Err(error(format!("nap.json: duplicate command {cmd}")));
            }
        }
        Ok(Self {
            list,
            by_name,
            by_cmd,
        })
    }

    fn by_cmd(&self, cmd: u16) -> Option<&MessageSchema> {
        self.by_cmd.get(&cmd).map(|&i| &self.list[i])
    }

    fn by_name(&self, name: &str) -> Option<&MessageSchema> {
        self.by_name.get(name).map(|&i| &self.list[i])
    }

    /// The schema of datamine command `label`, with every reachable type resolved.
    fn command(&self, label: &str, cmd: u16) -> Result<&MessageSchema, PairError> {
        let root = self
            .by_cmd(cmd)
            .ok_or_else(|| error(format!("{label} ({cmd}) absent from nap.json")))?;
        let mut seen = HashSet::new();
        let mut pending = vec![root];
        while let Some(schema) = pending.pop() {
            if !seen.insert(schema.name.as_str()) {
                continue;
            }
            for field in schema.fields.iter().filter(|f| f.is_message()) {
                pending.push(self.by_name(&field.ty).ok_or_else(|| {
                    error(format!(
                        "{}.{}: type {} absent from nap.json",
                        schema.name, field.number, field.ty
                    ))
                })?);
            }
        }
        Ok(root)
    }

    /// The schema of message field `number` in `parent`, named `label` in the datamine.
    fn nested(
        &self,
        parent: &MessageSchema,
        label: &str,
        number: u32,
    ) -> Result<&MessageSchema, PairError> {
        let field = require(parent, label, number)?;
        if !field.is_message() {
            return Err(error(format!(
                "{label} (field {number}) in {} is not a message",
                parent.name
            )));
        }
        self.by_name(&field.ty)
            .ok_or_else(|| error(format!("{label}: type {} absent from nap.json", field.ty)))
    }

    fn response<L>(
        &self,
        label: &str,
        cmd: u16,
        items_label: &str,
        items_field: u32,
        layout: impl FnOnce(&MessageSchema) -> Result<L, PairError>,
    ) -> Result<InventoryResponse<L>, PairError> {
        let schema = self.command(label, cmd)?;
        let status_field = status_field(schema).ok_or_else(|| {
            error(format!(
                "{label} ({}): expected exactly one int32 status field",
                schema.name
            ))
        })?;
        let item = self.nested(schema, items_label, items_field)?;
        Ok(InventoryResponse {
            cmd,
            status_field,
            items_field,
            layout: layout(item)?,
        })
    }
}

fn unique_one<T>(mut iter: impl Iterator<Item = T>) -> Option<T> {
    match (iter.next(), iter.next()) {
        (Some(value), None) => Some(value),
        _ => None,
    }
}

/// The field carrying a response's status code: its only `int32`.
///
/// The upstream datamine does not name this field, so the rule lives here.
fn status_field(schema: &MessageSchema) -> Option<u32> {
    unique_one(
        schema
            .fields
            .iter()
            .filter(|f| f.ty == "int32" && !f.repeated)
            .map(|f| f.number),
    )
}

fn item_schema(schemas: &Schemas, cmd: u16, items_field: u32) -> Option<&MessageSchema> {
    let rsp = schemas.by_cmd(cmd)?;
    let field = rsp.field(items_field)?;
    schemas.by_name(&field.ty)
}

fn derive_login_layout(
    cmd: u16,
    login_schema: &MessageSchema,
    schemas: &Schemas,
    inventory: &InventoryResponses,
) -> LoginLayout {
    let disc_uid_name = item_schema(schemas, inventory.discs.cmd, inventory.discs.items_field)
        .and_then(|s| s.field(inventory.discs.layout.uid))
        .map(|f| f.name.as_str())
        .filter(|name| !name.is_empty());
    let wengine_uid_name = item_schema(
        schemas,
        inventory.wengines.cmd,
        inventory.wengines.items_field,
    )
    .and_then(|s| s.field(inventory.wengines.layout.uid))
    .map(|f| f.name.as_str())
    .filter(|name| !name.is_empty());
    let uid_field = match (disc_uid_name, wengine_uid_name) {
        (Some(d), Some(w)) if d == w => unique_one(
            login_schema
                .fields
                .iter()
                .filter(|f| !f.repeated && f.ty == "uint32" && f.name == d)
                .map(|f| f.number),
        ),
        _ => None,
    };
    LoginLayout {
        cmd,
        status_field: status_field(login_schema),
        uid_field,
    }
}

// On 3.4, dismantling a disc and refining a W-Engine each reported exactly the
// UID missing at the next login. Other lists have the same wire type, so verify
// each signature independently and disable unknown mappings on schema changes.
fn verified_removal_field(
    cmd: u16,
    bag_field: u32,
    bag: &MessageSchema,
    number: u32,
    name: &str,
) -> Option<u32> {
    let field = bag.field(number)?;
    (cmd == 3283
        && bag_field == 2
        && bag.name == "MCNHNCBOFMK"
        && field.name == name
        && field.ty == "uint32"
        && field.repeated
        && field.is_native_type
        && !field.is_enum
        && field.xor_value == Some(0))
    .then_some(field.number)
}

// Game 3.4 sends the same gear messages on login and on flag changes.
// Only a known flag can use the protobuf default of false when omitted.
fn verified_flag(item: &MessageSchema, schema: &str, number: u32, name: &str) -> Option<u32> {
    let field = item.field(number)?;
    (field.xor_value == Some(0)).then_some(())?;
    verified_scalar(item, schema, number, name, "bool")
}

fn verified_scalar(
    item: &MessageSchema,
    schema: &str,
    number: u32,
    name: &str,
    ty: &str,
) -> Option<u32> {
    let field = item.field(number)?;
    (item.name == schema
        && field.name == name
        && field.ty == ty
        && !field.repeated
        && field.is_native_type
        && !field.is_enum)
        .then_some(number)
}

fn derive_player_sync_layout(
    schemas: &Schemas,
    inventory: &InventoryResponses,
) -> Option<PlayerSyncLayout> {
    let disc_ty = item_schema(schemas, inventory.discs.cmd, inventory.discs.items_field)?
        .name
        .as_str();
    let wengine_ty = item_schema(
        schemas,
        inventory.wengines.cmd,
        inventory.wengines.items_field,
    )?
    .name
    .as_str();
    let agent_ty = item_schema(schemas, inventory.agents.cmd, inventory.agents.items_field)?
        .name
        .as_str();

    let candidates = schemas.list.iter().filter_map(|schema| {
        let cmd = schema.cmd_id?;
        if schema.fields.iter().any(|f| f.ty == "int32" && !f.repeated) {
            return None;
        }
        let (bag_field, discs_field, wengines_field, bag) = unique_one(
            schema
                .fields
                .iter()
                .filter(|f| !f.repeated && f.is_message())
                .filter_map(|f| {
                    let sub = schemas.by_name(&f.ty)?;
                    if sub.fields.iter().any(|sf| sf.ty == agent_ty) {
                        return None;
                    }
                    let discs_field = unique_one(
                        sub.fields
                            .iter()
                            .filter(|sf| sf.repeated && sf.ty == disc_ty)
                            .map(|sf| sf.number),
                    )?;
                    let wengines_field = unique_one(
                        sub.fields
                            .iter()
                            .filter(|sf| sf.repeated && sf.ty == wengine_ty)
                            .map(|sf| sf.number),
                    )?;
                    Some((f.number, discs_field, wengines_field, sub))
                }),
        )?;
        let agents_container = unique_one(
            schema
                .fields
                .iter()
                .filter(|f| !f.repeated && f.is_message())
                .filter_map(|f| {
                    let sub = schemas.by_name(&f.ty)?;
                    if sub
                        .fields
                        .iter()
                        .any(|sf| sf.ty == disc_ty || sf.ty == wengine_ty)
                    {
                        return None;
                    }
                    let agents_field = unique_one(
                        sub.fields
                            .iter()
                            .filter(|sf| sf.repeated && sf.ty == agent_ty)
                            .map(|sf| sf.number),
                    )?;
                    Some((f.number, agents_field))
                }),
        )?;
        Some(PlayerSyncLayout {
            cmd,
            bag_field,
            discs_field,
            wengines_field,
            removed_discs_field: verified_removal_field(cmd, bag_field, bag, 8, "NDNFNDCELJO"),
            removed_wengines_field: verified_removal_field(cmd, bag_field, bag, 14, "AAJFGOLCHOD"),
            agents_container_field: agents_container.0,
            agents_field: agents_container.1,
        })
    });

    unique_one(candidates)
}

fn require<'a>(
    schema: &'a MessageSchema,
    label: &str,
    number: u32,
) -> Result<&'a FieldSchema, PairError> {
    schema.field(number).ok_or_else(|| {
        error(format!(
            "{label} (field {number}) absent from {}",
            schema.name
        ))
    })
}

fn require_all(schema: &MessageSchema, fields: &[(&str, u32)]) -> Result<(), PairError> {
    fields
        .iter()
        .try_for_each(|&(label, number)| require(schema, label, number).map(drop))
}

// ---------------------------------------------------------------------------
// datamine.json as published upstream
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDatamine {
    xor_seeds: BTreeMap<String, String>,
    cmd_player_get_token_sc_rsp: u16,
    cmd_get_equip_data_sc_rsp: u16,
    cmd_get_weapon_data_sc_rsp: u16,
    cmd_get_avatar_data_sc_rsp: u16,
    agent_data: RawAgentData,
    agent_info: RawAgentInfo,
    agent_skill: AgentSkillLayout,
    agent_equip: DressedEquipLayout,
    equip_data: RawEquipData,
    disc_info: RawDiscInfo,
    disc_stat: DiscStatLayout,
    weapon_data: RawWeaponData,
    weapon_info: WengineLayout,
}

#[derive(Deserialize)]
struct RawAgentData {
    agents: u32,
}

#[derive(Deserialize)]
struct RawEquipData {
    discs: u32,
}

#[derive(Deserialize)]
struct RawWeaponData {
    weapons: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDiscInfo {
    uid: u32,
    id: u32,
    level: u32,
    main_stat: u32,
    sub_stats: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawAgentInfo {
    id: u32,
    level: u32,
    promotion: u32,
    weapon_uid: u32,
    mindscape: u32,
    skills: u32,
    #[serde(rename = "dressed_equips", alias = "dressedEquips")]
    dressed_equips: u32,
}

impl RawDatamine {
    fn disc_layout(
        &self,
        schemas: &Schemas,
        disc: &MessageSchema,
    ) -> Result<DiscLayout, PairError> {
        let d = &self.disc_info;
        require_all(
            disc,
            &[
                ("discInfo.uid", d.uid),
                ("discInfo.id", d.id),
                ("discInfo.level", d.level),
            ],
        )?;
        for (label, number) in [
            ("discInfo.mainStat", d.main_stat),
            ("discInfo.subStats", d.sub_stats),
        ] {
            require_all(
                schemas.nested(disc, label, number)?,
                &[
                    ("discStat.key", self.disc_stat.key),
                    ("discStat.add_value", self.disc_stat.add_value),
                ],
            )?;
        }
        Ok(DiscLayout {
            uid: d.uid,
            id: d.id,
            level: d.level,
            lock: verified_flag(disc, "LKNNIENMKPN", 5, "HHJBKLFJHMH"),
            trash: verified_flag(disc, "LKNNIENMKPN", 12, "BBGHIHAIFIG"),
            main_stat: d.main_stat,
            sub_stats: d.sub_stats,
            stat: self.disc_stat,
        })
    }

    fn agent_layout(
        &self,
        schemas: &Schemas,
        agent: &MessageSchema,
    ) -> Result<AgentLayout, PairError> {
        let a = &self.agent_info;
        require_all(
            agent,
            &[
                ("agentInfo.id", a.id),
                ("agentInfo.level", a.level),
                ("agentInfo.promotion", a.promotion),
                ("agentInfo.weaponUid", a.weapon_uid),
                ("agentInfo.mindscape", a.mindscape),
            ],
        )?;
        require_all(
            schemas.nested(agent, "agentInfo.skills", a.skills)?,
            &[
                ("agentSkill.skill_type", self.agent_skill.skill_type),
                ("agentSkill.level", self.agent_skill.level),
            ],
        )?;
        require_all(
            schemas.nested(agent, "agentInfo.dressed_equips", a.dressed_equips)?,
            &[("agentEquip.uid", self.agent_equip.uid)],
        )?;
        Ok(AgentLayout {
            id: a.id,
            level: a.level,
            promotion: a.promotion,
            weapon_uid: a.weapon_uid,
            mindscape: a.mindscape,
            potential: verified_scalar(agent, "ONKABMHKBPD", 370, "LHLHEENIAHL", "uint32"),
            skills: a.skills,
            dressed_equips: a.dressed_equips,
            skill: self.agent_skill,
            dressed_equip: self.agent_equip,
        })
    }

    fn wengine_layout(&self, wengine: &MessageSchema) -> Result<WengineLayout, PairError> {
        let w = &self.weapon_info;
        require_all(
            wengine,
            &[
                ("weaponInfo.id", w.id),
                ("weaponInfo.uid", w.uid),
                ("weaponInfo.level", w.level),
                ("weaponInfo.phase", w.phase),
                ("weaponInfo.modification", w.modification),
            ],
        )?;
        Ok(WengineLayout {
            lock: verified_flag(wengine, "IMFOJFPGCGM", 7, "HHJBKLFJHMH"),
            ..self.weapon_info
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn datamine() -> Value {
        json!({
            "xorSeeds": { "Europe": "9543521FC9C8CAED", "Asia": "1A7E69FE2F49590A" },
            "cmdPlayerGetTokenScRsp": 1,
            "cmdGetEquipDataScRsp": 2,
            "cmdGetWeaponDataScRsp": 3,
            "cmdGetAvatarDataScRsp": 4,
            "agentData": { "agents": 2 },
            "agentInfo": {
                "id": 1, "level": 2, "promotion": 3, "weaponUid": 4,
                "mindscape": 5, "skills": 6, "dressed_equips": 7
            },
            "agentSkill": { "skill_type": 1, "level": 2 },
            "agentEquip": { "uid": 1, "slot": 9 },
            "equipData": { "discs": 2 },
            "discInfo": { "uid": 1, "id": 2, "level": 3, "mainStat": 4, "subStats": 5 },
            "discStat": { "key": 1, "base_value": 9, "add_value": 2 },
            "weaponData": { "weapons": 2 },
            "weaponInfo": { "id": 1, "uid": 2, "level": 3, "phase": 4, "modification": 5 }
        })
    }

    fn scalar(number: u32, ty: &str) -> Value {
        json!({ "number": number, "type": ty, "is_native_type": true, "is_enum": false, "xor_value": 7 })
    }

    fn message(number: u32, ty: &str) -> Value {
        json!({ "number": number, "type": ty, "is_native_type": false, "is_enum": false })
    }

    fn uints(numbers: impl IntoIterator<Item = u32>) -> Vec<Value> {
        numbers.into_iter().map(|n| scalar(n, "uint32")).collect()
    }

    fn response(cmd: u16, name: &str, item: &str) -> Value {
        json!({ "name": name, "cmd_id": cmd, "fields": [scalar(1, "int32"), message(2, item)] })
    }

    fn nap() -> Value {
        let mut disc = uints(1..=3);
        disc.extend([message(4, "Stat"), message(5, "Stat")]);
        let mut agent = uints(1..=5);
        agent.extend([message(6, "Skill"), message(7, "Equip")]);
        json!([
            { "name": "Login", "cmd_id": 1, "fields": [scalar(1, "string")] },
            response(2, "DiscRsp", "Disc"),
            { "name": "Disc", "fields": disc },
            { "name": "Stat", "fields": uints(1..=2) },
            response(3, "WengineRsp", "Wengine"),
            { "name": "Wengine", "fields": uints(1..=5) },
            response(4, "AgentRsp", "Agent"),
            { "name": "Agent", "fields": agent },
            { "name": "Skill", "fields": uints(1..=2) },
            { "name": "Equip", "fields": uints([1]) },
            { "name": "Unrelated", "cmd_id": 99, "fields": [message(1, "Missing")] }
        ])
    }

    fn parse(dm: &Value, nap: &Value) -> Result<ProtocolPair, PairError> {
        ProtocolPair::parse(dm.to_string().as_bytes(), nap.to_string().as_bytes())
    }

    fn rejection(dm: &Value, nap: &Value) -> String {
        parse(dm, nap)
            .expect_err("pair should be rejected")
            .to_string()
    }

    fn schema<'a>(nap: &'a mut Value, name: &str) -> &'a mut Value {
        nap.as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|m| m["name"] == name)
            .unwrap()
    }

    fn fields<'a>(nap: &'a mut Value, name: &str) -> &'a mut Vec<Value> {
        schema(nap, name)["fields"].as_array_mut().unwrap()
    }

    #[test]
    fn accepts_consistent_pair() {
        let pair = parse(&datamine(), &nap()).unwrap();
        assert_eq!(pair.login_command(), 1);
        assert_eq!(
            pair.regions().collect::<Vec<_>>(),
            [
                ("Asia", 0x1A7E_69FE_2F49_590A),
                ("Europe", 0x9543_521F_C9C8_CAED)
            ]
        );
        let inventory = pair.inventory();
        assert_eq!(inventory.discs.layout.lock, None);
        assert_eq!(inventory.discs.layout.trash, None);
        assert_eq!(inventory.wengines.layout.lock, None);
        assert_eq!(inventory.agents.layout.potential, None);
        assert_eq!(inventory.discs.cmd, 2);
        assert_eq!(inventory.discs.status_field, 1);
        assert_eq!(inventory.discs.items_field, 2);
        assert_eq!(inventory.discs.layout.stat.add_value, 2);
        assert_eq!(inventory.agents.cmd, 4);
        assert_eq!(inventory.agents.layout.dressed_equip.uid, 1);
        assert_eq!(inventory.wengines.cmd, 3);
        assert_eq!(inventory.wengines.layout.modification, 5);
        assert_eq!(pair.schema_by_cmd(2).unwrap().name, "DiscRsp");
        assert_eq!(pair.schema_by_name("Stat").unwrap().fields.len(), 2);
    }

    #[test]
    fn accepts_camel_case_dressed_equips() {
        let mut dm = datamine();
        let agent = dm["agentInfo"].as_object_mut().unwrap();
        let number = agent.remove("dressed_equips").unwrap();
        agent.insert("dressedEquips".to_owned(), number);
        assert_eq!(
            parse(&dm, &nap())
                .unwrap()
                .inventory()
                .agents
                .layout
                .dressed_equips,
            7
        );
    }

    #[test]
    fn rejects_missing_command() {
        let mut dm = datamine();
        dm["cmdGetWeaponDataScRsp"] = json!(50);
        assert!(rejection(&dm, &nap()).contains("cmdGetWeaponDataScRsp (50) absent"));
    }

    #[test]
    fn rejects_missing_layout_field() {
        let mut dm = datamine();
        dm["weaponInfo"]["phase"] = json!(40);
        assert!(rejection(&dm, &nap()).contains("weaponInfo.phase (field 40) absent from Wengine"));
    }

    #[test]
    fn rejects_missing_sub_layout_field() {
        let mut dm = datamine();
        dm["discStat"]["add_value"] = json!(40);
        assert!(rejection(&dm, &nap()).contains("discStat.add_value (field 40) absent from Stat"));

        let mut nap = nap();
        fields(&mut nap, "Equip").clear();
        assert!(
            rejection(&datamine(), &nap).contains("agentEquip.uid (field 1) absent from Equip")
        );
    }

    #[test]
    fn rejects_scalar_where_items_expected() {
        let mut nap = nap();
        fields(&mut nap, "Agent")[5] = scalar(6, "uint32");
        assert!(
            rejection(&datamine(), &nap)
                .contains("agentInfo.skills (field 6) in Agent is not a message")
        );
    }

    #[test]
    fn rejects_response_without_exactly_one_status_field() {
        let mut nap = nap();
        fields(&mut nap, "DiscRsp").push(scalar(3, "int32"));
        assert!(
            rejection(&datamine(), &nap)
                .contains("cmdGetEquipDataScRsp (DiscRsp): expected exactly one int32")
        );

        let mut nap = self::nap();
        fields(&mut nap, "AgentRsp").remove(0);
        assert!(
            rejection(&datamine(), &nap)
                .contains("cmdGetAvatarDataScRsp (AgentRsp): expected exactly one int32")
        );
    }

    #[test]
    fn rejects_unresolvable_nested_type() {
        let mut nap = nap();
        fields(&mut nap, "Skill").push(message(3, "Gone"));
        assert!(rejection(&datamine(), &nap).contains("Skill.3: type Gone absent"));

        let mut nap = self::nap();
        fields(&mut nap, "Login").push(message(2, "Gone"));
        assert!(rejection(&datamine(), &nap).contains("Login.2: type Gone absent"));
    }

    #[test]
    fn rejects_duplicate_names_and_commands() {
        let mut nap = nap();
        let copy = schema(&mut nap, "Stat").clone();
        nap.as_array_mut().unwrap().push(copy);
        assert!(rejection(&datamine(), &nap).contains("duplicate message Stat"));

        let mut nap = self::nap();
        schema(&mut nap, "Stat")["cmd_id"] = json!(2);
        assert!(rejection(&datamine(), &nap).contains("duplicate command 2"));
    }

    #[test]
    fn rejects_bad_or_missing_seeds() {
        let mut dm = datamine();
        dm["xorSeeds"]["Europe"] = json!("not hex");
        assert!(rejection(&dm, &nap()).contains("xorSeeds.Europe: invalid seed"));

        let mut dm = datamine();
        dm["xorSeeds"] = json!({});
        assert!(rejection(&dm, &nap()).contains("xorSeeds: no regions"));
    }

    #[test]
    fn rejects_malformed_json() {
        let mut dm = datamine();
        dm.as_object_mut().unwrap().remove("discStat");
        assert!(rejection(&dm, &nap()).starts_with("invalid datamine.json"));
        assert!(rejection(&datamine(), &json!({})).starts_with("invalid nap.json"));
    }

    #[test]
    fn field_schema_excludes_maps_from_messages_and_parses_name_and_repeated() {
        let mut nap = nap();
        fields(&mut nap, "DiscRsp").push(json!({
            "number": 99,
            "name": "MAP_FIELD",
            "type": "map<uint32, MissingMapValue>",
            "repeated": false,
            "is_native_type": false,
            "is_enum": false,
            "xor_value": 0
        }));
        fields(&mut nap, "DiscRsp").push(json!({
            "number": 100,
            "name": "REP_UINT",
            "type": "uint32",
            "repeated": true,
            "is_native_type": true,
            "is_enum": false
        }));
        let pair = parse(&datamine(), &nap).unwrap();
        let schema = pair.schema_by_cmd(2).unwrap();
        let map_field = schema.field(99).unwrap();
        assert_eq!(map_field.name, "MAP_FIELD");
        assert!(!map_field.repeated);
        assert!(map_field.is_map());
        assert!(!map_field.is_message());

        let rep_field = schema.field(100).unwrap();
        assert_eq!(rep_field.name, "REP_UINT");
        assert!(rep_field.repeated);
        assert!(!rep_field.is_map());
    }

    #[test]
    fn derives_login_and_player_sync_layouts_structurally() {
        let mut nap = nap();
        fields(&mut nap, "Disc")[0]["name"] = json!("UID_NAME");
        fields(&mut nap, "Wengine")[1]["name"] = json!("UID_NAME");
        fields(&mut nap, "Login").push(scalar(9, "int32"));
        fields(&mut nap, "Login").push(json!({
            "number": 5,
            "name": "UID_NAME",
            "type": "uint32",
            "repeated": false,
            "is_native_type": true,
            "is_enum": false,
            "xor_value": 515
        }));
        let arr = nap.as_array_mut().unwrap();
        arr.push(json!({
            "name": "BagSync",
            "fields": [
                { "number": 8, "name": "unrelated_ids", "type": "uint32", "repeated": true, "is_native_type": true, "xor_value": 0 },
                { "number": 14, "name": "other_ids", "type": "uint32", "repeated": true, "is_native_type": true, "xor_value": 0 },
                { "number": 10, "name": "discs", "type": "Disc", "repeated": true, "is_native_type": false, "is_enum": false },
                { "number": 4, "name": "wengines", "type": "Wengine", "repeated": true, "is_native_type": false, "is_enum": false },
                { "number": 2, "name": "bag_map", "type": "map<uint32, UnknownEntry>", "repeated": false, "is_native_type": false, "is_enum": false }
            ]
        }));
        arr.push(json!({
            "name": "AgentSync",
            "fields": [
                { "number": 11, "name": "agents", "type": "Agent", "repeated": true, "is_native_type": false, "is_enum": false }
            ]
        }));
        arr.push(json!({
            "name": "PlayerSyncNotify",
            "cmd_id": 777,
            "fields": [
                message(2, "BagSync"),
                message(10, "AgentSync")
            ]
        }));

        let pair = parse(&datamine(), &nap).unwrap();
        assert_eq!(
            pair.login(),
            LoginLayout {
                cmd: 1,
                status_field: Some(9),
                uid_field: Some(5),
            }
        );
        assert_eq!(
            pair.player_sync(),
            Some(PlayerSyncLayout {
                cmd: 777,
                bag_field: 2,
                discs_field: 10,
                wengines_field: 4,
                removed_discs_field: None,
                removed_wengines_field: None,
                agents_container_field: 10,
                agents_field: 11,
            })
        );

        // An ambiguous second notify returns None rather than guessing.
        nap.as_array_mut().unwrap().push(json!({
            "name": "PlayerSyncNotifyDuplicate",
            "cmd_id": 778,
            "fields": [
                message(2, "BagSync"),
                message(10, "AgentSync")
            ]
        }));
        assert_eq!(parse(&datamine(), &nap).unwrap().player_sync(), None);
    }

    #[test]
    fn repurposed_wengine_removal_field_leaves_disc_removals_intact() {
        let mut pair = ProtocolPair::parse(
            include_bytes!("../../../assets/datamine.json"),
            include_bytes!("../../../assets/nap.json"),
        )
        .unwrap();
        let bag = pair.schemas.by_name["MCNHNCBOFMK"];
        let field = pair.schemas.list[bag]
            .fields
            .iter_mut()
            .find(|f| f.number == 14)
            .unwrap();
        field.name = "unrelated_ids".into();

        let sync = derive_player_sync_layout(&pair.schemas, pair.inventory()).unwrap();
        assert_eq!(sync.removed_wengines_field, None);
        assert_eq!(sync.removed_discs_field, Some(8));
    }

    /// The bundled pair after `change` edits its message list.
    fn bundled(change: impl FnOnce(&mut Value)) -> ProtocolPair {
        let mut nap: Value =
            serde_json::from_slice(include_bytes!("../../../assets/nap.json")).unwrap();
        change(&mut nap);
        ProtocolPair::parse(
            include_bytes!("../../../assets/datamine.json"),
            &serde_json::to_vec(&nap).unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn bundled_pair_resolves_every_part_of_the_account_data() {
        let pair = bundled(|_| {});
        let data = pair.account_data();
        let items = data.items.as_ref().unwrap();
        assert_eq!((items.cmd, items.items_field), (7812, 5));
        assert_eq!((items.sync_items_field, items.id, items.count), (15, 10, 9));
        let recovery = items.recovery.as_ref().unwrap();
        assert_eq!((recovery.field, recovery.recovered_at), (2, 14));
        let bangboo = data.bangboo.unwrap();
        assert_eq!((bangboo.cmd, bangboo.items_field), (9758, 3));
        assert_eq!(bangboo.sync, Some((15, 8)));
        assert_eq!((bangboo.id, bangboo.level, bangboo.rank), (11, 12, 8));
        let channels = data.channels.as_ref().unwrap();
        let commands: Vec<_> = channels.responses.iter().map(|r| r.cmd).collect();
        assert_eq!(commands, [6836, 8017]);
        assert_eq!(data.level.unwrap().cmd, 8907);
        assert_eq!(data.agent_obtained_at, Some(6));
        let web_key = data.web_key.unwrap();
        assert_eq!((web_key.cmd, web_key.status_field), (7332, 14));
        assert_eq!((web_key.app, web_key.key), (1, 12));
    }

    #[test]
    fn a_schema_change_hides_only_the_account_data_it_touches() {
        let whole = bundled(|_| {});
        let whole = whole.account_data();

        // A renamed counter can no longer be told apart from its neighbours.
        let pair = bundled(|nap| {
            let counter = fields(nap, "OEOGEMCJFMC")
                .iter_mut()
                .find(|f| f["number"] == 715)
                .unwrap();
            counter["name"] = json!("RENAMED");
        });
        assert_eq!(pair.account_data().channels, None);
        assert_eq!(pair.account_data().items, whole.items);
        assert_eq!(pair.account_data().bangboo, whole.bangboo);

        // Items are found by shape alone, so new names don't matter to them.
        let pair = bundled(|nap| {
            for field in fields(nap, "CPKNCLHLNHJ") {
                field["name"] = json!(format!("NEW{}", field["number"]));
            }
        });
        assert_eq!(pair.account_data().items, whole.items);

        // Without the request there is no telling the key from the page name.
        let pair = bundled(|nap| fields(nap, "EDACIBBOPBI")[3]["name"] = json!("RENAMED"));
        assert_eq!(pair.account_data().web_key, None);
        assert_eq!(pair.account_data().channels, whole.channels);
    }

    #[test]
    fn bundled_protocol_pair_resolves_login_and_player_sync() {
        let pair = ProtocolPair::parse(
            include_bytes!("../../../assets/datamine.json"),
            include_bytes!("../../../assets/nap.json"),
        )
        .unwrap();
        assert_eq!(
            pair.login(),
            LoginLayout {
                cmd: 1290,
                status_field: Some(9),
                uid_field: Some(5),
            }
        );
        assert_eq!(
            pair.schema_by_cmd(1290)
                .unwrap()
                .field(5)
                .unwrap()
                .xor_value,
            Some(515)
        );
        assert_eq!(
            pair.player_sync(),
            Some(PlayerSyncLayout {
                cmd: 3283,
                bag_field: 2,
                discs_field: 10,
                wengines_field: 4,
                removed_discs_field: Some(8),
                removed_wengines_field: Some(14),
                agents_container_field: 10,
                agents_field: 11,
            })
        );
    }
}
