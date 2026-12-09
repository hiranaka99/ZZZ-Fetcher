//! Validated inventory responses and capture coverage.
use crate::data::{AgentInfo, DiscInfo, ExtractionError, WeaponInfo};
use crate::wire::Message;
use protocol_pair::{InventoryResponses, ProtocolPair};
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
    pub fn of_command(cmd: u16, responses: &InventoryResponses) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|section| section.response_fields(responses).0 == cmd)
    }

    /// The command and status field of this section's response.
    fn response_fields(self, responses: &InventoryResponses) -> (u16, u32) {
        match self {
            Self::Discs => (responses.discs.cmd, responses.discs.status_field),
            Self::Agents => (responses.agents.cmd, responses.agents.status_field),
            Self::Wengines => (responses.wengines.cmd, responses.wengines.status_field),
        }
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
    pub fn decode(msg: &Message, pair: &ProtocolPair) -> Result<Option<Self>, String> {
        let responses = pair.inventory();
        let Some(section) = Section::of_command(msg.cmd, responses) else {
            return Ok(None);
        };
        // Missing scalar fields are protobuf zero; nonzero status is not inventory.
        let (_, status) = section.response_fields(responses);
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
            Section::Discs => {
                DiscInfo::from_message(&msg.fields, &responses.discs).map(Self::Discs)
            }
            Section::Agents => {
                AgentInfo::from_message(&msg.fields, &responses.agents).map(Self::Agents)
            }
            Section::Wengines => {
                WeaponInfo::from_message(&msg.fields, &responses.wengines).map(Self::Wengines)
            }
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
        let pair = crate::assets::embedded_pair();
        let wengines = &pair.inventory().wengines;
        let (cmd, status) = (wengines.cmd, wengines.status_field);
        let failed = Message {
            cmd,
            fields: vec![UfsField {
                number: status,
                value: FieldValue::Varint(1),
            }],
        };
        assert!(InventoryEvent::decode(&failed, pair).is_err());
        let malformed = Message {
            cmd,
            fields: vec![UfsField {
                number: wengines.items_field,
                value: FieldValue::Message(vec![]),
            }],
        };
        assert!(InventoryEvent::decode(&malformed, pair).is_err());
        let mut inventory = Inventory::default();
        assert!(inventory.wengines.is_none());
        let empty = Message {
            cmd,
            fields: vec![],
        };
        inventory.apply(InventoryEvent::decode(&empty, pair).unwrap().unwrap());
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
