//! The decode pipeline: datagrams -> KCP reassembly -> message framing ->
//! capture session -> protobuf extraction.

mod capture_session;

use crate::assets::{IdMaps, embedded_pair};
use crate::crypto::session::AccountIdentity;
use crate::export::ValidatedInventory;
use crate::frame::Direction;
use crate::inventory::{
    Inventory, InventoryEvent, LiveEvent, LiveHealth, LiveTracker, PerSection, Section,
};
use crate::kcp::{ConnectionId, KcpStreams};
use crate::wire::{self, Message, RawFrame};
use capture_session::{CaptureSession, FrameOutcome, Phase};
pub use capture_session::{CaptureSessionConfig, DEFAULT_BRUTE_WINDOW};
use protocol_pair::ProtocolPair;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CaptureStage {
    /// The capture source is not delivering yet.
    #[default]
    Starting,
    WaitingForTraffic,
    WaitingForLogin,
    RecoveringKey,
    CollectingInventory,
    Complete,
}

/// A small, account-free snapshot for the desktop status. No log parsing.
#[derive(Debug, Clone, Copy, Default)]
pub struct CaptureSnapshot {
    pub stage: CaptureStage,
    /// Item count per section; `None` until that section's response arrives.
    pub sections: PerSection<Option<usize>>,
}

#[derive(Debug, Default)]
pub struct Stats {
    pub datagrams: u64,
    pub kcp_messages: u64,
    pub incoming_messages: u64,
    pub outgoing_messages: u64,
    pub decoded_messages: u64,
    pub failed_decodes: u64,
    pub framed_messages: u64,
    pub incoming_commands: BTreeMap<u16, u64>,
}

/// Accumulates everything the capture pipeline has decoded.
#[derive(Debug)]
pub struct Pipeline {
    capture_session: CaptureSession,
    kcp: KcpStreams,
    pair: &'static ProtocolPair,
    inventory: Inventory,
    live_tracker: LiveTracker,
    last_active_gaps: u64,
    pub stats: Stats,
}

impl Pipeline {
    #[must_use]
    pub fn new(config: CaptureSessionConfig) -> Self {
        Self {
            capture_session: CaptureSession::new(config),
            kcp: KcpStreams::new(),
            pair: embedded_pair(),
            inventory: Inventory::default(),
            live_tracker: LiveTracker::default(),
            last_active_gaps: 0,
            stats: Stats::default(),
        }
    }

    /// Feed one UDP datagram (raw bytes after the UDP header).
    pub fn feed_datagram(&mut self, direction: Direction, payload: &[u8], arrival_unix: i64) {
        self.stats.datagrams += 1;
        for message in self.kcp.receive(payload, direction) {
            self.stats.kcp_messages += 1;
            match message.direction {
                Direction::Incoming => self.stats.incoming_messages += 1,
                Direction::Outgoing => self.stats.outgoing_messages += 1,
            }
            self.process_message(
                message.connection,
                &message.payload,
                message.direction,
                arrival_unix,
            );
        }
        self.check_active_kcp_gaps();
    }

    fn process_message(
        &mut self,
        connection: ConnectionId,
        payload: &[u8],
        direction: Direction,
        arrival_unix: i64,
    ) {
        let Some(raw) = wire::split_frame(payload) else {
            return;
        };
        self.stats.framed_messages += 1;
        if direction != Direction::Incoming {
            return;
        }
        *self.stats.incoming_commands.entry(raw.cmd).or_default() += 1;

        match self.capture_session.accept(connection, raw, arrival_unix) {
            FrameOutcome::Ignored => {}
            FrameOutcome::Login(started) => {
                self.stats.decoded_messages += 1;
                if let Some(started) = started {
                    if let Some(retired) = started.retired_connection {
                        self.kcp.forget(retired);
                    }
                    self.inventory = Inventory::default();
                    self.last_active_gaps =
                        self.kcp.recovered_gaps(connection, Direction::Incoming);
                    self.live_tracker
                        .on_login(started.number, started.account.clone());
                    tracing::info!(
                        "auth: region={}; capture session {}",
                        started.region,
                        started.number
                    );
                }
            }
            FrameOutcome::Frames(frames) => {
                self.check_active_kcp_gaps();
                if self.capture_session.session_pad().is_some() {
                    self.live_tracker.on_key_ready();
                }
                for raw in frames {
                    self.decode(&raw);
                }
            }
        }
    }

    fn check_active_kcp_gaps(&mut self) {
        let Some(connection) = self.capture_session.active_connection() else {
            return;
        };
        let gaps = self.kcp.recovered_gaps(connection, Direction::Incoming);
        if gaps > self.last_active_gaps {
            self.last_active_gaps = gaps;
            self.live_tracker
                .note_capture_loss("incoming KCP capture gap on active connection");
        }
    }

    fn is_live_inventory_command(&self, cmd: u16) -> bool {
        Section::of_command(cmd, self.pair.inventory()).is_some()
            || self.pair.player_sync().is_some_and(|sync| sync.cmd == cmd)
    }

    fn decode(&mut self, raw: &RawFrame) {
        if let Some(pad) = self.capture_session.session_pad() {
            match wire::decode_frame(raw, pad, self.pair) {
                Ok(Some(msg)) => {
                    self.stats.decoded_messages += 1;
                    if let Err(error) = self.extract(&msg) {
                        self.stats.failed_decodes += 1;
                        tracing::warn!("inventory rejected: {error}");
                        self.live_tracker.note_decode_error(error);
                    }
                }
                Ok(None) => self.stats.decoded_messages += 1,
                Err(error) => {
                    self.stats.failed_decodes += 1;
                    tracing::debug!(command = raw.cmd, %error, "message decode failed");
                    if self.is_live_inventory_command(raw.cmd) {
                        self.live_tracker.note_decode_error(error.to_string());
                    }
                }
            }
        }
    }

    fn extract(&mut self, msg: &Message) -> Result<(), String> {
        if let Some(event) = InventoryEvent::decode(msg, self.pair)? {
            self.inventory.apply(event.clone());
            self.live_tracker.on_inventory_event(event, IdMaps::get());
        }
        Ok(())
    }

    pub fn region(&self) -> Option<&str> {
        self.capture_session.region()
    }

    // Exposed for Live Import consumers (#36) and verified in unit tests.
    #[allow(dead_code)]
    pub fn account(&self) -> Option<&AccountIdentity> {
        self.capture_session.account()
    }

    #[allow(dead_code)]
    pub fn live_health(&self) -> &LiveHealth {
        self.live_tracker.health()
    }

    #[allow(dead_code)]
    pub fn last_good_inventory(&self) -> Option<&ValidatedInventory> {
        self.live_tracker.last_good()
    }

    #[allow(dead_code)]
    pub fn drain_live_events(&mut self) -> Vec<LiveEvent> {
        self.live_tracker.drain_events()
    }

    #[allow(dead_code)]
    pub fn note_capture_loss(&mut self, detail: impl Into<String>) {
        self.live_tracker.note_capture_loss(detail);
    }

    pub fn capture_session_number(&self) -> u64 {
        self.capture_session.session_number()
    }

    pub fn inventory(&self) -> &Inventory {
        &self.inventory
    }

    pub fn complete(&self) -> bool {
        self.inventory.complete()
    }

    fn stage(&self) -> CaptureStage {
        if self.complete() {
            CaptureStage::Complete
        } else {
            match self.capture_session.phase() {
                Phase::Ready => CaptureStage::CollectingInventory,
                Phase::RecoveringKey => CaptureStage::RecoveringKey,
                Phase::WaitingForLogin if self.stats.datagrams > 0 => CaptureStage::WaitingForLogin,
                Phase::WaitingForLogin => CaptureStage::WaitingForTraffic,
            }
        }
    }

    pub fn snapshot(&self) -> CaptureSnapshot {
        CaptureSnapshot {
            stage: self.stage(),
            sections: self.inventory.coverage(),
        }
    }

    /// Log where the capture stands. Metadata only: no account IDs, payloads,
    /// or session keys.
    pub fn log_diagnostics(&self) {
        tracing::info!("capture: {}", self.progress());
        tracing::info!("KCP: {}", self.reassembly_summary());
        tracing::info!(
            "received command IDs (id:count): {}",
            self.command_summary()
        );
    }

    fn command_summary(&self) -> String {
        let mut commands: Vec<_> = self.stats.incoming_commands.iter().collect();
        commands.sort_by_key(|(cmd, count)| (std::cmp::Reverse(**count), **cmd));
        commands
            .into_iter()
            .take(12)
            .map(|(cmd, count)| format!("{cmd}:{count}"))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The stage in words, refined by what the lower layers have seen so far.
    fn progress(&self) -> String {
        let waiting_for_fragments = self
            .capture_session
            .active_connection()
            .is_some_and(|connection| self.kcp.buffered(connection, Direction::Incoming) > 0);
        let stage = match self.stage() {
            CaptureStage::Starting | CaptureStage::WaitingForTraffic => "waiting for game traffic",
            CaptureStage::WaitingForLogin if self.stats.kcp_messages == 0 => {
                "waiting for complete game messages"
            }
            CaptureStage::WaitingForLogin if self.stats.framed_messages == 0 => {
                "game messages received but framing is not recognized"
            }
            CaptureStage::WaitingForLogin => {
                "login not decoded; waiting for handshake or checking protocol compatibility"
            }
            CaptureStage::RecoveringKey => "login received; recovering session key",
            CaptureStage::CollectingInventory if waiting_for_fragments => {
                "session ready; waiting for missing incoming KCP fragments"
            }
            CaptureStage::CollectingInventory => "session ready; collecting inventory",
            CaptureStage::Complete => "all inventory sections received",
        };
        format!(
            "{} game datagrams / {} KCP messages / {} frames / {} decoded / {} decode failures; {}; {stage}",
            self.stats.datagrams,
            self.stats.kcp_messages,
            self.stats.framed_messages,
            self.stats.decoded_messages,
            self.stats.failed_decodes,
            self.inventory.counts(),
        )
    }

    fn reassembly_summary(&self) -> String {
        let diagnostics = self.kcp.diagnostics();
        format!(
            "{} incoming / {} outgoing messages; {} incoming / {} outgoing fragments buffered; {} capture gaps recovered / {} incomplete fragments discarded",
            self.stats.incoming_messages,
            self.stats.outgoing_messages,
            diagnostics.buffered_incoming,
            diagnostics.buffered_outgoing,
            diagnostics.recovered_gaps,
            diagnostics.discarded_fragments,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::IdMaps;
    use crate::testutil::fixture;

    fn counts(pipeline: &Pipeline) -> (usize, usize, usize) {
        let counts = pipeline.inventory().counts();
        (counts.discs, counts.agents, counts.wengines)
    }

    fn export(pipeline: &Pipeline) -> serde_json::Value {
        let (export, report) =
            crate::export::build_zood(pipeline.inventory(), IdMaps::get(), "fixture");
        assert!(report.messages.is_empty(), "{:?}", report.messages);
        serde_json::to_value(export).unwrap()
    }

    #[test]
    fn full_auth_and_data_flow() {
        // Independent Python/.NET fixture, including the entire Ethernet ->
        // KCP -> RSA/session crypto -> nested protobuf -> ZOD export path.
        let fixture = fixture();
        let mut pipeline = Pipeline::new(CaptureSessionConfig::default());
        for (i, datagram) in fixture.datagrams.iter().enumerate() {
            // Data can arrive minutes after login; retain the handshake anchor.
            let timestamp = fixture.anchor + if i == 0 { 0 } else { 120 };
            pipeline.feed_datagram(datagram.direction, &datagram.payload, timestamp);
        }
        assert_eq!(pipeline.snapshot().stage, CaptureStage::Complete);
        assert_eq!(pipeline.region(), Some("Europe"));
        assert!(pipeline.complete());
        assert_eq!(counts(&pipeline), (1, 1, 1));
        assert_eq!(pipeline.stats.decoded_messages, 4);
        assert_eq!(pipeline.stats.failed_decodes, 0);
        assert_eq!(export(&pipeline), fixture.expected);
    }

    #[test]
    fn lost_non_inventory_segment_does_not_block_the_full_export() {
        let fixture = fixture();
        let (anchor, datagrams) = (fixture.anchor, fixture.datagrams);
        let mut pipeline = Pipeline::new(CaptureSessionConfig::default());
        pipeline.feed_datagram(datagrams[0].direction, &datagrams[0].payload, anchor);
        // Simulate one missed server segment immediately after the login.
        for datagram in &datagrams[1..] {
            let shifted = crate::kcp::testutil::with_shifted_sn(&datagram.payload, 1);
            pipeline.feed_datagram(datagram.direction, &shifted, anchor);
        }
        assert_eq!(counts(&pipeline), (0, 0, 0));
        assert!(!pipeline.complete());

        let connection = crate::kcp::testutil::connection_of(&datagrams[0].payload);
        let ack = crate::kcp::testutil::ack(connection, 0, 13);
        pipeline.feed_datagram(Direction::Outgoing, &ack, anchor);
        assert_eq!(pipeline.snapshot().stage, CaptureStage::Complete);
        assert!(pipeline.complete());
        assert_eq!(counts(&pipeline), (1, 1, 1));
        assert_eq!(pipeline.stats.incoming_messages, 4);
        assert_eq!(pipeline.stats.outgoing_messages, 0);
        assert_eq!(pipeline.stats.failed_decodes, 0);
        assert_eq!(export(&pipeline), fixture.expected);
    }

    #[test]
    fn kcp_reconnect_feeds_capture_session_and_resets_inventory() {
        let fixture = fixture();
        let mut pipeline = Pipeline::new(CaptureSessionConfig::default());
        for datagram in &fixture.datagrams {
            pipeline.feed_datagram(datagram.direction, &datagram.payload, fixture.anchor);
        }
        assert!(pipeline.complete());
        assert_eq!(pipeline.capture_session_number(), 1);

        let next_connection = ConnectionId {
            conversation: 3,
            token: 2,
        };
        let reconnect_datagrams: Vec<_> = fixture
            .datagrams
            .iter()
            .map(|d| crate::kcp::testutil::with_connection(&d.payload, next_connection))
            .collect();
        pipeline.feed_datagram(
            fixture.datagrams[0].direction,
            &reconnect_datagrams[0],
            fixture.anchor,
        );
        assert_eq!(pipeline.capture_session_number(), 2);
        assert_eq!(counts(&pipeline), (0, 0, 0));
        assert!(!pipeline.complete());
        assert_eq!(pipeline.snapshot().stage, CaptureStage::RecoveringKey);

        // A late inventory datagram from the first connection is ignored.
        pipeline.feed_datagram(
            fixture.datagrams[3].direction,
            &fixture.datagrams[3].payload,
            fixture.anchor,
        );
        assert_eq!(counts(&pipeline), (0, 0, 0));

        for (d, payload) in fixture.datagrams[1..].iter().zip(&reconnect_datagrams[1..]) {
            pipeline.feed_datagram(d.direction, payload, fixture.anchor);
        }
        assert!(pipeline.complete());
        assert_eq!(pipeline.stats.failed_decodes, 0);
        assert_eq!(export(&pipeline), fixture.expected);
    }

    #[test]
    fn wrong_region_filter_blocks_auth() {
        let fixture = fixture();
        let mut pipeline = Pipeline::new(CaptureSessionConfig {
            region_filter: Some("NonexistentRegion".into()),
            ..Default::default()
        });
        pipeline.feed_datagram(
            fixture.datagrams[0].direction,
            &fixture.datagrams[0].payload,
            fixture.anchor,
        );
        assert_eq!(pipeline.region(), None);
        assert_eq!(pipeline.capture_session_number(), 0);
        assert_eq!(pipeline.snapshot().stage, CaptureStage::WaitingForLogin);
    }

    #[test]
    fn empty_inventory_responses_still_complete_capture() {
        let mut pipeline = Pipeline::new(CaptureSessionConfig::default());
        let responses = embedded_pair().inventory();
        for cmd in [
            responses.discs.cmd,
            responses.agents.cmd,
            responses.wengines.cmd,
        ] {
            pipeline
                .extract(&Message {
                    cmd,
                    fields: vec![],
                })
                .unwrap();
        }
        assert!(pipeline.complete());
        assert_eq!(counts(&pipeline), (0, 0, 0));
        assert_eq!(pipeline.snapshot().stage, CaptureStage::Complete);
    }

    fn pipeline_with_retired_fragment(fixture: &crate::testutil::Fixture) -> Pipeline {
        let mut pipeline = Pipeline::new(CaptureSessionConfig::default());
        for datagram in &fixture.datagrams[..5] {
            pipeline.feed_datagram(datagram.direction, &datagram.payload, fixture.anchor);
        }
        assert!(
            pipeline
                .progress()
                .contains("waiting for missing incoming KCP fragments")
        );

        let next_connection = ConnectionId {
            conversation: 3,
            token: 2,
        };
        for datagram in &fixture.datagrams[..4] {
            let payload = crate::kcp::testutil::with_connection(&datagram.payload, next_connection);
            pipeline.feed_datagram(datagram.direction, &payload, fixture.anchor);
        }
        pipeline
    }

    fn assert_collecting_without_missing_fragments(pipeline: &Pipeline) {
        let progress = pipeline.progress();
        assert!(
            !progress.contains("waiting for missing incoming KCP fragments"),
            "{progress}"
        );
        assert!(
            progress.contains("session ready; collecting inventory"),
            "{progress}"
        );
    }

    #[test]
    fn retired_connection_fragments_do_not_report_waiting_for_fragments() {
        let fixture = fixture();
        let pipeline = pipeline_with_retired_fragment(&fixture);
        assert_eq!(pipeline.kcp.diagnostics().buffered_incoming, 0);
        assert_eq!(pipeline.snapshot().stage, CaptureStage::CollectingInventory);
        assert_collecting_without_missing_fragments(&pipeline);
    }

    #[test]
    fn late_fragment_from_retired_connection_does_not_report_waiting_for_fragments() {
        let fixture = fixture();
        let mut pipeline = pipeline_with_retired_fragment(&fixture);

        // A late incomplete fragment from the retired connection arrives after replacement.
        let late_fragment =
            crate::kcp::testutil::with_shifted_sn(&fixture.datagrams[4].payload, 10);
        pipeline.feed_datagram(
            fixture.datagrams[4].direction,
            &late_fragment,
            fixture.anchor,
        );
        assert!(pipeline.kcp.diagnostics().buffered_incoming > 0);
        assert_collecting_without_missing_fragments(&pipeline);
    }

    struct LiveSessionBuilder {
        pair: &'static ProtocolPair,
        conn: ConnectionId,
        region: &'static str,
        server_key: u64,
        anchor: i64,
        session_pad: [u8; crate::crypto::mt64::PAD_SIZE],
        next_sn: u32,
    }

    impl LiveSessionBuilder {
        fn new(conn: ConnectionId, region: &'static str, server_key: u64, anchor: i64) -> Self {
            let client_key = crate::crypto::crandom::client_rand_key(
                crate::crypto::crandom::seed_from_unix_seconds(anchor),
            );
            let session_pad = crate::crypto::mt64::generate_pad(server_key ^ client_key, true);
            Self {
                pair: embedded_pair(),
                conn,
                region,
                server_key,
                anchor,
                session_pad,
                next_sn: 1,
            }
        }

        fn frame_kcp(&mut self, cmd: u16, body: Vec<u8>) -> Vec<u8> {
            let mut framed = Vec::with_capacity(wire::HEADER_SIZE + body.len());
            framed.extend_from_slice(b"ZZZ!");
            framed.extend_from_slice(&cmd.to_be_bytes());
            framed.extend_from_slice(&0u16.to_be_bytes());
            framed.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
            framed.extend_from_slice(&body);
            let sn = self.next_sn;
            self.next_sn += 1;
            crate::kcp::testutil::push(self.conn, sn, 0, &framed)
        }

        fn login(&mut self, uid: Option<u32>, status: Option<i32>) -> Vec<u8> {
            let body =
                crate::testutil::login_body_with_account(self.region, self.server_key, uid, status);
            self.frame_kcp(self.pair.login_command(), body)
        }

        fn encode_session_msg(&mut self, cmd: u16, plain: &[crate::proto::UfsField]) -> Vec<u8> {
            let schema = self.pair.schema_by_cmd(cmd).unwrap();
            let raw_bytes = crate::proto::serialize(plain);
            let mut xored = apply_xor_encode(self.pair, schema, &raw_bytes);
            crate::crypto::mt64::xor_with_pad(&mut xored, &self.session_pad);
            self.frame_kcp(cmd, xored)
        }

        fn dummy_probe(&mut self) -> Vec<u8> {
            let (_, body, _) = crate::testutil::session_body(self.server_key, self.anchor);
            self.frame_kcp(9999, body)
        }

        fn wengines_rsp(&mut self, weapons: &[(u32, u32, u32)]) -> Vec<u8> {
            let w = &self.pair.inventory().wengines;
            let fields: Vec<_> = weapons
                .iter()
                .map(|&(uid, id, level)| crate::proto::UfsField {
                    number: w.items_field,
                    value: crate::proto::FieldValue::Message(vec![
                        varint(w.layout.uid, uid),
                        varint(w.layout.id, id),
                        varint(w.layout.level, level),
                        varint(w.layout.phase, 1),
                        varint(w.layout.modification, 5),
                    ]),
                })
                .collect();
            self.encode_session_msg(w.cmd, &fields)
        }

        fn discs_rsp(&mut self, discs: &[(u32, u32, u32)]) -> Vec<u8> {
            let d = &self.pair.inventory().discs;
            let fields: Vec<_> = discs
                .iter()
                .map(|&(uid, id, level)| crate::proto::UfsField {
                    number: d.items_field,
                    value: crate::proto::FieldValue::Message(disc_ufs(d, uid, id, level)),
                })
                .collect();
            self.encode_session_msg(d.cmd, &fields)
        }

        fn agents_rsp(&mut self, agents: &[(u32, u32, u32, &[u32])]) -> Vec<u8> {
            let a = &self.pair.inventory().agents;
            let fields: Vec<_> = agents
                .iter()
                .map(|&(id, level, weapon_uid, discs)| crate::proto::UfsField {
                    number: a.items_field,
                    value: crate::proto::FieldValue::Message(agent_ufs(
                        a, id, level, weapon_uid, discs,
                    )),
                })
                .collect();
            self.encode_session_msg(a.cmd, &fields)
        }

        fn player_sync(
            &mut self,
            discs: &[(u32, u32, u32)],
            wengines: &[(u32, u32, u32)],
            agents: &[(u32, u32, u32, &[u32])],
        ) -> Vec<u8> {
            let sync = self.pair.player_sync().unwrap();
            let d = &self.pair.inventory().discs;
            let w = &self.pair.inventory().wengines;
            let a = &self.pair.inventory().agents;
            let mut fields = Vec::new();
            if !discs.is_empty() || !wengines.is_empty() {
                let mut bag = Vec::new();
                for &(uid, id, level) in discs {
                    bag.push(crate::proto::UfsField {
                        number: sync.discs_field,
                        value: crate::proto::FieldValue::Message(disc_ufs(d, uid, id, level)),
                    });
                }
                for &(uid, id, level) in wengines {
                    bag.push(crate::proto::UfsField {
                        number: sync.wengines_field,
                        value: crate::proto::FieldValue::Message(vec![
                            varint(w.layout.uid, uid),
                            varint(w.layout.id, id),
                            varint(w.layout.level, level),
                            varint(w.layout.phase, 1),
                            varint(w.layout.modification, 0),
                        ]),
                    });
                }
                fields.push(crate::proto::UfsField {
                    number: sync.bag_field,
                    value: crate::proto::FieldValue::Message(bag),
                });
            }
            if !agents.is_empty() {
                let mut container = Vec::new();
                for &(id, level, weapon_uid, equip_discs) in agents {
                    container.push(crate::proto::UfsField {
                        number: sync.agents_field,
                        value: crate::proto::FieldValue::Message(agent_ufs(
                            a,
                            id,
                            level,
                            weapon_uid,
                            equip_discs,
                        )),
                    });
                }
                fields.push(crate::proto::UfsField {
                    number: sync.agents_container_field,
                    value: crate::proto::FieldValue::Message(container),
                });
            }
            self.encode_session_msg(sync.cmd, &fields)
        }
    }

    fn varint(number: u32, value: u32) -> crate::proto::UfsField {
        crate::proto::UfsField {
            number,
            value: crate::proto::FieldValue::Varint(u64::from(value)),
        }
    }

    fn disc_ufs(
        d: &protocol_pair::InventoryResponse<protocol_pair::DiscLayout>,
        uid: u32,
        id: u32,
        level: u32,
    ) -> Vec<crate::proto::UfsField> {
        let main_stat = match id % 10 {
            2 => 12103,
            3 => 13103,
            _ => 11103,
        };
        let mut out = vec![
            varint(d.layout.uid, uid),
            varint(d.layout.id, id),
            varint(d.layout.level, level),
            crate::proto::UfsField {
                number: d.layout.main_stat,
                value: crate::proto::FieldValue::Message(vec![
                    varint(d.layout.stat.key, main_stat),
                    varint(d.layout.stat.add_value, 0),
                ]),
            },
        ];
        for (idx, key) in [20103, 21103, 12102, 13102].into_iter().enumerate() {
            if level == 0 && idx == 3 {
                break;
            }
            let rolls = if idx == 0 && level >= 6 {
                1 + level / 3
            } else {
                1
            };
            out.push(crate::proto::UfsField {
                number: d.layout.sub_stats,
                value: crate::proto::FieldValue::Message(vec![
                    varint(d.layout.stat.key, key),
                    varint(d.layout.stat.add_value, rolls),
                ]),
            });
        }
        out
    }

    fn agent_ufs(
        a: &protocol_pair::InventoryResponse<protocol_pair::AgentLayout>,
        id: u32,
        level: u32,
        weapon_uid: u32,
        discs: &[u32],
    ) -> Vec<crate::proto::UfsField> {
        let mut out = vec![
            varint(a.layout.id, id),
            varint(a.layout.level, level),
            varint(a.layout.promotion, 6),
            varint(a.layout.weapon_uid, weapon_uid),
            varint(a.layout.mindscape, 0),
        ];
        for skill_type in [0, 1, 2, 3, 5, 6] {
            out.push(crate::proto::UfsField {
                number: a.layout.skills,
                value: crate::proto::FieldValue::Message(vec![
                    varint(a.layout.skill.skill_type, skill_type),
                    varint(a.layout.skill.level, 1),
                ]),
            });
        }
        for &uid in discs {
            out.push(crate::proto::UfsField {
                number: a.layout.dressed_equips,
                value: crate::proto::FieldValue::Message(vec![varint(
                    a.layout.dressed_equip.uid,
                    uid,
                )]),
            });
        }
        out
    }

    fn apply_xor_encode(
        pair: &ProtocolPair,
        schema: &protocol_pair::MessageSchema,
        bytes: &[u8],
    ) -> Vec<u8> {
        // apply_xor is self-inverse on scalars and recursively encodes nested messages.
        let mut fields = crate::proto::parse_strict(bytes).unwrap();
        fn encode_fields(
            fields: &mut [crate::proto::UfsField],
            pair: &ProtocolPair,
            schema: &protocol_pair::MessageSchema,
        ) {
            for f in fields.iter_mut() {
                let Some(nf) = schema.field(f.number) else {
                    continue;
                };
                if nf.is_message() {
                    if let crate::proto::FieldValue::Bytes(raw) = &f.value {
                        let nested_schema = pair.schema_by_name(&nf.ty).unwrap();
                        let mut nested = crate::proto::parse_strict(raw).unwrap();
                        encode_fields(&mut nested, pair, nested_schema);
                        f.value = crate::proto::FieldValue::Bytes(crate::proto::serialize(&nested));
                    }
                } else if let Some(x) = nf.xor_value
                    && let crate::proto::FieldValue::Varint(v) = &mut f.value
                {
                    *v ^= u64::from(x);
                }
            }
        }
        encode_fields(&mut fields, pair, schema);
        crate::proto::serialize(&fields)
    }

    #[test]
    fn live_import_streams_verified_snapshot_deltas_and_ignores_repeats() {
        use crate::crypto::session::{AccountIdentity, VerifiedAccount};
        use crate::inventory::{LiveEvent, LiveHealth};

        let anchor = 1_750_000_000;
        let conn = ConnectionId {
            conversation: 10,
            token: 1,
        };
        let mut builder = LiveSessionBuilder::new(conn, "Europe", 0x1234_5678_9ABC_DEF0, anchor);
        let mut pipeline = Pipeline::new(CaptureSessionConfig::default());
        assert_eq!(pipeline.live_health(), &LiveHealth::WaitingForLogin);
        assert_eq!(pipeline.account(), None);
        assert_eq!(pipeline.last_good_inventory(), None);
        assert!(pipeline.drain_live_events().is_empty());

        let login = builder.login(Some(100042), Some(0));
        pipeline.feed_datagram(Direction::Incoming, &login, anchor);
        assert_eq!(
            pipeline.account(),
            Some(&AccountIdentity::Verified(VerifiedAccount {
                region: "Europe".into(),
                uid: 100042,
            }))
        );
        assert_eq!(pipeline.live_health(), &LiveHealth::RecoveringKey);

        let probe = builder.dummy_probe();
        pipeline.feed_datagram(Direction::Incoming, &probe, anchor);
        assert_eq!(pipeline.live_health(), &LiveHealth::CollectingInventory);

        let weps = builder.wengines_rsp(&[(55, 12001, 50)]);
        let discs = builder.discs_rsp(&[(100, 31041, 0), (101, 31041, 0)]);
        let agents = builder.agents_rsp(&[(1021, 50, 55, &[100]), (1011, 50, 0, &[])]);
        pipeline.feed_datagram(Direction::Incoming, &weps, anchor);
        pipeline.feed_datagram(Direction::Incoming, &discs, anchor);
        assert_eq!(pipeline.last_good_inventory(), None);
        pipeline.feed_datagram(Direction::Incoming, &agents, anchor);

        assert_eq!(pipeline.live_health(), &LiveHealth::Live);
        let first_good = pipeline.last_good_inventory().unwrap().clone();
        assert_eq!(first_good.discs.len(), 2);
        assert_eq!(first_good.discs[&100].location, "Nekomata");
        assert_eq!(first_good.discs[&101].location, "");
        assert_eq!(first_good.wengines[&55].location, "Nekomata");

        let events = pipeline.drain_live_events();
        assert!(matches!(
            events.last(),
            Some(LiveEvent::Snapshot {
                capture_session: 1,
                ..
            })
        ));

        // Partial PlayerSyncScNotify: add disc 102, swap disc 100 from Nekomata to Anby, unequip wengine 55.
        let sync = builder.player_sync(
            &[(102, 31042, 3)],
            &[],
            &[(1021, 50, 0, &[]), (1011, 51, 0, &[100])],
        );
        pipeline.feed_datagram(Direction::Incoming, &sync, anchor);
        let events = pipeline.drain_live_events();
        assert_eq!(events.len(), 1);
        let LiveEvent::Delta {
            capture_session: 1,
            delta,
        } = &events[0]
        else {
            panic!("expected Delta, got {events:?}");
        };
        assert_eq!(delta.upserted_discs.len(), 2); // 100 moved to Anby, 102 added
        assert_eq!(delta.upserted_wengines.len(), 1); // 55 unequipped
        assert_eq!(delta.upserted_wengines[0].location, "");
        assert_eq!(delta.upserted_agents.len(), 1); // Anby leveled 50 -> 51
        assert!(delta.removed_discs.is_empty()); // Omission of 101 is NOT deletion!
        assert_eq!(pipeline.last_good_inventory().unwrap().discs.len(), 3);

        // Repeating the identical PlayerSyncScNotify produces no Delta.
        pipeline.feed_datagram(Direction::Incoming, &sync, anchor);
        assert!(pipeline.drain_live_events().is_empty());
    }

    #[test]
    fn kcp_gap_and_validation_error_retain_last_good_mark_out_of_date_and_recover_on_full_sections()
    {
        use crate::inventory::{LiveEvent, LiveHealth, OutOfDateReason};

        let anchor = 1_750_000_000;
        let conn1 = ConnectionId {
            conversation: 10,
            token: 1,
        };
        let mut b1 = LiveSessionBuilder::new(conn1, "Europe", 0x1111_2222_3333_4444, anchor);
        let mut pipeline = Pipeline::new(CaptureSessionConfig::default());

        for pkt in [
            b1.login(Some(777), Some(0)),
            b1.dummy_probe(),
            b1.wengines_rsp(&[(55, 12001, 50)]),
            b1.discs_rsp(&[(100, 31041, 0)]),
            b1.agents_rsp(&[(1021, 50, 55, &[100])]),
        ] {
            pipeline.feed_datagram(Direction::Incoming, &pkt, anchor);
        }
        assert_eq!(pipeline.live_health(), &LiveHealth::Live);
        let saved_good = pipeline.last_good_inventory().unwrap().clone();
        pipeline.drain_live_events();

        // Simulate an active-connection incoming KCP gap before a PlayerSyncScNotify.
        b1.next_sn += 1; // skip one sequence number
        let post_gap_sync = b1.player_sync(&[(101, 31042, 0)], &[], &[]);
        pipeline.feed_datagram(Direction::Incoming, &post_gap_sync, anchor);
        let ack = crate::kcp::testutil::ack(conn1, 0, b1.next_sn);
        pipeline.feed_datagram(Direction::Outgoing, &ack, anchor);

        assert!(matches!(
            pipeline.live_health(),
            LiveHealth::OutOfDate {
                reason: OutOfDateReason::CaptureLoss,
                requires_new_login: true,
                ..
            }
        ));
        assert_eq!(pipeline.last_good_inventory(), Some(&saved_good));
        let events = pipeline.drain_live_events();
        assert!(!events.iter().any(|e| matches!(e, LiveEvent::Delta { .. })));

        // Re-sending only 2 of 3 full sections stays OutOfDate and suspends publication.
        let p1 = b1.wengines_rsp(&[(55, 12001, 60)]);
        let p2 = b1.discs_rsp(&[(100, 31041, 0), (101, 31042, 0)]);
        pipeline.feed_datagram(Direction::Incoming, &p1, anchor);
        pipeline.feed_datagram(Direction::Incoming, &p2, anchor);
        assert!(matches!(
            pipeline.live_health(),
            LiveHealth::OutOfDate { .. }
        ));
        assert_eq!(pipeline.last_good_inventory(), Some(&saved_good));
        assert!(pipeline.drain_live_events().is_empty());

        // Third full section completes recovery -> Live + fresh Snapshot!
        let p3 = b1.agents_rsp(&[(1021, 55, 55, &[100])]);
        pipeline.feed_datagram(Direction::Incoming, &p3, anchor);
        assert_eq!(pipeline.live_health(), &LiveHealth::Live);
        assert_eq!(pipeline.last_good_inventory().unwrap().discs.len(), 2);
        let recovery_events = pipeline.drain_live_events();
        assert!(matches!(
            recovery_events.as_slice(),
            [
                LiveEvent::StatusChanged {
                    health: LiveHealth::Live,
                    ..
                },
                LiveEvent::Snapshot { .. }
            ]
        ));

        // Validation error (missing equipped disc 999) marks OutOfDate and retains last_good.
        let prev_before_err = pipeline.last_good_inventory().unwrap().clone();
        let bad_sync = b1.player_sync(&[], &[], &[(1021, 55, 55, &[999])]);
        pipeline.feed_datagram(Direction::Incoming, &bad_sync, anchor);
        assert!(matches!(
            pipeline.live_health(),
            LiveHealth::OutOfDate {
                reason: OutOfDateReason::ValidationError,
                requires_new_login: true,
                ..
            }
        ));
        assert_eq!(pipeline.last_good_inventory(), Some(&prev_before_err));

        // New login on a new connection clears last_good and retires conn1.
        let conn2 = ConnectionId {
            conversation: 20,
            token: 2,
        };
        let mut b2 = LiveSessionBuilder::new(conn2, "Asia", 0x5555_6666_7777_8888, anchor);
        let login2 = b2.login(Some(888), Some(0));
        pipeline.feed_datagram(Direction::Incoming, &login2, anchor);
        assert_eq!(pipeline.last_good_inventory(), None);
        assert_eq!(pipeline.live_health(), &LiveHealth::RecoveringKey);

        // Late traffic from retired conn1 is ignored.
        let late_from_conn1 = b1.agents_rsp(&[(1021, 55, 55, &[100])]);
        pipeline.feed_datagram(Direction::Incoming, &late_from_conn1, anchor);
        assert_eq!(pipeline.live_health(), &LiveHealth::RecoveringKey);
        assert_eq!(pipeline.last_good_inventory(), None);

        // New verified session completes, then note_capture_loss and duplicate section UID also mark OutOfDate while retaining last_good.
        for pkt in [
            b2.dummy_probe(),
            b2.wengines_rsp(&[(66, 12001, 55)]),
            b2.discs_rsp(&[(200, 31041, 0)]),
            b2.agents_rsp(&[(1021, 55, 66, &[200])]),
        ] {
            pipeline.feed_datagram(Direction::Incoming, &pkt, anchor);
        }
        assert_eq!(pipeline.live_health(), &LiveHealth::Live);
        let good_b2 = pipeline.last_good_inventory().unwrap().clone();

        pipeline.note_capture_loss("pktmon dropped buffer");
        assert!(matches!(
            pipeline.live_health(),
            LiveHealth::OutOfDate {
                reason: OutOfDateReason::CaptureLoss,
                detail,
                requires_new_login: true,
            } if detail == "pktmon dropped buffer"
        ));
        assert_eq!(pipeline.last_good_inventory(), Some(&good_b2));

        // Recover again, then send a duplicate UID inside a single section response.
        for pkt in [
            b2.wengines_rsp(&[(66, 12001, 55)]),
            b2.discs_rsp(&[(200, 31041, 0)]),
            b2.agents_rsp(&[(1021, 55, 66, &[200])]),
        ] {
            pipeline.feed_datagram(Direction::Incoming, &pkt, anchor);
        }
        assert_eq!(pipeline.live_health(), &LiveHealth::Live);
        let dup_discs = b2.discs_rsp(&[(200, 31041, 0), (200, 31041, 0)]);
        pipeline.feed_datagram(Direction::Incoming, &dup_discs, anchor);
        assert!(matches!(
            pipeline.live_health(),
            LiveHealth::OutOfDate {
                reason: OutOfDateReason::DecodeError,
                requires_new_login: true,
                ..
            }
        ));
        assert_eq!(pipeline.last_good_inventory(), Some(&good_b2));
    }

    #[test]
    fn fixture_unverifiable_login_preserves_file_export_and_never_publishes_live_snapshot() {
        use crate::inventory::LiveHealth;

        let fixture = fixture();
        let mut pipeline = Pipeline::new(CaptureSessionConfig::default());
        for datagram in &fixture.datagrams {
            pipeline.feed_datagram(datagram.direction, &datagram.payload, fixture.anchor);
        }
        assert!(pipeline.complete());
        assert_eq!(export(&pipeline), fixture.expected);
        assert_eq!(pipeline.live_health(), &LiveHealth::UnverifiableAccount);
        assert_eq!(pipeline.last_good_inventory(), None);
        assert!(
            pipeline
                .drain_live_events()
                .iter()
                .all(|e| matches!(e, crate::inventory::LiveEvent::StatusChanged { .. }))
        );
    }
}
