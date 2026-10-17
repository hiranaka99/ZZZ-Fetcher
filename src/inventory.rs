//! Validated inventory responses and capture coverage.
use crate::assets::Datamine;
use crate::data::{AgentInfo, DiscInfo, ExtractionError, WeaponInfo};
use crate::proto::Protocol;
use crate::wire::Message;
use std::collections::BTreeMap;

pub enum InventoryEvent {
    Discs(Vec<DiscInfo>),
    Agents(Vec<AgentInfo>),
    Wengines(Vec<WeaponInfo>),
}

impl InventoryEvent {
    pub fn decode(msg: &Message, dm: &Datamine, proto: &Protocol) -> Result<Option<Self>, String> {
        if ![
            dm.cmd_get_equip_data_sc_rsp,
            dm.cmd_get_avatar_data_sc_rsp,
            dm.cmd_get_weapon_data_sc_rsp,
        ]
        .contains(&msg.cmd)
        {
            return Ok(None);
        }
        // In the pinned protocol each inventory response has one int32 status.
        // Missing scalar fields are protobuf zero; nonzero status is not inventory.
        let entry = proto
            .entry_by_cmd(msg.cmd)
            .ok_or("missing inventory schema")?;
        let status = entry
            .fields
            .iter()
            .filter(|f| f.ty == "int32")
            .collect::<Vec<_>>();
        if status.len() != 1 {
            return Err(format!(
                "command {}: ambiguous response status schema",
                msg.cmd
            ));
        }
        if let Some(field) = msg.fields.iter().find(|f| f.number == status[0].number) {
            let value = field
                .as_varint()
                .ok_or("invalid response status wire type")?;
            if value != 0 {
                return Err(format!(
                    "command {} returned status {}",
                    msg.cmd, value as i32
                ));
            }
        }
        let event: Result<Self, ExtractionError> = if msg.cmd == dm.cmd_get_equip_data_sc_rsp {
            DiscInfo::from_message(&msg.fields, dm).map(Self::Discs)
        } else if msg.cmd == dm.cmd_get_avatar_data_sc_rsp {
            AgentInfo::from_message(&msg.fields, dm).map(Self::Agents)
        } else {
            WeaponInfo::from_message(&msg.fields, dm).map(Self::Wengines)
        };
        event
            .map(Some)
            .map_err(|e| format!("command {}: {e}", msg.cmd))
    }
}

/// None means not received; Some(empty) means a validated empty response.
#[derive(Debug, Default)]
pub struct Inventory {
    pub discs: Option<BTreeMap<u32, DiscInfo>>,
    pub agents: Option<BTreeMap<u32, AgentInfo>>,
    pub wengines: Option<BTreeMap<u32, WeaponInfo>>,
}

impl Inventory {
    pub fn apply(&mut self, event: InventoryEvent) {
        match event {
            InventoryEvent::Discs(items) => self
                .discs
                .get_or_insert_default()
                .extend(items.into_iter().map(|d| (d.uid, d))),
            InventoryEvent::Agents(items) => self
                .agents
                .get_or_insert_default()
                .extend(items.into_iter().map(|a| (a.id, a))),
            InventoryEvent::Wengines(items) => self
                .wengines
                .get_or_insert_default()
                .extend(items.into_iter().map(|w| (w.uid, w))),
        }
    }
    pub fn complete(&self) -> bool {
        self.discs.is_some() && self.agents.is_some() && self.wengines.is_some()
    }
    pub fn counts(&self) -> (usize, usize, usize) {
        (
            self.discs.as_ref().map_or(0, BTreeMap::len),
            self.agents.as_ref().map_or(0, BTreeMap::len),
            self.wengines.as_ref().map_or(0, BTreeMap::len),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{FieldValue, UfsField};
    #[test]
    fn empty_success_is_distinct_from_error_or_malformed_inventory() {
        let dm = Datamine::load();
        let proto = Protocol::load();
        let cmd = dm.cmd_get_weapon_data_sc_rsp;
        let status = proto
            .entry_by_cmd(cmd)
            .unwrap()
            .fields
            .iter()
            .find(|f| f.ty == "int32")
            .unwrap()
            .number;
        let failed = Message {
            cmd,
            fields: vec![UfsField {
                number: status,
                value: FieldValue::Varint(1),
            }],
        };
        assert!(InventoryEvent::decode(&failed, &dm, &proto).is_err());
        let malformed = Message {
            cmd,
            fields: vec![UfsField {
                number: dm.weapon_data.weapons,
                value: FieldValue::Message(vec![]),
            }],
        };
        assert!(InventoryEvent::decode(&malformed, &dm, &proto).is_err());
        let mut inventory = Inventory::default();
        assert!(inventory.wengines.is_none());
        let empty = Message {
            cmd,
            fields: vec![],
        };
        inventory.apply(
            InventoryEvent::decode(&empty, &dm, &proto)
                .unwrap()
                .unwrap(),
        );
        assert!(inventory.wengines.as_ref().unwrap().is_empty());
        assert!(!inventory.complete());
    }
}
