//! Validated inventory responses and capture coverage.
use crate::assets::Datamine;
use crate::data::{AgentInfo, DiscInfo, ExtractionError, WeaponInfo};
use crate::proto::Protocol;
use crate::wire::Message;
use std::collections::BTreeMap;
use std::fmt;
use std::ops::{Index, IndexMut};

/// The three inventory responses a capture collects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Discs,
    Agents,
    Wengines,
}

impl Section {
    pub const ALL: [Self; 3] = [Self::Discs, Self::Agents, Self::Wengines];

    /// The section an inventory response command belongs to.
    pub fn of_command(cmd: u16, dm: &Datamine) -> Option<Self> {
        Self::ALL.into_iter().find(|section| {
            cmd == match section {
                Self::Discs => dm.cmd_get_equip_data_sc_rsp,
                Self::Agents => dm.cmd_get_avatar_data_sc_rsp,
                Self::Wengines => dm.cmd_get_weapon_data_sc_rsp,
            }
        })
    }

    pub fn singular(self) -> &'static str {
        match self {
            Self::Discs => "Drive Disc",
            Self::Agents => "Agent",
            Self::Wengines => "W-Engine",
        }
    }

    pub fn plural(self) -> &'static str {
        match self {
            Self::Discs => "Drive Discs",
            Self::Agents => "Agents",
            Self::Wengines => "W-Engines",
        }
    }

    /// The name agreeing with `count`: "1 Agent", "2 Agents".
    pub fn noun(self, count: usize) -> &'static str {
        if count == 1 {
            self.singular()
        } else {
            self.plural()
        }
    }
}

/// One value for each inventory section.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PerSection<T> {
    pub discs: T,
    pub agents: T,
    pub wengines: T,
}

impl<T> PerSection<T> {
    pub fn iter(&self) -> impl Iterator<Item = (Section, &T)> {
        Section::ALL
            .into_iter()
            .map(|section| (section, &self[section]))
    }

    pub fn map<U>(self, mut f: impl FnMut(T) -> U) -> PerSection<U> {
        PerSection {
            discs: f(self.discs),
            agents: f(self.agents),
            wengines: f(self.wengines),
        }
    }
}

impl<T> Index<Section> for PerSection<T> {
    type Output = T;
    fn index(&self, section: Section) -> &T {
        match section {
            Section::Discs => &self.discs,
            Section::Agents => &self.agents,
            Section::Wengines => &self.wengines,
        }
    }
}

impl<T> IndexMut<Section> for PerSection<T> {
    fn index_mut(&mut self, section: Section) -> &mut T {
        match section {
            Section::Discs => &mut self.discs,
            Section::Agents => &mut self.agents,
            Section::Wengines => &mut self.wengines,
        }
    }
}

impl PerSection<usize> {
    pub fn total(&self) -> usize {
        self.discs + self.agents + self.wengines
    }
}

/// "3 Drive Discs / 1 Agent / 0 W-Engines": the one wording used by every log line.
impl fmt::Display for PerSection<usize> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, (section, &count)) in self.iter().enumerate() {
            let separator = if index == 0 { "" } else { " / " };
            write!(f, "{separator}{count} {}", section.noun(count))?;
        }
        Ok(())
    }
}

pub enum InventoryEvent {
    Discs(Vec<DiscInfo>),
    Agents(Vec<AgentInfo>),
    Wengines(Vec<WeaponInfo>),
}

impl InventoryEvent {
    pub fn decode(msg: &Message, dm: &Datamine, proto: &Protocol) -> Result<Option<Self>, String> {
        let Some(section) = Section::of_command(msg.cmd, dm) else {
            return Ok(None);
        };
        // Missing scalar fields are protobuf zero; nonzero status is not inventory.
        let status = proto
            .entry_by_cmd(msg.cmd)
            .ok_or("missing inventory schema")?
            .status_field()
            .ok_or_else(|| format!("command {}: ambiguous response status schema", msg.cmd))?;
        if let Some(field) = msg.fields.iter().find(|f| f.number == status) {
            let value = field
                .as_varint()
                .ok_or("invalid response status wire type")?;
            if value != 0 {
                return Err(format!(
                    "command {} returned status {}",
                    msg.cmd,
                    // Negative int32 statuses are sign-extended to 64 bits on the wire.
                    value.cast_signed()
                ));
            }
        }
        let event: Result<Self, ExtractionError> = match section {
            Section::Discs => DiscInfo::from_message(&msg.fields, dm).map(Self::Discs),
            Section::Agents => AgentInfo::from_message(&msg.fields, dm).map(Self::Agents),
            Section::Wengines => WeaponInfo::from_message(&msg.fields, dm).map(Self::Wengines),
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

    /// Item count per section; `None` until that section's response arrives.
    pub fn coverage(&self) -> PerSection<Option<usize>> {
        PerSection {
            discs: self.discs.as_ref().map(BTreeMap::len),
            agents: self.agents.as_ref().map(BTreeMap::len),
            wengines: self.wengines.as_ref().map(BTreeMap::len),
        }
    }
    pub fn complete(&self) -> bool {
        self.coverage().iter().all(|(_, count)| count.is_some())
    }
    pub fn counts(&self) -> PerSection<usize> {
        self.coverage().map(Option::unwrap_or_default)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{FieldValue, UfsField};
    #[test]
    fn empty_success_is_distinct_from_error_or_malformed_inventory() {
        let dm = Datamine::get();
        let proto = Protocol::get();
        let cmd = dm.cmd_get_weapon_data_sc_rsp;
        let status = proto.entry_by_cmd(cmd).unwrap().status_field().unwrap();
        let failed = Message {
            cmd,
            fields: vec![UfsField {
                number: status,
                value: FieldValue::Varint(1),
            }],
        };
        assert!(InventoryEvent::decode(&failed, dm, proto).is_err());
        let malformed = Message {
            cmd,
            fields: vec![UfsField {
                number: dm.weapon_data.weapons,
                value: FieldValue::Message(vec![]),
            }],
        };
        assert!(InventoryEvent::decode(&malformed, dm, proto).is_err());
        let mut inventory = Inventory::default();
        assert!(inventory.wengines.is_none());
        let empty = Message {
            cmd,
            fields: vec![],
        };
        inventory.apply(InventoryEvent::decode(&empty, dm, proto).unwrap().unwrap());
        assert_eq!(inventory.coverage().wengines, Some(0));
        assert!(!inventory.complete());
    }

    #[test]
    fn counts_read_in_one_wording_and_agree_in_number() {
        let counts = PerSection {
            discs: 3,
            agents: 1,
            wengines: 0,
        };
        assert_eq!(counts.to_string(), "3 Drive Discs / 1 Agent / 0 W-Engines");
        assert_eq!(counts.total(), 4);
    }
}
