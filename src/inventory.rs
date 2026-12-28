//! Validated inventory responses and capture coverage.
mod changes;
mod tracker;

use crate::data::{AgentInfo, DiscInfo, SyncUpdate, WeaponInfo};
use crate::wire::Message;
use protocol_pair::{InventoryResponses, ProtocolPair};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::ops::{Index, IndexMut};
pub use tracker::{LiveEvent, LiveHealth, LiveTracker, OutOfDateReason};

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InventoryEvent {
    Discs(Vec<DiscInfo>),
    Agents(Vec<AgentInfo>),
    Wengines(Vec<WeaponInfo>),
    Sync(SyncUpdate),
}

fn reject_duplicate_ids<T>(
    items: &[T],
    cmd: u16,
    section: Section,
    id_of: impl Fn(&T) -> u32,
) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for item in items {
        let id = id_of(item);
        if !seen.insert(id) {
            return Err(format!(
                "command {cmd}: duplicate {} ID {id}",
                section.singular()
            ));
        }
    }
    Ok(())
}

impl InventoryEvent {
    pub fn decode(msg: &Message, pair: &ProtocolPair) -> Result<Option<Self>, String> {
        if let Some(sync) = pair.player_sync()
            && msg.cmd == sync.cmd
        {
            let update = SyncUpdate::from_message(&msg.fields, &sync, pair.inventory())
                .map_err(|e| format!("command {}: {e}", msg.cmd))?;
            return Ok((!update.is_empty()).then_some(Self::Sync(update)));
        }

        let responses = pair.inventory();
        let Some(section) = Section::of_command(msg.cmd, responses) else {
            return Ok(None);
        };
        // Missing scalar fields are protobuf zero; nonzero status is not inventory.
        let (_, status) = section.response_fields(responses);
        if let Some(field) = msg.fields.iter().rev().find(|f| f.number == status) {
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
        let event = match section {
            Section::Discs => {
                let items = DiscInfo::from_message(&msg.fields, &responses.discs)
                    .map_err(|e| format!("command {}: {e}", msg.cmd))?;
                reject_duplicate_ids(&items, msg.cmd, section, |d| d.uid)?;
                Self::Discs(items)
            }
            Section::Agents => {
                let items = AgentInfo::from_message(&msg.fields, &responses.agents)
                    .map_err(|e| format!("command {}: {e}", msg.cmd))?;
                reject_duplicate_ids(&items, msg.cmd, section, |a| a.id)?;
                Self::Agents(items)
            }
            Section::Wengines => {
                let items = WeaponInfo::from_message(&msg.fields, &responses.wengines)
                    .map_err(|e| format!("command {}: {e}", msg.cmd))?;
                reject_duplicate_ids(&items, msg.cmd, section, |w| w.uid)?;
                Self::Wengines(items)
            }
        };
        Ok(Some(event))
    }
}

/// None means not received; Some(empty) means a validated empty response.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inventory {
    pub discs: Option<BTreeMap<u32, DiscInfo>>,
    pub agents: Option<BTreeMap<u32, AgentInfo>>,
    pub wengines: Option<BTreeMap<u32, WeaponInfo>>,
}

impl Inventory {
    pub fn apply(&mut self, event: InventoryEvent) {
        match event {
            InventoryEvent::Discs(items) => {
                self.discs = Some(items.into_iter().map(|d| (d.uid, d)).collect());
            }
            InventoryEvent::Agents(items) => {
                self.agents = Some(items.into_iter().map(|a| (a.id, a)).collect());
            }
            InventoryEvent::Wengines(items) => {
                self.wengines = Some(items.into_iter().map(|w| (w.uid, w)).collect());
            }
            InventoryEvent::Sync(update) => {
                if let Some(discs) = &mut self.discs {
                    for d in update.discs {
                        discs.insert(d.uid, d);
                    }
                    for uid in update.removed_discs {
                        discs.remove(&uid);
                    }
                }
                if let Some(wengines) = &mut self.wengines {
                    for w in update.wengines {
                        wengines.insert(w.uid, w);
                    }
                    for uid in update.removed_wengines {
                        wengines.remove(&uid);
                    }
                }
                if let Some(agents) = &mut self.agents {
                    for a in update.agents {
                        agents.insert(a.id, a);
                    }
                }
            }
        }
    }

    /// Before applying a live notification, check all touched sections. A map
    /// insertion would otherwise hide conflicting values for the same item.
    fn sync_changes(&self, update: &SyncUpdate) -> Result<bool, Section> {
        fn changed<T: Eq>(
            section: Section,
            current: Option<&BTreeMap<u32, T>>,
            items: &[T],
            removed: &[u32],
            id_of: impl Fn(&T) -> u32,
        ) -> Result<bool, Section> {
            // As in apply(), a partial update cannot supply a missing section.
            let Some(current) = current else {
                return Ok(false);
            };
            let mut upserts = BTreeMap::new();
            let mut changed = false;
            for item in items {
                let id = id_of(item);
                if upserts.insert(id, item).is_some_and(|prev| prev != item) {
                    return Err(section);
                }
                changed |= current.get(&id) != Some(item);
            }
            for id in removed {
                if upserts.contains_key(id) {
                    return Err(section);
                }
                changed |= current.contains_key(id);
            }
            Ok(changed)
        }

        let discs = changed(
            Section::Discs,
            self.discs.as_ref(),
            &update.discs,
            &update.removed_discs,
            |d| d.uid,
        )?;
        let wengines = changed(
            Section::Wengines,
            self.wengines.as_ref(),
            &update.wengines,
            &update.removed_wengines,
            |w| w.uid,
        )?;
        let agents = changed(
            Section::Agents,
            self.agents.as_ref(),
            &update.agents,
            &[],
            |a| a.id,
        )?;
        Ok(discs || wengines || agents)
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

    #[test]
    fn rejects_duplicate_uids_in_single_section_response_and_replaces_full_sections() {
        let pair = crate::assets::embedded_pair();
        let discs = &pair.inventory().discs;
        let disc_msg = |uid: u32| UfsField {
            number: discs.items_field,
            value: FieldValue::Message(vec![
                UfsField {
                    number: discs.layout.uid,
                    value: FieldValue::Varint(uid.into()),
                },
                UfsField {
                    number: discs.layout.id,
                    value: FieldValue::Varint(31041),
                },
                UfsField {
                    number: discs.layout.main_stat,
                    value: FieldValue::Message(vec![UfsField {
                        number: discs.layout.stat.key,
                        value: FieldValue::Varint(11103),
                    }]),
                },
            ]),
        };
        let dup_rsp = Message {
            cmd: discs.cmd,
            fields: vec![disc_msg(100), disc_msg(100)],
        };
        assert!(InventoryEvent::decode(&dup_rsp, pair).is_err());

        // Full section response replaces earlier items rather than accumulating removed ones.
        let mut inventory = Inventory::default();
        let rsp1 = Message {
            cmd: discs.cmd,
            fields: vec![disc_msg(100), disc_msg(101)],
        };
        inventory.apply(InventoryEvent::decode(&rsp1, pair).unwrap().unwrap());
        assert_eq!(inventory.discs.as_ref().unwrap().len(), 2);

        let rsp2 = Message {
            cmd: discs.cmd,
            fields: vec![disc_msg(101)],
        };
        inventory.apply(InventoryEvent::decode(&rsp2, pair).unwrap().unwrap());
        let keys: Vec<u32> = inventory.discs.as_ref().unwrap().keys().copied().collect();
        assert_eq!(keys, vec![101]);
    }

    #[test]
    fn partial_sync_updates_without_deleting_omitted_or_fabricating_missing_sections() {
        use crate::data::{DiscInfo, DiscStat, SyncUpdate};
        let mut inventory = Inventory::default();

        // Applying SyncUpdate while sections are None does NOT mark them Some.
        let disc = |uid: u32, level: u32| DiscInfo {
            lock: None,
            trash: None,
            uid,
            id: 31041,
            level,
            main_stat: DiscStat {
                key: 11103,
                add_value: 0,
            },
            sub_stats: vec![],
        };
        inventory.apply(InventoryEvent::Sync(SyncUpdate {
            discs: vec![disc(100, 1)],
            ..Default::default()
        }));
        assert!(inventory.discs.is_none());

        // Once full discs section arrives, partial SyncUpdate upserts & confirms removals without deleting omitted discs.
        inventory.apply(InventoryEvent::Discs(vec![disc(100, 0), disc(101, 0)]));
        inventory.apply(InventoryEvent::Sync(SyncUpdate {
            discs: vec![disc(100, 15), disc(102, 3)],
            removed_discs: vec![101],
            ..Default::default()
        }));
        let discs = inventory.discs.as_ref().unwrap();
        assert_eq!(discs.len(), 2);
        assert_eq!(discs[&100].level, 15);
        assert_eq!(discs[&102].level, 3);
        assert!(!discs.contains_key(&101));

        // Empty PlayerSyncScNotify yields Ok(None).
        let pair = crate::assets::embedded_pair();
        let sync = pair.player_sync().unwrap();
        assert!(
            InventoryEvent::decode(
                &Message {
                    cmd: sync.cmd,
                    fields: vec![],
                },
                pair
            )
            .unwrap()
            .is_none()
        );
    }
}
