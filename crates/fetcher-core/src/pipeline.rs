//! The decode pipeline: datagrams -> KCP reassembly -> message framing ->
//! capture session -> protobuf extraction.

mod capture_session;

use crate::account_data::{self, AccountData};
use crate::assets::{IdMaps, embedded_pair};
use crate::export::Breakdown;
use crate::frame::Direction;
use crate::inventory::{
    Inventory, InventoryEvent, LiveEvent, LiveHealth, LiveTracker, PerSection, Section,
};
use crate::kcp::{ConnectionId, KcpEvent, KcpStreams};
use crate::pull_history::{self, AccessKey, Pull};
use crate::saved_pulls::SavedPulls;
use crate::wire::{self, Message, RawFrame};
use capture_session::{CaptureSession, FrameOutcome, Phase};
pub use capture_session::{CaptureSessionConfig, DEFAULT_BRUTE_WINDOW};
use protocol_pair::ProtocolPair;
use std::collections::BTreeMap;
use std::sync::Arc;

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

/// Live Import connection and session status attached to a snapshot when active.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveSnapshot {
    pub endpoint: String,
    pub health: LiveHealth,
    pub active_origin: Option<String>,
    pub standby_clients: usize,
    pub published_seq: u64,
    pub has_backup_candidate: bool,
}

/// A small, account-free snapshot for the desktop status. No log parsing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CaptureSnapshot {
    pub capture_session: u64,
    pub stage: CaptureStage,
    /// Item count per section; `None` until that section's response arrives.
    pub sections: PerSection<Option<usize>>,
    /// What the items and pulls received so far are made of.
    pub breakdown: Breakdown,
    pub live: Option<LiveSnapshot>,
    /// `None` unless the player asked for the pull history.
    pub pull_history: Option<pull_history::Status>,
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
    /// A loss that a login still waiting to be decoded must hear of.
    loss_while_starting: Option<String>,
    pair: &'static ProtocolPair,
    inventory: Inventory,
    account_data: AccountData,
    /// Whether to look for the history page's key at all.
    wants_history: bool,
    history_key: Option<AccessKey>,
    saved_pulls: Option<Arc<SavedPulls>>,
    live_tracker: Option<LiveTracker>,
    pub stats: Stats,
}

impl Pipeline {
    #[must_use]
    pub fn new(config: CaptureSessionConfig, live_import: bool) -> Self {
        Self {
            capture_session: CaptureSession::new(config),
            kcp: KcpStreams::new(),
            loss_while_starting: None,
            pair: embedded_pair(),
            inventory: Inventory::default(),
            account_data: AccountData::default(),
            wants_history: false,
            history_key: None,
            saved_pulls: None,
            live_tracker: live_import.then(LiveTracker::default),
            stats: Stats::default(),
        }
    }

    /// Feed one UDP datagram (raw bytes after the UDP header).
    pub fn feed_datagram(&mut self, direction: Direction, payload: &[u8], arrival_unix: i64) {
        self.stats.datagrams += 1;
        let events = self.kcp.receive(payload, direction, arrival_unix);
        self.process_events(events);
    }

    pub fn poll_pending(&mut self, now: std::time::Instant) {
        let events = self.kcp.drain(now);
        self.process_events(events);
    }

    /// No more datagrams can arrive. Resolve acknowledged gaps before
    /// publishing the last status and selecting a backup, without sleeping.
    pub fn finish_pending(&mut self) {
        self.poll_pending(std::time::Instant::now() + crate::kcp::START_WINDOW);
    }

    fn process_events(&mut self, events: Vec<KcpEvent>) {
        for event in events {
            match event {
                KcpEvent::Message {
                    connection,
                    direction,
                    payload,
                    arrival,
                } => {
                    self.stats.kcp_messages += 1;
                    match direction {
                        Direction::Incoming => self.stats.incoming_messages += 1,
                        Direction::Outgoing => self.stats.outgoing_messages += 1,
                    }
                    self.process_message(connection, &payload, direction, arrival);
                }
                KcpEvent::Gap {
                    connection,
                    direction: Direction::Incoming,
                    interrupted,
                } if self.capture_session.active_connection() == Some(connection) => {
                    let cmd = interrupted
                        .and_then(|(first, remaining)| wire::fragmented_command(&first, remaining));
                    if let Some(cmd) = cmd
                        && cmd != self.pair.login_command()
                        && !self.is_live_inventory_command(cmd)
                    {
                        if self.live_tracker.is_some() {
                            tracing::info!(
                                "KCP gap confined to non-inventory command {cmd}; continuing Live Import"
                            );
                        }
                        continue;
                    }
                    self.note_capture_loss("incoming KCP capture gap on active connection");
                }
                KcpEvent::Gap { .. } => {}
            }
        }
        if !self.kcp.is_starting()
            && let Some(loss) = self.loss_while_starting.take()
        {
            self.note_capture_loss(loss);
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
            FrameOutcome::Login(started) => {
                self.stats.decoded_messages += 1;
                if let Some(started) = started {
                    if let Some(retired) = started.retired_connection {
                        self.kcp.forget(retired);
                    }
                    self.kcp.protect(connection);
                    self.inventory = Inventory::default();
                    self.account_data = AccountData::default();
                    self.history_key = None;
                    if let Some(tracker) = &mut self.live_tracker {
                        tracker.on_login(started.number, started.account);
                    }
                    tracing::info!(
                        "auth: region={}; capture session {}",
                        started.region,
                        started.number
                    );
                }
            }
            FrameOutcome::Frames(frames) => {
                if let Some(tracker) = &mut self.live_tracker
                    && self.capture_session.session_pad().is_some()
                {
                    tracker.on_key_ready();
                }
                for raw in frames {
                    self.decode(&raw, arrival_unix);
                }
            }
        }
    }

    fn is_live_inventory_command(&self, cmd: u16) -> bool {
        Section::of_command(cmd, self.pair.inventory()).is_some()
            || self.pair.player_sync().is_some_and(|sync| sync.cmd == cmd)
    }

    fn decode(&mut self, raw: &RawFrame, arrival_unix: i64) {
        if let Some(pad) = self.capture_session.session_pad() {
            match wire::decode_frame(raw, pad, self.pair) {
                Ok(Some(msg)) => {
                    self.stats.decoded_messages += 1;
                    // Never a decode failure or a warning in the window: the
                    // gear is unaffected and the player cannot act on it.
                    for error in self.account_data.observe(&msg, self.pair, arrival_unix) {
                        tracing::info!("account data in command {} skipped: {error}", msg.cmd);
                    }
                    if self.wants_history {
                        match pull_history::read_key(&msg, self.pair) {
                            Ok(Some(key)) => self.history_key = Some(key),
                            Ok(None) => {}
                            Err(error) => tracing::warn!(
                                "Search History opened, but its key can’t be read: {error}"
                            ),
                        }
                    }
                    if let Err(error) = self.extract(&msg) {
                        self.stats.failed_decodes += 1;
                        tracing::warn!("inventory rejected: {error}");
                        if let Some(tracker) = &mut self.live_tracker {
                            tracker.note_decode_error(error);
                        }
                    }
                }
                Ok(None) => self.stats.decoded_messages += 1,
                Err(error) => {
                    self.stats.failed_decodes += 1;
                    tracing::debug!(command = raw.cmd, %error, "message decode failed");
                    if self.is_live_inventory_command(raw.cmd)
                        && let Some(tracker) = &mut self.live_tracker
                    {
                        tracker.note_decode_error(error.to_string());
                    }
                }
            }
        }
    }

    fn extract(&mut self, msg: &Message) -> Result<(), String> {
        if let Some(event) = InventoryEvent::decode(msg, self.pair)? {
            if let Some(tracker) = &mut self.live_tracker {
                tracker.on_inventory_event(event.clone(), IdMaps::get());
            }
            self.inventory.apply(event);
        }
        Ok(())
    }

    pub fn region(&self) -> Option<&str> {
        self.capture_session.region()
    }

    #[cfg(test)]
    pub fn account(&self) -> Option<&crate::crypto::session::AccountIdentity> {
        self.capture_session.account()
    }

    pub fn live_tracker(&self) -> Option<&LiveTracker> {
        self.live_tracker.as_ref()
    }

    pub fn drain_live_events(&mut self) -> Vec<LiveEvent> {
        self.live_tracker
            .as_mut()
            .map(LiveTracker::drain_events)
            .unwrap_or_default()
    }

    pub fn account_data(&self) -> &AccountData {
        &self.account_data
    }

    pub fn export_account_data(&self) -> Option<account_data::Export> {
        self.account_data.export(self.saved_pulls.as_deref())
    }

    /// Differs whenever `export_account_data` may.
    pub fn account_data_version(&self) -> (u64, u64) {
        (self.capture_session_number(), self.account_data.revision())
    }

    /// Carry over the pulls of the export this run will replace.
    pub fn continue_from(&mut self, saved: Option<SavedPulls>) {
        self.saved_pulls = saved.map(Arc::new);
    }

    pub fn saved_pulls(&self) -> Option<&Arc<SavedPulls>> {
        self.saved_pulls.as_ref()
    }

    /// Look for the history page's key from now on.
    pub fn want_pull_history(&mut self) {
        self.wants_history = true;
    }

    pub fn take_history_key(&mut self) -> Option<AccessKey> {
        self.history_key.take()
    }

    pub fn set_pulls(&mut self, channel_type: u32, pulls: Vec<Pull>, read_at: i64) {
        self.account_data.set_pulls(channel_type, pulls, read_at);
    }

    pub fn note_capture_loss(&mut self, detail: impl Into<String>) {
        let detail = detail.into();
        if self.kcp.is_starting() {
            self.loss_while_starting = Some(detail.clone());
        }
        self.account_data.note_capture_loss();
        if let Some(tracker) = &mut self.live_tracker {
            tracker.note_capture_loss(detail);
        }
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
            capture_session: self.capture_session_number(),
            stage: self.stage(),
            sections: self.inventory.coverage(),
            breakdown: Breakdown::of_inventory(&self.inventory),
            live: None,
            pull_history: None,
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
    use crate::testutil::{LiveSessionBuilder, fixture};

    impl Pipeline {
        fn tracker(&self) -> &LiveTracker {
            self.live_tracker().expect("Live Import enabled")
        }
    }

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
        // The synthetic fixture exercises the complete path from Ethernet to ZOD.
        let fixture = fixture();
        let mut pipeline = Pipeline::new(CaptureSessionConfig::default(), false);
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
        let mut pipeline = Pipeline::new(CaptureSessionConfig::default(), false);
        pipeline.feed_datagram(datagrams[0].direction, &datagrams[0].payload, anchor);
        // Simulate one missed server segment immediately after the login.
        for datagram in &datagrams[1..] {
            let shifted = crate::kcp::testutil::with_shifted_sn(&datagram.payload, 1);
            pipeline.feed_datagram(datagram.direction, &shifted, anchor);
        }
        assert_eq!(counts(&pipeline), (0, 0, 0));
        assert!(!pipeline.complete());

        let connection = crate::kcp::testutil::connection_of(&datagrams[0].payload);
        let ack = crate::kcp::testutil::ack(connection, 0, 6);
        pipeline.feed_datagram(Direction::Outgoing, &ack, anchor);
        pipeline.poll_pending(std::time::Instant::now() + std::time::Duration::from_secs(1));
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
        let mut pipeline = Pipeline::new(CaptureSessionConfig::default(), false);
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
        let mut pipeline = Pipeline::new(
            CaptureSessionConfig {
                region_filter: Some("NonexistentRegion".into()),
                ..Default::default()
            },
            false,
        );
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
        let mut pipeline = Pipeline::new(CaptureSessionConfig::default(), false);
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

    #[test]
    fn made_up_connections_never_push_out_the_active_one() {
        let fixture = fixture();
        let mut pipeline = Pipeline::new(CaptureSessionConfig::default(), false);
        for datagram in &fixture.datagrams[..5] {
            pipeline.feed_datagram(datagram.direction, &datagram.payload, fixture.anchor);
        }
        for conversation in 100..1100 {
            let connection = ConnectionId {
                conversation,
                token: 9,
            };
            let made_up = crate::kcp::testutil::push(connection, 0, 1, b"x");
            pipeline.feed_datagram(Direction::Incoming, &made_up, fixture.anchor);
        }
        for datagram in &fixture.datagrams[5..] {
            pipeline.feed_datagram(datagram.direction, &datagram.payload, fixture.anchor);
        }
        assert!(pipeline.complete());
        assert_eq!(export(&pipeline), fixture.expected);
    }

    fn pipeline_with_retired_fragment(fixture: &crate::testutil::Fixture) -> Pipeline {
        let mut pipeline = Pipeline::new(CaptureSessionConfig::default(), false);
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

    #[test]
    fn a_login_that_waits_for_its_start_keeps_its_time_and_hears_of_a_loss() {
        use crate::inventory::LiveHealth;
        let anchor = 1_750_000_000;
        let conn = ConnectionId {
            conversation: 10,
            token: 1,
        };
        for (start, loss) in [(0, false), (0, true), (1, false), (1, true)] {
            let config = CaptureSessionConfig {
                brute_window: 0,
                ..CaptureSessionConfig::default()
            };
            let mut pipeline = Pipeline::new(config, true);
            let mut game = LiveSessionBuilder::new(conn, "Europe", 77, anchor);
            game.next_sn = start;
            for (after, payload) in (0..).zip(game.complete_packets(Some(42), 1, 2)) {
                pipeline.feed_datagram(Direction::Incoming, &payload, anchor + after);
            }
            if loss {
                pipeline.note_capture_loss("missed packets");
            }
            pipeline.finish_pending();
            assert!(pipeline.complete());
            let health = pipeline.tracker().health();
            assert_eq!(health == &LiveHealth::Live, !loss, "{start}: {health:?}");
        }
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
        let mut pipeline = Pipeline::new(CaptureSessionConfig::default(), true);
        assert_eq!(pipeline.tracker().health(), &LiveHealth::WaitingForLogin);
        assert_eq!(pipeline.account(), None);
        assert_eq!(pipeline.tracker().last_good(), None);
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
        assert_eq!(pipeline.tracker().health(), &LiveHealth::RecoveringKey);

        let probe = builder.dummy_probe();
        pipeline.feed_datagram(Direction::Incoming, &probe, anchor);
        assert_eq!(
            pipeline.tracker().health(),
            &LiveHealth::CollectingInventory
        );

        let weps = builder.wengines_rsp(&[(55, 12001, 50)]);
        let discs = builder.discs_rsp(&[(100, 31041, 0), (101, 31041, 0)]);
        let agents = builder.agents_rsp(&[(1021, 50, 55, &[100]), (1011, 50, 0, &[])]);
        pipeline.feed_datagram(Direction::Incoming, &weps, anchor);
        pipeline.feed_datagram(Direction::Incoming, &discs, anchor);
        assert_eq!(pipeline.tracker().last_good(), None);
        pipeline.feed_datagram(Direction::Incoming, &agents, anchor);

        assert_eq!(pipeline.tracker().health(), &LiveHealth::Live);
        let first_good = pipeline.tracker().last_good().unwrap().clone();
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
        assert_eq!(pipeline.tracker().last_good().unwrap().discs.len(), 3);

        // A new transport sequence must reach the tracker even for unchanged data.
        let decoded = pipeline.stats.decoded_messages;
        let repeat = builder.player_sync(
            &[(102, 31042, 3)],
            &[],
            &[(1021, 50, 0, &[]), (1011, 51, 0, &[100])],
        );
        pipeline.feed_datagram(Direction::Incoming, &repeat, anchor);
        assert_eq!(pipeline.stats.decoded_messages, decoded + 1);
        assert!(pipeline.drain_live_events().is_empty());
    }

    #[test]
    fn file_mode_keeps_inventory_updates_without_tracking_live_events() {
        let mut pipeline = Pipeline::new(CaptureSessionConfig::default(), false);
        let mut builder = LiveSessionBuilder::new(
            ConnectionId {
                conversation: 10,
                token: 1,
            },
            "Europe",
            0x1111_2222_3333_4444,
            1_750_000_000,
        );
        for payload in builder.complete_packets(Some(777), 100, 55) {
            pipeline.feed_datagram(Direction::Incoming, &payload, builder.anchor);
        }
        let update = builder.player_sync(&[(101, 31042, 3)], &[], &[]);
        pipeline.feed_datagram(Direction::Incoming, &update, builder.anchor);
        assert_eq!(counts(&pipeline), (2, 1, 1));
        assert_eq!(pipeline.snapshot().capture_session, 1);
        assert!(pipeline.live_tracker.is_none());
        assert!(pipeline.drain_live_events().is_empty());
    }

    fn live_pipeline() -> (Pipeline, LiveSessionBuilder) {
        let anchor = 1_750_000_000;
        let conn = ConnectionId {
            conversation: 10,
            token: 1,
        };
        let mut builder = LiveSessionBuilder::new(conn, "Europe", 0x1111_2222_3333_4444, anchor);
        let mut pipeline = Pipeline::new(CaptureSessionConfig::default(), true);
        for payload in builder.complete_packets(Some(777), 100, 55) {
            pipeline.feed_datagram(Direction::Incoming, &payload, anchor);
        }
        assert_eq!(pipeline.tracker().health(), &LiveHealth::Live);
        pipeline.drain_live_events();
        (pipeline, builder)
    }

    #[test]
    fn flag_only_syncs_publish_locks_discard_marks_and_clears() {
        use crate::proto::{FieldValue, UfsField};
        let (mut pipeline, mut builder) = live_pipeline();
        let inventory = builder.pair.inventory();
        let w = &inventory.wengines.layout;
        let scalar = |number, value| UfsField {
            number,
            value: FieldValue::Varint(value),
        };
        let message = |number, fields| UfsField {
            number,
            value: FieldValue::Message(fields),
        };
        let initial = pipeline.tracker().last_good().unwrap();
        assert_eq!(initial.wengines[&55].lock, Some(false));
        assert_eq!(initial.discs[&100].trash, Some(false));
        for (lock, trash, engine_changed) in [
            (true, false, true),
            (false, false, true),
            (false, true, false),
            (false, false, false),
        ] {
            let mut disc = crate::testutil::disc_ufs(&inventory.discs, 100, 31041, 0);
            let mut engine = vec![
                scalar(w.uid, 55),
                scalar(w.id, 12001),
                scalar(w.level, 50),
                scalar(w.phase, 1),
                scalar(w.modification, 5),
            ];
            if lock {
                disc.push(scalar(5, 1));
                engine.push(scalar(7, 1));
            }
            if trash {
                disc.push(scalar(12, 1));
            }
            // Field 13 is unrelated. False flags are omitted in the game.
            disc.push(scalar(13, 1));
            engine.push(scalar(13, 1));
            let pkt = builder.encode_session_msg(
                3283,
                &[message(2, vec![message(10, disc), message(4, engine)])],
            );
            pipeline.feed_datagram(Direction::Incoming, &pkt, builder.anchor);
            let events = pipeline.drain_live_events();
            let [LiveEvent::Delta { delta, .. }] = events.as_slice() else {
                panic!("expected a delta when only flags change");
            };
            let d = &delta.upserted_discs[0];
            assert_eq!((d.lock, d.trash), (Some(lock), Some(trash)));
            if engine_changed {
                assert_eq!(delta.upserted_wengines[0].lock, Some(lock));
            } else {
                assert!(delta.upserted_wengines.is_empty());
            }
            let backup = pipeline.tracker().last_good().unwrap().to_zood("test");
            assert_eq!(backup.discs[0].lock, lock);
            assert_eq!(backup.discs[0].trash, trash);
            assert_eq!(backup.wengines[0].lock, lock);
        }
    }

    #[test]
    fn potential_upgrades_sync_and_unreadable_values_stay_unknown() {
        use crate::proto::{FieldValue, UfsField};
        let (mut pipeline, mut builder) = live_pipeline();
        let layout = builder.pair.inventory().agents;
        let sync = builder.pair.player_sync().unwrap();
        let potential = layout.layout.potential.unwrap();
        let initial = pipeline.tracker().last_good().unwrap();
        assert_eq!(initial.agents[&1021].potential, Some(0));
        for (stage_id, level) in [(102_100, Some(1)), (102_105, Some(6)), (117_105, None)] {
            let mut agent = crate::testutil::agent_ufs(&layout, 1021, 50, 55, &[100]);
            agent.push(UfsField {
                number: potential,
                value: FieldValue::Varint(stage_id),
            });
            let message = |number, fields| UfsField {
                number,
                value: FieldValue::Message(fields),
            };
            let agents = message(sync.agents_field, agent);
            let pkt = builder.encode_session_msg(
                sync.cmd,
                &[message(sync.agents_container_field, vec![agents])],
            );
            pipeline.feed_datagram(Direction::Incoming, &pkt, builder.anchor);
            let events = pipeline.drain_live_events();
            let [LiveEvent::Delta { delta, .. }] = events.as_slice() else {
                panic!("expected a delta when only Potential changes");
            };
            assert_eq!(delta.upserted_agents[0].potential, level);
            let backup = pipeline.tracker().last_good().unwrap().to_zood("test");
            let backup = serde_json::to_value(&backup.characters[0]).unwrap();
            // An unknown level is left out instead of resetting the optimizer to 0.
            assert_eq!(
                backup.get("potential"),
                level.map(serde_json::Value::from).as_ref()
            );
        }
    }

    #[test]
    fn dismantling_a_disc_removes_only_the_reported_copy_before_relogin() {
        use crate::proto::{FieldValue, UfsField};
        let (mut pipeline, mut builder) = live_pipeline();
        let add = builder.player_sync(&[(301, 31041, 0), (302, 31041, 0)], &[], &[]);
        pipeline.feed_datagram(Direction::Incoming, &add, builder.anchor);
        pipeline.drain_live_events();
        let before = pipeline.tracker().last_good().unwrap().clone();
        assert_eq!(before.discs.len(), 3);

        // Bundled 3.4 bag notification. The packed ID 301 is the only
        // dismantled disc. Nearby lists are not evidence of removal.
        let removal = builder.encode_session_msg(
            3283,
            &[UfsField {
                number: 2,
                value: FieldValue::Message(vec![
                    UfsField {
                        number: 8,
                        value: FieldValue::Bytes(vec![0xad, 0x02]),
                    },
                    UfsField {
                        number: 9,
                        value: FieldValue::Varint(302),
                    },
                    UfsField {
                        number: 7,
                        value: FieldValue::Varint(55),
                    },
                ]),
            }],
        );
        pipeline.feed_datagram(Direction::Incoming, &removal, builder.anchor);
        let events = pipeline.drain_live_events();
        let [LiveEvent::Delta { delta, .. }] = events.as_slice() else {
            panic!("expected exactly one live removal");
        };
        assert_eq!(delta.removed_discs, [301]);
        let mut expected = before;
        expected.discs.remove(&301);
        assert!(pipeline.tracker().last_good() == Some(&expected));
        assert_eq!(counts(&pipeline), (2, 1, 1));
    }

    #[test]
    fn refinement_updates_the_target_and_removes_only_the_consumed_wengine() {
        use crate::proto::{FieldValue, UfsField};
        let (mut pipeline, mut builder) = live_pipeline();
        let add = builder.player_sync(
            &[],
            &[(301, 12001, 1), (302, 12001, 1), (303, 12001, 1)],
            &[],
        );
        pipeline.feed_datagram(Direction::Incoming, &add, builder.anchor);
        pipeline.drain_live_events();
        let mut expected = pipeline.tracker().last_good().unwrap().clone();
        assert_eq!(expected.wengines.len(), 4);
        expected.wengines.get_mut(&301).unwrap().phase = 2;
        expected.wengines.remove(&302);

        // The 3.4 bag contains both the refined copy and the consumed UID.
        let w = &builder.pair.inventory().wengines.layout;
        let scalar = |number, value| UfsField {
            number,
            value: FieldValue::Varint(value),
        };
        let refinement = builder.encode_session_msg(
            3283,
            &[UfsField {
                number: 2,
                value: FieldValue::Message(vec![
                    UfsField {
                        number: 4,
                        value: FieldValue::Message(vec![
                            scalar(w.uid, 301),
                            scalar(w.id, 12001),
                            scalar(w.level, 1),
                            scalar(w.phase, 2),
                            scalar(w.modification, 0),
                        ]),
                    },
                    scalar(13, 303),
                    UfsField {
                        number: 14,
                        value: FieldValue::Bytes(vec![0xae, 0x02]),
                    },
                ]),
            }],
        );
        pipeline.feed_datagram(Direction::Incoming, &refinement, builder.anchor);
        let events = pipeline.drain_live_events();
        let [LiveEvent::Delta { delta, .. }] = events.as_slice() else {
            panic!("expected a single refinement delta");
        };
        assert_eq!(delta.removed_wengines, [302]);
        assert_eq!(delta.upserted_wengines, [expected.wengines[&301].clone()]);
        assert!(pipeline.tracker().last_good() == Some(&expected));
    }

    #[test]
    fn late_capture_after_peer_ack_keeps_live_import_current() {
        let (mut pipeline, mut builder) = live_pipeline();
        let (conn, anchor) = (builder.conn, builder.anchor);
        let late = builder.player_sync(&[], &[(56, 12001, 1)], &[(1021, 50, 56, &[100])]);
        let next = builder.player_sync(&[(102, 31043, 0)], &[], &[]);
        pipeline.feed_datagram(Direction::Incoming, &next, anchor);
        let ack = crate::kcp::testutil::ack(conn, 0, builder.next_sn);
        pipeline.feed_datagram(Direction::Outgoing, &ack, anchor);
        // PktMon can still be delivering the first update after a quiet poll.
        pipeline.poll_pending(std::time::Instant::now() + std::time::Duration::from_millis(250));
        assert!(pipeline.drain_live_events().is_empty());
        pipeline.feed_datagram(Direction::Incoming, &late, anchor);
        pipeline.feed_datagram(Direction::Incoming, &next, anchor);
        pipeline.feed_datagram(Direction::Incoming, &late, anchor);
        assert_eq!(pipeline.tracker().health(), &LiveHealth::Live);
        let inventory = pipeline.tracker().last_good().unwrap();
        assert!(inventory.wengines[&55].location.is_empty());
        assert_eq!(
            inventory.wengines[&56].location,
            inventory.discs[&100].location
        );
        assert!(!inventory.wengines[&56].location.is_empty());
        assert!(inventory.discs.contains_key(&102));
        assert!(matches!(
            pipeline.drain_live_events().as_slice(),
            [LiveEvent::Delta { .. }, LiveEvent::Delta { .. }]
        ));
    }

    fn feed_damaged_message(pipeline: &mut Pipeline, builder: &mut LiveSessionBuilder, cmd: u16) {
        let (conn, anchor) = (builder.conn, builder.anchor);
        // A three-fragment game frame with a missing middle fragment.
        let sn = builder.next_sn;
        let mut first = vec![0; 1172];
        first[..4].copy_from_slice(&0x01234567u32.to_be_bytes());
        first[4..6].copy_from_slice(&cmd.to_be_bytes());
        first[8..12].copy_from_slice(&2400u32.to_be_bytes());
        builder.next_sn += 3;
        for pkt in [
            crate::kcp::testutil::push(conn, sn, 2, &first),
            crate::kcp::testutil::push(conn, sn + 2, 0, &[0; 72]),
            builder.player_sync(&[(101, 31042, 0)], &[], &[]),
        ] {
            pipeline.feed_datagram(Direction::Incoming, &pkt, anchor);
        }
        let ack = crate::kcp::testutil::ack(conn, 0, builder.next_sn);
        pipeline.feed_datagram(Direction::Outgoing, &ack, anchor);
        pipeline.poll_pending(std::time::Instant::now() + std::time::Duration::from_secs(1));
    }

    #[test]
    fn missing_middle_of_unrelated_message_does_not_interrupt_live_import() {
        let (mut pipeline, mut builder) = live_pipeline();
        feed_damaged_message(&mut pipeline, &mut builder, 9999);
        assert_eq!(pipeline.tracker().health(), &LiveHealth::Live);
        assert_eq!(pipeline.tracker().last_good().unwrap().discs.len(), 2);
        assert!(matches!(
            pipeline.drain_live_events().as_slice(),
            [LiveEvent::Delta { .. }]
        ));
    }

    #[test]
    fn damaged_inventory_or_login_stops_publication_before_the_next_sync() {
        let pair = embedded_pair();
        for cmd in [
            pair.inventory().wengines.cmd,
            pair.inventory().discs.cmd,
            pair.inventory().agents.cmd,
            pair.player_sync().unwrap().cmd,
            pair.login_command(),
        ] {
            let (mut pipeline, mut builder) = live_pipeline();
            feed_damaged_message(&mut pipeline, &mut builder, cmd);
            assert!(matches!(
                pipeline.tracker().health(),
                LiveHealth::OutOfDate { .. }
            ));
            assert_eq!(pipeline.tracker().last_good().unwrap().discs.len(), 1);
            assert!(matches!(
                pipeline.drain_live_events().as_slice(),
                [LiveEvent::StatusChanged { .. }]
            ));
        }
    }

    #[test]
    fn kcp_gap_and_validation_error_retain_last_good_mark_out_of_date_and_recover_on_full_sections()
    {
        use crate::inventory::{LiveEvent, LiveHealth, OutOfDateReason};

        let (mut pipeline, mut b1) = live_pipeline();
        let (conn1, anchor) = (b1.conn, b1.anchor);
        let saved_good = pipeline.tracker().last_good().unwrap().clone();

        // Simulate an active-connection incoming KCP gap before a PlayerSyncScNotify.
        b1.next_sn += 1; // skip one sequence number
        let post_gap_sync = b1.player_sync(&[(101, 31042, 0)], &[], &[]);
        pipeline.feed_datagram(Direction::Incoming, &post_gap_sync, anchor);
        let ack = crate::kcp::testutil::ack(conn1, 0, b1.next_sn);
        pipeline.feed_datagram(Direction::Outgoing, &ack, anchor);
        pipeline.poll_pending(std::time::Instant::now() + std::time::Duration::from_secs(1));

        assert!(matches!(
            pipeline.tracker().health(),
            LiveHealth::OutOfDate {
                reason: OutOfDateReason::CaptureLoss,
                ..
            }
        ));
        assert_eq!(pipeline.tracker().last_good(), Some(&saved_good));
        let events = pipeline.drain_live_events();
        assert!(!events.iter().any(|e| matches!(e, LiveEvent::Delta { .. })));

        // Re-sending only 2 of 3 full sections stays OutOfDate and suspends publication.
        let p1 = b1.wengines_rsp(&[(55, 12001, 60)]);
        let p2 = b1.discs_rsp(&[(100, 31041, 0), (101, 31042, 0)]);
        pipeline.feed_datagram(Direction::Incoming, &p1, anchor);
        pipeline.feed_datagram(Direction::Incoming, &p2, anchor);
        assert!(matches!(
            pipeline.tracker().health(),
            LiveHealth::OutOfDate { .. }
        ));
        assert_eq!(pipeline.tracker().last_good(), Some(&saved_good));
        assert!(pipeline.drain_live_events().is_empty());

        // Third full section completes recovery -> Live + fresh Snapshot!
        let p3 = b1.agents_rsp(&[(1021, 55, 55, &[100])]);
        pipeline.feed_datagram(Direction::Incoming, &p3, anchor);
        assert_eq!(pipeline.tracker().health(), &LiveHealth::Live);
        assert_eq!(pipeline.tracker().last_good().unwrap().discs.len(), 2);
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
        let prev_before_err = pipeline.tracker().last_good().unwrap().clone();
        let bad_sync = b1.player_sync(&[], &[], &[(1021, 55, 55, &[999])]);
        pipeline.feed_datagram(Direction::Incoming, &bad_sync, anchor);
        assert!(matches!(
            pipeline.tracker().health(),
            LiveHealth::OutOfDate {
                reason: OutOfDateReason::ValidationError,
                ..
            }
        ));
        assert_eq!(pipeline.tracker().last_good(), Some(&prev_before_err));

        // New login on a new connection clears last_good and retires conn1.
        let conn2 = ConnectionId {
            conversation: 20,
            token: 2,
        };
        let mut b2 = LiveSessionBuilder::new(conn2, "Asia", 0x5555_6666_7777_8888, anchor);
        let login2 = b2.login(Some(888), Some(0));
        pipeline.feed_datagram(Direction::Incoming, &login2, anchor);
        assert_eq!(pipeline.tracker().last_good(), None);
        assert_eq!(pipeline.tracker().health(), &LiveHealth::RecoveringKey);

        // Late traffic from retired conn1 is ignored.
        let late_from_conn1 = b1.agents_rsp(&[(1021, 55, 55, &[100])]);
        pipeline.feed_datagram(Direction::Incoming, &late_from_conn1, anchor);
        assert_eq!(pipeline.tracker().health(), &LiveHealth::RecoveringKey);
        assert_eq!(pipeline.tracker().last_good(), None);

        // New verified session completes, then note_capture_loss and duplicate section UID also mark OutOfDate while retaining last_good.
        for pkt in [
            b2.dummy_probe(),
            b2.wengines_rsp(&[(66, 12001, 55)]),
            b2.discs_rsp(&[(200, 31041, 0)]),
            b2.agents_rsp(&[(1021, 55, 66, &[200])]),
        ] {
            pipeline.feed_datagram(Direction::Incoming, &pkt, anchor);
        }
        assert_eq!(pipeline.tracker().health(), &LiveHealth::Live);
        let good_b2 = pipeline.tracker().last_good().unwrap().clone();

        pipeline.note_capture_loss("pktmon dropped buffer");
        assert!(matches!(
            pipeline.tracker().health(),
            LiveHealth::OutOfDate {
                reason: OutOfDateReason::CaptureLoss,
                detail,
            } if detail == "pktmon dropped buffer"
        ));
        assert_eq!(pipeline.tracker().last_good(), Some(&good_b2));

        // Recover again, then send a duplicate UID inside a single section response.
        for pkt in [
            b2.wengines_rsp(&[(66, 12001, 55)]),
            b2.discs_rsp(&[(200, 31041, 0)]),
            b2.agents_rsp(&[(1021, 55, 66, &[200])]),
        ] {
            pipeline.feed_datagram(Direction::Incoming, &pkt, anchor);
        }
        assert_eq!(pipeline.tracker().health(), &LiveHealth::Live);
        let dup_discs = b2.discs_rsp(&[(200, 31041, 0), (200, 31041, 0)]);
        pipeline.feed_datagram(Direction::Incoming, &dup_discs, anchor);
        assert!(matches!(
            pipeline.tracker().health(),
            LiveHealth::OutOfDate {
                reason: OutOfDateReason::DecodeError,
                ..
            }
        ));
        assert_eq!(pipeline.tracker().last_good(), Some(&good_b2));
    }

    #[test]
    fn fixture_unverifiable_login_preserves_file_export_and_never_publishes_live_snapshot() {
        use crate::inventory::LiveHealth;

        let fixture = fixture();
        let mut pipeline = Pipeline::new(CaptureSessionConfig::default(), true);
        for datagram in &fixture.datagrams {
            pipeline.feed_datagram(datagram.direction, &datagram.payload, fixture.anchor);
        }
        assert!(pipeline.complete());
        assert_eq!(export(&pipeline), fixture.expected);
        assert_eq!(
            pipeline.tracker().health(),
            &LiveHealth::UnverifiableAccount
        );
        assert_eq!(pipeline.tracker().last_good(), None);
        assert!(
            pipeline
                .drain_live_events()
                .iter()
                .all(|e| matches!(e, crate::inventory::LiveEvent::StatusChanged { .. }))
        );
    }
}
