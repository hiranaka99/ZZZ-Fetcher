//! Where the game keeps account data other than gear: items, Bangboo, signal
//! channels and the Inter-Knot level.
//!
//! Every part is optional and found on its own, so a schema change can hide one
//! part without affecting the others or the gear. Items and Bangboo are found by
//! their shape and by the field names they share with Agents, which survives the
//! renaming in each game patch. Signal channels and the level have no such
//! anchor: they are pinned to the 3.4 names and disabled when those change.

use super::{
    InventoryResponses, MessageSchema, PlayerSyncLayout, Schemas, item_schema, status_field,
    unique_one,
};

/// The parts of the account data this protocol pair can read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountDataLayouts {
    pub items: Option<ItemsLayout>,
    pub bangboo: Option<BangbooLayout>,
    pub channels: Option<ChannelsLayout>,
    pub level: Option<PlayerLevelLayout>,
    /// The `int64` field of an Agent holding when the player obtained it.
    pub agent_obtained_at: Option<u32>,
    pub web_key: Option<WebKeyLayout>,
}

/// The response carrying a temporary access key for one of the game's web pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WebKeyLayout {
    pub cmd: u16,
    pub status_field: u32,
    /// Which web page the key opens.
    pub app: u32,
    pub key: u32,
}

/// The full item list and its incremental updates in the player sync's bag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemsLayout {
    pub cmd: u16,
    pub status_field: u32,
    pub items_field: u32,
    pub sync_items_field: u32,
    pub id: u32,
    pub count: u32,
    pub recovery: Option<RecoveryLayout>,
}

/// A `map<item ID, message>` of items that refill over time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryLayout {
    pub field: u32,
    pub sync_field: u32,
    /// The message type of the map's values.
    pub value_type: String,
    /// When the last unit was added, in Unix seconds.
    pub recovered_at: u32,
}

/// The full Bangboo list and its incremental updates in the player sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BangbooLayout {
    pub cmd: u16,
    pub status_field: u32,
    pub items_field: u32,
    /// The sync's container field and the repeated field inside it.
    pub sync: Option<(u32, u32)>,
    pub id: u32,
    pub level: u32,
    pub promotion: u32,
    pub rank: u32,
    pub obtained_at: u32,
    pub skills: u32,
    pub skill_type: u32,
    pub skill_level: u32,
}

/// Every response that carries the signal channels, and one channel's fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelsLayout {
    pub responses: Vec<ChannelsResponse>,
    pub list_container: u32,
    pub channels_field: u32,
    pub id: u32,
    pub kind: u32,
    pub schedule_id: u32,
    pub starts_at: u32,
    pub ends_at: u32,
    pub cost: u32,
    pub cost_item: u32,
    pub cost_count: u32,
    pub featured_s: u32,
    pub featured_a: u32,
    pub pulls_until_s: u32,
    pub pulls_until_a: u32,
    pub selected_bangboo: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelsResponse {
    pub cmd: u16,
    pub status_field: u32,
    pub data_field: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerLevelLayout {
    pub cmd: u16,
    pub status_field: u32,
    pub player_field: u32,
    /// The sync field holding the same player message.
    pub sync_field: Option<u32>,
    pub level: u32,
}

impl AccountDataLayouts {
    pub(super) fn derive(
        schemas: &Schemas,
        inventory: &InventoryResponses,
        sync: Option<PlayerSyncLayout>,
    ) -> Self {
        let sync_schema = sync.and_then(|sync| schemas.by_cmd(sync.cmd));
        let agent = item_schema(schemas, inventory.agents.cmd, inventory.agents.items_field);
        Self {
            items: sync
                .and_then(|sync| sync_schema?.field(sync.bag_field))
                .and_then(|bag| schemas.by_name(&bag.ty))
                .and_then(|bag| items(schemas, bag)),
            bangboo: agent.and_then(|agent| bangboo(schemas, inventory, agent, sync_schema)),
            channels: channels(schemas),
            level: player_level(schemas, sync_schema),
            agent_obtained_at: agent.and_then(|agent| sole_field(agent, "int64")),
            web_key: web_key(schemas),
        }
    }
}

/// The number of the only non-repeated field of type `ty`.
fn sole_field(schema: &MessageSchema, ty: &str) -> Option<u32> {
    unique_one(
        schema
            .fields
            .iter()
            .filter(|f| f.ty == ty && !f.repeated)
            .map(|f| f.number),
    )
}

/// The number of the only repeated field of type `ty`.
fn sole_list(schema: &MessageSchema, ty: &str) -> Option<u32> {
    unique_one(
        schema
            .fields
            .iter()
            .filter(|f| f.ty == ty && f.repeated)
            .map(|f| f.number),
    )
}

/// The number of the non-repeated field of type `ty` named `name`.
fn named(schema: &MessageSchema, name: &str, ty: &str) -> Option<u32> {
    unique_one(
        schema
            .fields
            .iter()
            .filter(|f| !name.is_empty() && f.name == name && f.ty == ty && !f.repeated)
            .map(|f| f.number),
    )
}

/// An item is the bag's only `{ uint32 id, int32 count }`. The full list is the
/// only response repeating that same type.
fn items(schemas: &Schemas, bag: &MessageSchema) -> Option<ItemsLayout> {
    let (sync_items_field, item) = unique_one(bag.fields.iter().filter_map(|f| {
        let item = schemas.by_name(&f.ty).filter(|_| f.repeated)?;
        (item.fields.len() == 2
            && sole_field(item, "uint32").is_some()
            && sole_field(item, "int32").is_some())
        .then_some((f.number, item))
    }))?;
    let (cmd, status_field, items_field, response) =
        unique_one(schemas.list.iter().filter_map(|schema| {
            Some((
                schema.cmd_id?,
                status_field(schema)?,
                sole_list(schema, &item.name)?,
                schema,
            ))
        }))?;
    Some(ItemsLayout {
        cmd,
        status_field,
        items_field,
        sync_items_field,
        id: sole_field(item, "uint32")?,
        count: sole_field(item, "int32")?,
        recovery: recovery(schemas, response, bag),
    })
}

fn recovery(
    schemas: &Schemas,
    response: &MessageSchema,
    bag: &MessageSchema,
) -> Option<RecoveryLayout> {
    let (field, ty, value) = unique_one(response.fields.iter().filter_map(|f| {
        let value_type = f.ty.strip_prefix("map<uint32,")?.strip_suffix('>')?.trim();
        let value = schemas.by_name(value_type)?;
        let shape = value.fields.len() == 2
            && sole_field(value, "uint32").is_some()
            && sole_field(value, "int64").is_some();
        shape.then_some((f.number, &f.ty, value))
    }))?;
    Some(RecoveryLayout {
        field,
        sync_field: sole_field(bag, ty)?,
        value_type: value.name.clone(),
        recovered_at: sole_field(value, "int64")?,
    })
}

/// Bangboo share the names of an Agent's ID, level, promotion, skills and
/// obtained time, and the name of a W-Engine's modification for their rank.
fn bangboo(
    schemas: &Schemas,
    inventory: &InventoryResponses,
    agent: &MessageSchema,
    sync: Option<&MessageSchema>,
) -> Option<BangbooLayout> {
    let layout = &inventory.agents.layout;
    let name_of = |schema: &MessageSchema, number| schema.field(number).map(|f| f.name.clone());
    let agent_skill = schemas.by_name(&agent.field(layout.skills)?.ty)?;
    let wengine = item_schema(
        schemas,
        inventory.wengines.cmd,
        inventory.wengines.items_field,
    )?;
    let id_name = name_of(agent, layout.id)?;
    let level_name = name_of(agent, layout.level)?;
    let promotion_name = name_of(agent, layout.promotion)?;
    let obtained_name = name_of(agent, sole_field(agent, "int64")?)?;
    let skills_name = name_of(agent, layout.skills)?;
    let skill_type_name = name_of(agent_skill, layout.skill.skill_type)?;
    let skill_level_name = name_of(agent_skill, layout.skill.level)?;
    let rank_name = name_of(wengine, inventory.wengines.layout.modification)?;

    unique_one(schemas.list.iter().filter_map(|schema| {
        let cmd = schema.cmd_id?;
        let status_field = status_field(schema)?;
        unique_one(schema.fields.iter().filter(|f| f.repeated).filter_map(|f| {
            let item = schemas.by_name(&f.ty)?;
            if item.name == agent.name {
                return None;
            }
            let skills = item
                .fields
                .iter()
                .find(|s| s.repeated && s.is_message() && s.name == skills_name)?;
            let skill = schemas.by_name(&skills.ty)?;
            Some(BangbooLayout {
                cmd,
                status_field,
                items_field: f.number,
                sync: sync.and_then(|sync| {
                    unique_one(sync.fields.iter().filter(|c| !c.repeated).filter_map(|c| {
                        let container = schemas.by_name(&c.ty)?;
                        Some((c.number, sole_list(container, &item.name)?))
                    }))
                }),
                id: named(item, &id_name, "uint32")?,
                level: named(item, &level_name, "uint32")?,
                promotion: named(item, &promotion_name, "uint32")?,
                rank: named(item, &rank_name, "uint32")?,
                obtained_at: named(item, &obtained_name, "int64")?,
                skills: skills.number,
                skill_type: named(skill, &skill_type_name, "uint32")?,
                skill_level: named(skill, &skill_level_name, "uint32")?,
            })
        }))
    }))
}

/// The response repeats its request's page name and two version numbers, and adds
/// a status and one more string: the key.
fn web_key(schemas: &Schemas) -> Option<WebKeyLayout> {
    unique_one(schemas.list.iter().filter_map(|schema| {
        let of_type = |ty: &str| -> Vec<_> {
            let fields = schema.fields.iter();
            fields.filter(|f| f.ty == ty && !f.repeated).collect()
        };
        let versions = of_type("uint32");
        let [first, second] = of_type("string")[..] else {
            return None;
        };
        if schema.fields.len() != 5 || versions.len() != 2 {
            return None;
        }
        let requested = |name: &str| {
            schemas.list.iter().any(|request| {
                request.cmd_id.is_some()
                    && status_field(request).is_none()
                    && sole_field(request, "string").is_some()
                    && named(request, name, "string").is_some()
                    && versions
                        .iter()
                        .all(|version| named(request, &version.name, "uint32").is_some())
            })
        };
        let (app, key) = match (requested(&first.name), requested(&second.name)) {
            (true, false) => (first, second),
            (false, true) => (second, first),
            _ => return None,
        };
        Some(WebKeyLayout {
            cmd: schema.cmd_id?,
            status_field: status_field(schema)?,
            app: app.number,
            key: key.number,
        })
    }))
}

/// The number of field `name` when it still has the 3.4 number and type.
fn pinned(
    schema: &MessageSchema,
    number: u32,
    name: &str,
    ty: &str,
    repeated: bool,
) -> Option<u32> {
    let field = schema.field(number)?;
    (field.name == name && field.ty == ty && field.repeated == repeated).then_some(number)
}

// Game 3.4, from a real login: the six channel IDs exist in the game's own table,
// each costs the right tape, and the two counters fit the guarantees of 90
// (Agents), 80 (W-Engines and Bangboo) and 10 (A-Rank).
fn channels(schemas: &Schemas) -> Option<ChannelsLayout> {
    let data = schemas.by_name("OIGPMGECHGA")?;
    let list = schemas.by_name("MFHGHGJFPNO")?;
    let channel = schemas.by_name("OEOGEMCJFMC")?;
    let cost = schemas.by_name("ICMIPDJKLEG")?;
    let number = |number, name| pinned(channel, number, name, "uint32", false);
    let ids = |number, name| pinned(channel, number, name, "uint32", true);
    let time = |number, name| pinned(channel, number, name, "int64", false);
    let responses: Vec<_> = schemas
        .list
        .iter()
        .filter_map(|schema| {
            Some(ChannelsResponse {
                cmd: schema.cmd_id?,
                status_field: status_field(schema)?,
                data_field: sole_field(schema, &data.name)?,
            })
        })
        .collect();
    if responses.is_empty() {
        return None;
    }
    Some(ChannelsLayout {
        responses,
        list_container: pinned(data, 2, "BMCLKMJLEOM", &list.name, false)?,
        channels_field: pinned(list, 8, "NKDLNFFNPIC", &channel.name, true)?,
        id: number(1, "LEPAEGFCONJ")?,
        kind: number(13, "NKGHCALFLMJ")?,
        schedule_id: number(9, "GCBLPNHCPFB")?,
        starts_at: time(11, "OFIEMHABIEJ")?,
        ends_at: time(5, "BINNHGEPDCC")?,
        cost: pinned(channel, 2, "ONIHLDPICFA", &cost.name, true)?,
        cost_item: pinned(cost, 7, "MADLJCOGOAE", "uint32", false)?,
        cost_count: pinned(cost, 4, "NKEBLONPJBN", "uint32", false)?,
        featured_s: ids(15, "CGMDMDOCCMI")?,
        featured_a: ids(12, "BEGHCAIBAMO")?,
        pulls_until_s: number(715, "FGFOKKPIINA")?,
        pulls_until_a: number(1321, "JADCJEJOBFH")?,
        selected_bangboo: number(130, "BMOKCKLFKEP")?,
    })
}

// Game 3.4, from a real login: shares its name with every other level and read
// 60, as did the same player's entry in another message.
fn player_level(schemas: &Schemas, sync: Option<&MessageSchema>) -> Option<PlayerLevelLayout> {
    let player = schemas.by_name("AAALAIEOIFM")?;
    let level = pinned(player, 15, "LMPFFLEHEOP", "uint32", false)?;
    unique_one(schemas.list.iter().filter_map(|schema| {
        Some(PlayerLevelLayout {
            cmd: schema.cmd_id?,
            status_field: status_field(schema)?,
            player_field: sole_field(schema, &player.name)?,
            sync_field: sync.and_then(|sync| sole_field(sync, &player.name)),
            level,
        })
    }))
}
