//! The decode pipeline: datagrams -> KCP reassembly -> message framing ->
//! capture session -> protobuf extraction.

mod capture_session;

use crate::assets::Datamine;
use crate::frame::Direction;
use crate::inventory::{Inventory, InventoryEvent, PerSection};
use crate::kcp::{ConnectionId, KcpStreams};
use crate::proto::Protocol;
use crate::wire::{self, Message, RawFrame};
use capture_session::{CaptureSession, FrameOutcome, Phase};
pub use capture_session::{CaptureSessionConfig, DEFAULT_BRUTE_WINDOW};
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
    proto: &'static Protocol,
    datamine: &'static Datamine,
    inventory: Inventory,
    pub stats: Stats,
}

impl Pipeline {
    #[must_use]
    pub fn new(config: CaptureSessionConfig) -> Self {
        Self {
            capture_session: CaptureSession::new(config),
            kcp: KcpStreams::new(),
            proto: Protocol::get(),
            datamine: Datamine::get(),
            inventory: Inventory::default(),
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
            FrameOutcome::Login(new_session) => {
                self.stats.decoded_messages += 1;
                if let Some(event) = new_session {
                    if let Some(retired) = event.retired_connection {
                        self.kcp.forget(retired);
                    }
                    self.inventory = Inventory::default();
                    tracing::info!(
                        "auth: region={}; capture session {}",
                        event.region,
                        event.number
                    );
                }
            }
            FrameOutcome::Frames(frames) => {
                for raw in frames {
                    self.decode(&raw);
                }
            }
        }
    }

    fn decode(&mut self, raw: &RawFrame) {
        if let Some(pad) = self.capture_session.session_pad() {
            match wire::decode_frame(raw, pad, self.proto) {
                Ok(Some(msg)) => {
                    self.stats.decoded_messages += 1;
                    if let Err(error) = self.extract(&msg) {
                        self.stats.failed_decodes += 1;
                        tracing::warn!("inventory rejected: {error}");
                    }
                }
                Ok(None) => self.stats.decoded_messages += 1,
                Err(error) => {
                    self.stats.failed_decodes += 1;
                    tracing::debug!(command = raw.cmd, %error, "message decode failed");
                }
            }
        }
    }

    fn extract(&mut self, msg: &Message) -> Result<(), String> {
        if let Some(event) = InventoryEvent::decode(msg, self.datamine, self.proto)? {
            self.inventory.apply(event);
        }
        Ok(())
    }

    pub fn region(&self) -> Option<&str> {
        self.capture_session.region()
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
        let dm = Datamine::get();
        for cmd in [
            dm.cmd_get_equip_data_sc_rsp,
            dm.cmd_get_avatar_data_sc_rsp,
            dm.cmd_get_weapon_data_sc_rsp,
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

    #[test]
    fn retired_connection_fragments_do_not_report_waiting_for_fragments() {
        let fixture = fixture();
        let pipeline = pipeline_with_retired_fragment(&fixture);
        assert_eq!(pipeline.kcp.diagnostics().buffered_incoming, 0);
        assert_eq!(pipeline.snapshot().stage, CaptureStage::CollectingInventory);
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
}
