//! Account data other than gear: items, Bangboo, signal channels, the Inter-Knot
//! level and, when the player asks for it, the pull history.
//!
//! This is kept apart from [`crate::inventory`] on purpose. It never decides
//! whether a capture is complete or its gear is valid, and an unreadable part is
//! dropped with a warning while the gear carries on.

use crate::data::{ExtractionError, Fields};
use crate::proto::{UfsField, map_entry};
use crate::pull_history::Pull;
use crate::saved_pulls::{ChannelPulls, Channels, SavedPulls, to_history};
use crate::wire::Message;
use protocol_pair::{BangbooLayout, ChannelsLayout, ItemsLayout, ProtocolPair, RecoveryLayout};
use std::collections::BTreeMap;

pub use live_import_contract::account_data::{
    ACCOUNT_DATA_VERSION, AccountData as Export, AgentObtained, Bangboo, BangbooSkill, Channel,
    Cost, Item, PullHistory, ReadChannel,
};

/// Counts for the log file; no account details.
pub fn summary(data: &Export) -> String {
    let count = |n: Option<usize>| n.map_or_else(|| "no".into(), |n| n.to_string());
    let mut text = format!(
        "{} item types / {} Bangboo / {} signal channels",
        count(data.items.as_ref().map(Vec::len)),
        count(data.bangboo.as_ref().map(Vec::len)),
        count(data.channels.as_ref().map(Vec::len)),
    );
    if let Some(history) = &data.pull_history {
        text.push_str(&format!(" / {} pulls", history.pulls.len()));
    }
    text
}

/// A full list plus the updates since. After a capture gap an update may have
/// been missed, so the list keeps its last known state until it arrives in full.
#[derive(Debug, Default)]
struct Synced<T> {
    entries: Option<BTreeMap<u32, T>>,
    current: bool,
}

impl<T> Synced<T> {
    fn replace(&mut self, entries: BTreeMap<u32, T>) {
        self.entries = Some(entries);
        self.current = true;
    }

    fn updatable(&mut self) -> Option<&mut BTreeMap<u32, T>> {
        self.entries.as_mut().filter(|_| self.current)
    }
}

/// Everything read from the current capture session.
#[derive(Debug, Default)]
pub struct AccountData {
    items: Synced<u32>,
    /// Refill times by item ID; they arrive with the items.
    recovered_at: BTreeMap<u32, i64>,
    bangboo: Synced<Bangboo>,
    channels: Option<Vec<Channel>>,
    level: Option<u32>,
    agents: Option<BTreeMap<u32, i64>>,
    /// The pulls fetched for this login.
    pulls: Channels,
    updated_at: i64,
    /// Counts the changes since login.
    revision: u64,
}

impl AccountData {
    /// Read whatever `msg` says about the account. Returns what could not be
    /// read; the parts that could be are kept.
    pub fn observe(
        &mut self,
        msg: &Message,
        pair: &ProtocolPair,
        arrival_unix: i64,
    ) -> Vec<ExtractionError> {
        let results = [
            self.observe_items(msg, pair),
            self.observe_bangboo(msg, pair),
            self.observe_channels(msg, pair),
            self.observe_level(msg, pair),
            self.observe_agents(msg, pair),
        ];
        if results.iter().any(|result| matches!(result, Ok(true))) {
            self.updated_at = arrival_unix;
            self.revision += 1;
        }
        results.into_iter().filter_map(Result::err).collect()
    }

    /// Stop applying updates that build on something the capture missed.
    pub fn note_capture_loss(&mut self) {
        self.items.current = false;
        self.bangboo.current = false;
    }

    /// Keep the pulls of one channel type, replacing an earlier fetch.
    pub fn set_pulls(&mut self, channel_type: u32, pulls: Vec<Pull>, read_at: i64) {
        self.pulls
            .insert(channel_type, ChannelPulls { read_at, pulls });
        self.revision += 1;
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The fetched pulls together with this account's from the previous export.
    pub fn pulls(&self, saved: Option<&SavedPulls>) -> Channels {
        match saved {
            Some(saved) => saved.join(&self.pulls, self.agents.as_ref()),
            None => self.pulls.clone(),
        }
    }

    /// `None` when nothing beyond Agent dates arrived.
    pub fn export(&self, saved: Option<&SavedPulls>) -> Option<Export> {
        let items = self.items.entries.as_ref().map(|items| {
            items
                .iter()
                .map(|(&id, &count)| Item {
                    id,
                    count,
                    recovered_at: self.recovered_at.get(&id).copied(),
                })
                .collect()
        });
        let bangboo = self
            .bangboo
            .entries
            .as_ref()
            .map(|bangboo| bangboo.values().cloned().collect());
        let pulls = self.pulls(saved);
        let pulls_read_at = pulls.values().map(|channel| channel.read_at).max();
        let pull_history = (!pulls.is_empty()).then(|| to_history(pulls));
        if items.is_none()
            && bangboo.is_none()
            && self.channels.is_none()
            && self.level.is_none()
            && pull_history.is_none()
        {
            return None;
        }
        Some(Export {
            version: ACCOUNT_DATA_VERSION,
            game_version: crate::assets::game_version().to_owned(),
            updated_at: if self.updated_at == 0 {
                pulls_read_at.unwrap_or_default()
            } else {
                self.updated_at
            },
            inter_knot_level: self.level,
            items,
            bangboo,
            channels: self.channels.clone(),
            // Every Agent has a date, so none at all means they were unreadable.
            agents: self
                .agents
                .as_ref()
                .filter(|a| !a.is_empty())
                .map(|agents| {
                    agents
                        .iter()
                        .map(|(&id, &obtained_at)| AgentObtained { id, obtained_at })
                        .collect()
                }),
            pull_history,
        })
    }

    fn observe_items(
        &mut self,
        msg: &Message,
        pair: &ProtocolPair,
    ) -> Result<bool, ExtractionError> {
        let Some(layout) = &pair.account_data().items else {
            return Ok(false);
        };
        if msg.cmd == layout.cmd {
            let root = Fields::new(&msg.fields, "item response");
            accepted(&root, layout.status_field)?;
            let items = read_items(&root, layout.items_field, layout)?;
            let recovered = read_recovery(&msg.fields, layout.recovery.as_ref(), pair, |r| r.field);
            self.items
                .replace(items.into_iter().filter(|(_, count)| *count > 0).collect());
            self.recovered_at = recovered?;
            return Ok(true);
        }
        let Some(sync) = pair.player_sync().filter(|sync| sync.cmd == msg.cmd) else {
            return Ok(false);
        };
        let Some(current) = self.items.updatable() else {
            return Ok(false);
        };
        let mut changed = false;
        for bag in Fields::new(&msg.fields, "player sync").messages(sync.bag_field)? {
            // Updates carry the new total, not the difference.
            for (id, count) in read_items(
                &Fields::new(bag, "item sync"),
                layout.sync_items_field,
                layout,
            )? {
                changed = true;
                if count == 0 {
                    current.remove(&id);
                } else {
                    current.insert(id, count);
                }
            }
            let recovered = read_recovery(bag, layout.recovery.as_ref(), pair, |r| r.sync_field)?;
            changed |= !recovered.is_empty();
            self.recovered_at.extend(recovered);
        }
        Ok(changed)
    }

    fn observe_bangboo(
        &mut self,
        msg: &Message,
        pair: &ProtocolPair,
    ) -> Result<bool, ExtractionError> {
        let Some(layout) = &pair.account_data().bangboo else {
            return Ok(false);
        };
        if msg.cmd == layout.cmd {
            let root = Fields::new(&msg.fields, "Bangboo response");
            accepted(&root, layout.status_field)?;
            self.bangboo
                .replace(read_bangboo(&root, layout.items_field, layout)?);
            return Ok(true);
        }
        let is_sync = pair.player_sync().is_some_and(|sync| sync.cmd == msg.cmd);
        let Some((container, items_field)) = layout.sync.filter(|_| is_sync) else {
            return Ok(false);
        };
        let Some(current) = self.bangboo.updatable() else {
            return Ok(false);
        };
        let mut changed = false;
        for bangboo in Fields::new(&msg.fields, "player sync").messages(container)? {
            let update = read_bangboo(&Fields::new(bangboo, "Bangboo sync"), items_field, layout)?;
            changed |= !update.is_empty();
            current.extend(update);
        }
        Ok(changed)
    }

    fn observe_channels(
        &mut self,
        msg: &Message,
        pair: &ProtocolPair,
    ) -> Result<bool, ExtractionError> {
        let Some(layout) = &pair.account_data().channels else {
            return Ok(false);
        };
        let Some(response) = layout.responses.iter().find(|r| r.cmd == msg.cmd) else {
            return Ok(false);
        };
        let root = Fields::new(&msg.fields, "signal response");
        accepted(&root, response.status_field)?;
        let mut channels = Vec::new();
        for data in root.messages(response.data_field)? {
            for list in Fields::new(data, "signal data").messages(layout.list_container)? {
                for channel in Fields::new(list, "signal list").messages(layout.channels_field)? {
                    channels.push(read_channel(channel, layout)?);
                }
            }
        }
        // The same command also answers for Drive Disc tuning, without channels.
        let found = !channels.is_empty();
        if found {
            self.channels = Some(channels);
        }
        Ok(found)
    }

    fn observe_level(
        &mut self,
        msg: &Message,
        pair: &ProtocolPair,
    ) -> Result<bool, ExtractionError> {
        let Some(layout) = pair.account_data().level else {
            return Ok(false);
        };
        let root = Fields::new(&msg.fields, "player profile");
        let field = if msg.cmd == layout.cmd {
            accepted(&root, layout.status_field)?;
            layout.player_field
        } else if pair.player_sync().is_some_and(|sync| sync.cmd == msg.cmd)
            && let Some(field) = layout.sync_field
        {
            field
        } else {
            return Ok(false);
        };
        let mut found = false;
        for player in root.messages(field)? {
            // Zero is an update that leaves the level out, not a level.
            let level = Fields::new(player, "player profile").scalar(layout.level)?;
            if level > 0 {
                self.level = Some(level);
                found = true;
            }
        }
        Ok(found)
    }

    fn observe_agents(
        &mut self,
        msg: &Message,
        pair: &ProtocolPair,
    ) -> Result<bool, ExtractionError> {
        let Some(obtained_at) = pair.account_data().agent_obtained_at else {
            return Ok(false);
        };
        let response = &pair.inventory().agents;
        let read = |fields: &[UfsField], items_field| {
            let mut agents = BTreeMap::new();
            for agent in Fields::new(fields, "Agent dates").messages(items_field)? {
                let agent = Fields::new(agent, "Agent dates");
                if let Some(time) = agent.time(obtained_at)? {
                    agents.insert(agent.identity(response.layout.id)?, time);
                }
            }
            Ok::<_, ExtractionError>(agents)
        };
        if msg.cmd == response.cmd {
            accepted(
                &Fields::new(&msg.fields, "Agent dates"),
                response.status_field,
            )?;
            self.agents = Some(read(&msg.fields, response.items_field)?);
            return Ok(true);
        }
        let Some(sync) = pair.player_sync().filter(|sync| sync.cmd == msg.cmd) else {
            return Ok(false);
        };
        let Some(current) = &mut self.agents else {
            return Ok(false);
        };
        let before = current.len();
        for container in
            Fields::new(&msg.fields, "player sync").messages(sync.agents_container_field)?
        {
            current.extend(read(container, sync.agents_field)?);
        }
        Ok(current.len() != before)
    }
}

/// A nonzero status means the server refused the request.
pub(crate) fn accepted(root: &Fields<'_>, status_field: u32) -> Result<(), ExtractionError> {
    match root.scalar(status_field) {
        Ok(0) => Ok(()),
        // Negative statuses do not fit a uint32 and are refusals too.
        _ => Err(root.error("the game refused the request")),
    }
}

fn read_items(
    root: &Fields<'_>,
    items_field: u32,
    layout: &ItemsLayout,
) -> Result<BTreeMap<u32, u32>, ExtractionError> {
    root.messages(items_field)?
        .into_iter()
        .map(|item| {
            let item = Fields::new(item, "item");
            Ok((item.identity(layout.id)?, item.scalar(layout.count)?))
        })
        .collect()
}

fn read_recovery(
    fields: &[UfsField],
    layout: Option<&RecoveryLayout>,
    pair: &ProtocolPair,
    field_of: impl Fn(&RecoveryLayout) -> u32,
) -> Result<BTreeMap<u32, i64>, ExtractionError> {
    let Some(layout) = layout else {
        return Ok(BTreeMap::new());
    };
    let number = field_of(layout);
    let root = Fields::new(fields, "item recovery");
    let mut times = BTreeMap::new();
    for field in fields.iter().filter(|f| f.number == number) {
        let bytes = field
            .as_bytes()
            .ok_or_else(|| root.error("expected a map entry"))?;
        let (id, value) = map_entry(bytes, pair, &layout.value_type)
            .map_err(|error| root.error(error.to_string()))?;
        if let Some(time) = Fields::new(&value, "item recovery").time(layout.recovered_at)? {
            times.insert(id, time);
        }
    }
    Ok(times)
}

fn read_bangboo(
    root: &Fields<'_>,
    items_field: u32,
    layout: &BangbooLayout,
) -> Result<BTreeMap<u32, Bangboo>, ExtractionError> {
    root.messages(items_field)?
        .into_iter()
        .map(|fields| {
            let f = Fields::new(fields, "Bangboo");
            let id = f.identity(layout.id)?;
            let skills = f
                .messages(layout.skills)?
                .into_iter()
                .map(|skill| {
                    let skill = Fields::new(skill, "Bangboo skill");
                    Ok(BangbooSkill {
                        kind: skill.scalar(layout.skill_type)?,
                        level: skill.scalar(layout.skill_level)?,
                    })
                })
                .collect::<Result<_, ExtractionError>>()?;
            let bangboo = Bangboo {
                id,
                level: f.scalar(layout.level)?,
                promotion: f.scalar(layout.promotion)?.saturating_sub(1),
                rank: f.scalar(layout.rank)?,
                skills,
                obtained_at: f.time(layout.obtained_at)?,
            };
            Ok((id, bangboo))
        })
        .collect()
}

fn read_channel(fields: &[UfsField], layout: &ChannelsLayout) -> Result<Channel, ExtractionError> {
    let f = Fields::new(fields, "signal channel");
    let selected = f.scalar(layout.selected_bangboo)?;
    Ok(Channel {
        id: f.identity(layout.id)?,
        kind: f.scalar(layout.kind)?,
        schedule_id: f.scalar(layout.schedule_id)?,
        starts_at: f.time(layout.starts_at)?,
        ends_at: f.time(layout.ends_at)?,
        cost: f
            .messages(layout.cost)?
            .into_iter()
            .map(|cost| {
                let cost = Fields::new(cost, "signal cost");
                Ok(Cost {
                    item_id: cost.identity(layout.cost_item)?,
                    count: cost.scalar(layout.cost_count)?,
                })
            })
            .collect::<Result<_, ExtractionError>>()?,
        featured_s: f.u32_list(layout.featured_s)?,
        featured_a: f.u32_list(layout.featured_a)?,
        pulls_until_s: f.scalar(layout.pulls_until_s)?,
        pulls_until_a: f.scalar(layout.pulls_until_a)?,
        selected_bangboo: (selected != 0).then_some(selected),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::Direction;
    use crate::kcp::ConnectionId;
    use crate::pipeline::{CaptureSessionConfig, Pipeline};
    use crate::proto::{FieldValue, serialize};
    use crate::testutil::LiveSessionBuilder;
    use serde_json::json;

    const ANCHOR: i64 = 1_766_000_000;

    fn int(number: u32, value: u64) -> UfsField {
        UfsField {
            number,
            value: FieldValue::Varint(value),
        }
    }

    fn message(number: u32, fields: Vec<UfsField>) -> UfsField {
        UfsField {
            number,
            value: FieldValue::Message(fields),
        }
    }

    /// A logged-in capture that has received all three gear sections.
    struct Capture {
        pipeline: Pipeline,
        server: LiveSessionBuilder,
    }

    impl Capture {
        fn new(live_import: bool) -> Self {
            let connection = ConnectionId {
                conversation: 7,
                token: 9,
            };
            let mut server = LiveSessionBuilder::new(connection, "Europe", 0x1234, ANCHOR);
            let mut pipeline = Pipeline::new(CaptureSessionConfig::default(), live_import);
            for packet in server.complete_packets(Some(100), 10, 20) {
                pipeline.feed_datagram(Direction::Incoming, &packet, ANCHOR);
            }
            assert!(pipeline.complete());
            Self { pipeline, server }
        }

        fn send(&mut self, cmd: u16, fields: &[UfsField], arrival: i64) {
            let packet = self.server.encode_session_msg(cmd, fields);
            self.pipeline
                .feed_datagram(Direction::Incoming, &packet, arrival);
        }

        fn send_items(&mut self, items: &[(u64, u64)], recovered: &[(u64, u64)], arrival: i64) {
            let layout = items_layout();
            let refill = layout.recovery.as_ref().unwrap();
            let mut fields = item_fields(layout.items_field, items);
            fields.extend(refill_fields(refill.field, recovered));
            self.send(layout.cmd, &fields, arrival);
        }

        fn sync_items(&mut self, items: &[(u64, u64)], recovered: &[(u64, u64)], arrival: i64) {
            let layout = items_layout();
            let refill = layout.recovery.as_ref().unwrap();
            let sync = self.server.pair.player_sync().unwrap();
            let mut bag = item_fields(layout.sync_items_field, items);
            bag.extend(refill_fields(refill.sync_field, recovered));
            self.send(sync.cmd, &[message(sync.bag_field, bag)], arrival);
        }

        fn exported(&self) -> serde_json::Value {
            serde_json::to_value(self.pipeline.export_account_data()).unwrap()
        }
    }

    fn items_layout() -> &'static ItemsLayout {
        let pair = crate::assets::embedded_pair();
        pair.account_data().items.as_ref().unwrap()
    }

    fn item_fields(number: u32, items: &[(u64, u64)]) -> Vec<UfsField> {
        let layout = items_layout();
        items
            .iter()
            .map(|&(id, count)| message(number, vec![int(layout.id, id), int(layout.count, count)]))
            .collect()
    }

    /// Map entries reach the wire with only the fields of their value XORed.
    fn refill_fields(number: u32, times: &[(u64, u64)]) -> Vec<UfsField> {
        let refill = items_layout().recovery.as_ref().unwrap();
        let schema = crate::assets::embedded_pair().schema_by_name(&refill.value_type);
        let xor = schema.unwrap().field(refill.recovered_at).unwrap();
        let xor = u64::from(xor.xor_value.unwrap());
        times
            .iter()
            .map(|&(id, time)| {
                let value = serialize(&[int(refill.recovered_at, time ^ xor)]);
                let value = UfsField {
                    number: 2,
                    value: FieldValue::Bytes(value),
                };
                UfsField {
                    number,
                    value: FieldValue::Bytes(serialize(&[int(1, id), value])),
                }
            })
            .collect()
    }

    fn bangboo_fields(number: u32, id: u64, level: u64) -> UfsField {
        let layout = crate::assets::embedded_pair().account_data().bangboo;
        let layout = layout.unwrap();
        let skill = vec![int(layout.skill_type, 2), int(layout.skill_level, 5)];
        message(
            number,
            vec![
                int(layout.id, id),
                int(layout.level, level),
                int(layout.promotion, 6),
                int(layout.rank, 2),
                int(layout.obtained_at, 1_730_000_000),
                message(layout.skills, skill),
            ],
        )
    }

    #[test]
    fn items_follow_new_totals_and_refills_during_play() {
        let mut capture = Capture::new(false);
        assert_eq!(capture.exported(), json!(null));

        // An update can't stand in for the full list.
        capture.sync_items(&[(110, 1)], &[], ANCHOR + 1);
        assert_eq!(capture.exported(), json!(null));

        capture.send_items(
            &[(10, 643_513), (110, 14), (501, 239), (999, 0)],
            &[(501, 1_765_999_000)],
            ANCHOR + 2,
        );
        capture.sync_items(
            &[(501, 240), (110, 0), (111, 5)],
            &[(501, 1_765_999_360)],
            ANCHOR + 60,
        );
        assert_eq!(
            capture.exported(),
            json!({
                "version": 1,
                "gameVersion": crate::assets::game_version(),
                "updatedAt": ANCHOR + 60,
                "items": [
                    { "id": 10, "count": 643_513 },
                    { "id": 111, "count": 5 },
                    { "id": 501, "count": 240, "recoveredAt": 1_765_999_360 },
                ],
            })
        );
    }

    #[test]
    fn bangboo_and_level_are_read_and_follow_updates() {
        let mut capture = Capture::new(false);
        let data = capture.server.pair.account_data();
        let sync = capture.server.pair.player_sync().unwrap();
        let bangboo = data.bangboo.unwrap();
        let level = data.level.unwrap();

        let list = [
            bangboo_fields(bangboo.items_field, 53001, 1),
            bangboo_fields(bangboo.items_field, 54001, 50),
        ];
        capture.send(bangboo.cmd, &list, ANCHOR);
        let player = |field, value| message(field, vec![int(level.level, value)]);
        capture.send(level.cmd, &[player(level.player_field, 59)], ANCHOR);

        let (container, items_field) = bangboo.sync.unwrap();
        let update = [
            message(container, vec![bangboo_fields(items_field, 54001, 60)]),
            player(level.sync_field.unwrap(), 60),
        ];
        capture.send(sync.cmd, &update, ANCHOR + 5);

        let exported = capture.exported();
        assert_eq!(exported["interKnotLevel"], 60);
        assert_eq!(exported["bangboo"][0]["level"], 1);
        assert_eq!(
            exported["bangboo"][1],
            json!({
                "id": 54001,
                "level": 60,
                "promotion": 5,
                "rank": 2,
                "skills": [{ "type": 2, "level": 5 }],
                "obtainedAt": 1_730_000_000,
            })
        );
        assert!(exported.get("items").is_none() && exported.get("channels").is_none());
    }

    #[test]
    fn channels_survive_a_reply_that_lists_none() {
        let mut capture = Capture::new(false);
        let layout = capture.server.pair.account_data().channels.as_ref();
        let layout = layout.unwrap();
        let cost = vec![int(layout.cost_item, 111), int(layout.cost_count, 1)];
        let channel = vec![
            int(layout.id, 2001),
            int(layout.kind, 2),
            int(layout.schedule_id, 2_001_072),
            int(layout.starts_at, 1_796_162_400),
            int(layout.ends_at, 1_799_762_399),
            message(layout.cost, cost),
            int(layout.featured_s, 1601),
            int(layout.featured_a, 1421),
            int(layout.featured_a, 1441),
            int(layout.pulls_until_s, 71),
            int(layout.pulls_until_a, 4),
        ];
        for response in &layout.responses {
            let list = message(layout.channels_field, channel.clone());
            let data = message(layout.list_container, vec![list]);
            let reply = message(response.data_field, vec![data]);
            capture.send(response.cmd, &[reply], ANCHOR);
            capture.send(
                response.cmd,
                &[message(response.data_field, vec![])],
                ANCHOR,
            );
            assert_eq!(
                capture.exported()["channels"],
                json!([{
                    "id": 2001,
                    "type": 2,
                    "scheduleId": 2_001_072,
                    "startsAt": 1_796_162_400,
                    "endsAt": 1_799_762_399,
                    "cost": [{ "itemId": 111, "count": 1 }],
                    "featuredS": [1601],
                    "featuredA": [1421, 1441],
                    "pullsUntilS": 71,
                    "pullsUntilA": 4,
                }])
            );
        }
    }

    #[test]
    fn a_capture_gap_holds_the_last_known_items_until_a_full_list() {
        for live_import in [false, true] {
            let mut capture = Capture::new(live_import);
            capture.send_items(&[(110, 14)], &[], ANCHOR);
            capture.pipeline.note_capture_loss("gap");
            capture.sync_items(&[(111, 3)], &[(501, 1)], ANCHOR + 5);
            let exported = capture.exported();
            assert_eq!(exported["items"], json!([{ "id": 110, "count": 14 }]));
            assert_eq!(exported["updatedAt"], ANCHOR);

            capture.send_items(&[(110, 13), (111, 3)], &[], ANCHOR + 9);
            capture.sync_items(&[(111, 2)], &[], ANCHOR + 10);
            assert_eq!(capture.exported()["items"][1]["count"], 2);
        }
    }

    #[test]
    fn unreadable_or_refused_account_data_never_touches_the_gear() {
        let mut capture = Capture::new(true);
        let layout = items_layout();
        capture.send_items(&[(110, 14)], &[], ANCHOR);
        let missing_id = message(layout.items_field, vec![int(layout.count, 1)]);
        capture.send(layout.cmd, &[missing_id], ANCHOR);
        capture.send(layout.cmd, &[int(layout.status_field, u64::MAX)], ANCHOR);

        assert_eq!(capture.exported()["items"][0]["count"], 14);
        assert_eq!(capture.pipeline.stats.failed_decodes, 0);
        let tracker = capture.pipeline.live_tracker().unwrap();
        assert_eq!(tracker.health(), &crate::inventory::LiveHealth::Live);
    }

    #[test]
    fn a_new_login_starts_without_the_previous_account_data() {
        let mut capture = Capture::new(false);
        capture.send_items(&[(110, 14)], &[], ANCHOR);
        assert!(capture.pipeline.export_account_data().is_some());

        let connection = ConnectionId {
            conversation: 8,
            token: 1,
        };
        let mut next = LiveSessionBuilder::new(connection, "Europe", 0x9999, ANCHOR + 60);
        for packet in next.complete_packets(Some(200), 11, 21) {
            capture
                .pipeline
                .feed_datagram(Direction::Incoming, &packet, ANCHOR + 60);
        }
        assert_eq!(capture.pipeline.capture_session_number(), 2);
        assert_eq!(capture.exported(), json!(null));
    }
}
