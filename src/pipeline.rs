//! The decode pipeline: datagrams -> KCP reassembly -> message framing ->
//! session crypto -> protobuf extraction.
//!
//! Crypto state machine per capture:
//! 1. `PlayerGetTokenScRsp` arrives XORed with the region's initial
//!    pad. We test each vendored region seed; RSA decryption of the embedded
//!    server random key is the validity check.
//! 2. Data responses arrive XORed with the session pad, whose key is
//!    `server_rand ^ client_rand`. The client seeded its .NET Random from unix
//!    seconds at login, so we brute-force a small window around the anchor
//!    time; a body that parses as strict protobuf under a candidate pad is the
//!    correct one.

use crate::assets::Datamine;
use crate::crypto::session::KeyRecovery;
use crate::frame::Direction;
use crate::inventory::{Inventory, InventoryEvent, PerSection};
use crate::kcp::{ConnectionId, KcpStreams};
use crate::proto::Protocol;
use crate::wire::{self, Message, RawFrame};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;

/// Default brute-force window around the anchor time (seconds).
pub const DEFAULT_BRUTE_WINDOW: i64 = 10;

/// Body sizes worth an RSA probe when the login command ID is not the bundled
/// one. The server key alone needs 175 bytes (a tag, a two-byte length and
/// the 172 base64 characters of an RSA-1024 block); real responses are far
/// below the upper bound.
const LOGIN_BODY_LEN: RangeInclusive<usize> = 175..=8192;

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
    session: KeyRecovery,
    kcp: KcpStreams,
    proto: &'static Protocol,
    datamine: &'static Datamine,
    region_filter: Option<String>,
    brute_window: i64,
    active_connection: Option<ConnectionId>,
    retired_connections: BTreeSet<ConnectionId>,
    inventory: Inventory,
    generation: u64,
    pub stats: Stats,
}

impl Pipeline {
    #[must_use]
    pub fn new(region_filter: Option<String>, brute_window: i64) -> Self {
        Self {
            session: KeyRecovery::default(),
            kcp: KcpStreams::new(),
            proto: Protocol::get(),
            datamine: Datamine::get(),
            region_filter,
            brute_window,
            active_connection: None,
            retired_connections: BTreeSet::new(),
            inventory: Inventory::default(),
            generation: 0,
            stats: Stats::default(),
        }
    }

    /// Feed one UDP datagram (raw bytes after the UDP header).
    pub fn feed_datagram(&mut self, direction: Direction, payload: &[u8], anchor_unix: i64) {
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
                anchor_unix,
            );
        }
    }

    fn process_message(
        &mut self,
        connection: ConnectionId,
        payload: &[u8],
        direction: Direction,
        anchor_unix: i64,
    ) {
        let Some(raw) = wire::split_frame(payload) else {
            return;
        };
        self.stats.framed_messages += 1;
        if direction != Direction::Incoming {
            return;
        }
        *self.stats.incoming_commands.entry(raw.cmd).or_default() += 1;

        if self.retired_connections.contains(&connection)
            || self.consume_login(connection, &raw, anchor_unix)
            || self.active_connection != Some(connection)
        {
            return;
        }
        for raw in self.session.accept(raw, self.brute_window) {
            self.decode(&raw);
        }
    }

    /// Handle a login response. Returns `true` when the frame was one, valid
    /// or not, and so must not be decoded as session data.
    ///
    /// Login responses use the region pad, including repeated logins observed
    /// after the active session has already become ready.
    fn consume_login(
        &mut self,
        connection: ConnectionId,
        raw: &RawFrame,
        anchor_unix: i64,
    ) -> bool {
        let bundled_command = self.datamine.cmd_player_get_token_sc_rsp;
        let expected = raw.cmd == bundled_command;
        let new_connection = self.active_connection != Some(connection);
        // A game update can renumber the login command. Until a session is
        // established on this connection, probe any plausibly sized body.
        let plausible =
            (new_connection || !self.session.authed()) && LOGIN_BODY_LEN.contains(&raw.body.len());
        if !expected && !plausible {
            return false;
        }
        let Some(login) = KeyRecovery::from_login(
            self.datamine,
            self.region_filter.as_deref(),
            &raw.body,
            anchor_unix,
        ) else {
            if expected {
                tracing::warn!(
                    "login response could not be validated; check region/protocol compatibility"
                );
            }
            return expected;
        };
        if !expected {
            tracing::warn!(
                "login command {} differs from bundled {bundled_command}; update protocol assets if inventory is unavailable",
                raw.cmd,
            );
        }
        // A repeat of the login that established the current session is not a new one.
        if new_connection || self.session.server_key() != login.server_key() {
            self.start_session(connection, login);
        }
        self.stats.decoded_messages += 1;
        true
    }

    /// Make `login` the active session; nothing from an earlier login survives.
    fn start_session(&mut self, connection: ConnectionId, login: KeyRecovery) {
        if let Some(previous) = self.active_connection.replace(connection)
            && previous != connection
        {
            self.retired_connections.insert(previous);
        }
        self.session = login;
        self.inventory = Inventory::default();
        self.generation += 1;
        tracing::info!(
            "auth: region={}; capture session {}",
            self.session.region().unwrap_or("?"),
            self.generation
        );
    }

    fn decode(&mut self, raw: &RawFrame) {
        if let Some(pad) = self.session.active_pad() {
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
    pub fn session(&self) -> &KeyRecovery {
        &self.session
    }
    pub fn generation(&self) -> u64 {
        self.generation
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
        } else if self.session.ready() {
            CaptureStage::CollectingInventory
        } else if self.session.authed() {
            CaptureStage::RecoveringKey
        } else if self.stats.datagrams > 0 {
            CaptureStage::WaitingForLogin
        } else {
            CaptureStage::WaitingForTraffic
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
        let waiting_for_fragments = self.kcp.diagnostics().buffered_incoming > 0;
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
    use crate::crypto::{mt64, rsa};
    use crate::testutil::fixture;
    use base64::Engine;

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
    fn reconnect_resets_inventory_and_ignores_retired_connection() {
        let fixture = fixture();
        let (anchor, mut datagrams) = (fixture.anchor, fixture.datagrams);
        let mut pipeline = Pipeline::new(None, 10);
        for d in &datagrams {
            pipeline.feed_datagram(d.direction, &d.payload, anchor);
        }
        assert!(pipeline.complete());
        let mut old = datagrams[3].payload.clone();
        old[16..20].copy_from_slice(&12u32.to_le_bytes());
        for d in &mut datagrams {
            d.payload[0..4].copy_from_slice(&3u32.to_le_bytes());
        }
        pipeline.feed_datagram(datagrams[0].direction, &datagrams[0].payload, anchor);
        assert_eq!(pipeline.generation(), 2);
        assert_eq!(counts(&pipeline), (0, 0, 0));
        assert!(!pipeline.complete());
        assert!(!pipeline.session().ready());
        pipeline.feed_datagram(Direction::Incoming, &old, anchor);
        assert_eq!(counts(&pipeline), (0, 0, 0));
        for d in &datagrams[1..] {
            pipeline.feed_datagram(d.direction, &d.payload, anchor);
        }
        assert!(pipeline.complete());
        assert_eq!(pipeline.stats.failed_decodes, 0);
    }

    #[test]
    fn changed_login_key_on_same_connection_replaces_ready_session() {
        let fixture = fixture();
        let (anchor, datagrams) = (fixture.anchor, fixture.datagrams);
        let mut pipeline = Pipeline::new(None, 10);
        for d in &datagrams {
            pipeline.feed_datagram(d.direction, &d.payload, anchor);
        }
        let dm = Datamine::get();
        let initial = mt64::generate_pad(
            u64::from_str_radix(&dm.xor_seeds["Europe"], 16).unwrap(),
            false,
        );
        let server = 0x8877665544332211;
        let mut login = kcp_datagram(
            dm.cmd_player_get_token_sc_rsp,
            &token_sc_rsp_body(server),
            &initial,
        );
        login[16..20].copy_from_slice(&12u32.to_le_bytes());
        pipeline.feed_datagram(Direction::Incoming, &login, anchor);
        assert_eq!(pipeline.session().server_key(), Some(server));
        assert_eq!(counts(&pipeline), (0, 0, 0));
        let client = crate::crypto::crandom::client_rand_key(
            crate::crypto::crandom::seed_from_unix_seconds(anchor),
        );
        let old_pad = mt64::generate_pad(0x1122334455667788 ^ client, true);
        let new_pad = mt64::generate_pad(server ^ client, true);
        let raw = wire::split_frame(&datagrams[3].payload[crate::kcp::HEADER_SIZE..]).unwrap();
        let mut plain = raw.body;
        mt64::xor_with_pad(&mut plain, &old_pad);
        let mut inventory = kcp_datagram(raw.cmd, &plain, &new_pad);
        inventory[16..20].copy_from_slice(&13u32.to_le_bytes());
        pipeline.feed_datagram(Direction::Incoming, &inventory, anchor);
        assert!(pipeline.session().ready());
        assert_eq!(counts(&pipeline), (1, 0, 0));
        assert!(!pipeline.complete());
    }

    /// Build a full KCP push datagram carrying one framed message.
    fn kcp_datagram(cmd: u16, body: &[u8], pad: &[u8; mt64::PAD_SIZE]) -> Vec<u8> {
        // 12-byte message header (big-endian fields) + XORed body.
        let mut msg = vec![0u8; wire::HEADER_SIZE];
        msg[4..6].copy_from_slice(&cmd.to_be_bytes());
        msg[8..12].copy_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
        let mut xored = body.to_vec();
        mt64::xor_with_pad(&mut xored, pad);
        msg.extend_from_slice(&xored);

        // KCP header: conv, token, cmd=81(push), frg=0, wnd, ts, sn, una, len.
        let mut d = vec![0u8; crate::kcp::HEADER_SIZE];
        d[0..4].copy_from_slice(&1u32.to_le_bytes());
        d[4..8].copy_from_slice(&2u32.to_le_bytes());
        d[8] = 81;
        d[9] = 0;
        d[16..20].copy_from_slice(&7u32.to_le_bytes()); // sn
        d[24..28].copy_from_slice(&u32::try_from(msg.len()).unwrap().to_le_bytes());
        d.extend_from_slice(&msg);
        d
    }
    fn token_sc_rsp_body(server_key: u64) -> Vec<u8> {
        let ct = rsa::testutil::encrypt_pkcs1v15(&server_key.to_le_bytes());
        let b64 = base64::engine::general_purpose::STANDARD.encode(&ct);
        let mut body = Vec::new();
        crate::proto::write_tag(&mut body, 6, 2);
        crate::proto::write_varint(&mut body, b64.len() as u64);
        body.extend_from_slice(b64.as_bytes());
        body
    }

    #[test]
    fn full_auth_and_data_flow() {
        // Independent Python/.NET fixture, including the entire Ethernet ->
        // KCP -> RSA/session crypto -> nested protobuf -> ZOD export path.
        let fixture = fixture();
        let mut pipeline = Pipeline::new(None, DEFAULT_BRUTE_WINDOW);
        for (i, datagram) in fixture.datagrams.iter().enumerate() {
            // Data can arrive minutes after login; retain the handshake anchor.
            let timestamp = fixture.anchor + if i == 0 { 0 } else { 120 };
            pipeline.feed_datagram(datagram.direction, &datagram.payload, timestamp);
        }
        assert!(pipeline.session().ready());
        assert_eq!(pipeline.session().region(), Some("Europe"));
        assert!(pipeline.complete());
        assert_eq!(counts(&pipeline), (1, 1, 1));
        assert_eq!(pipeline.stats.decoded_messages, 4);
        assert_eq!(pipeline.stats.failed_decodes, 0);
        assert_eq!(export(&pipeline), fixture.expected);
    }

    #[test]
    fn lost_non_inventory_segment_does_not_block_the_full_export() {
        let fixture = fixture();
        let (anchor, mut datagrams) = (fixture.anchor, fixture.datagrams);
        let mut pipeline = Pipeline::new(None, DEFAULT_BRUTE_WINDOW);
        pipeline.feed_datagram(datagrams[0].direction, &datagrams[0].payload, anchor);
        // Simulate one missed server segment immediately after the login.
        for datagram in &mut datagrams[1..] {
            let sn = u32::from_le_bytes(datagram.payload[16..20].try_into().unwrap());
            datagram.payload[16..20].copy_from_slice(&(sn + 1).to_le_bytes());
            pipeline.feed_datagram(datagram.direction, &datagram.payload, anchor);
        }
        assert_eq!(counts(&pipeline), (0, 0, 0));
        assert!(!pipeline.complete());

        let mut ack = datagrams[0].payload[..crate::kcp::HEADER_SIZE].to_vec();
        ack[8] = 82;
        ack[20..24].copy_from_slice(&13u32.to_le_bytes());
        ack[24..28].copy_from_slice(&0u32.to_le_bytes());
        pipeline.feed_datagram(Direction::Outgoing, &ack, anchor);
        assert!(pipeline.session().ready());
        assert!(pipeline.complete());
        assert_eq!(counts(&pipeline), (1, 1, 1));
        assert_eq!(pipeline.stats.incoming_messages, 4);
        assert_eq!(pipeline.stats.outgoing_messages, 0);
        assert_eq!(pipeline.stats.failed_decodes, 0);
        assert_eq!(export(&pipeline), fixture.expected);
    }

    #[test]
    fn earlier_connection_does_not_hide_login() {
        let fixture = fixture();
        let mut pipeline = Pipeline::new(None, DEFAULT_BRUTE_WINDOW);
        let mut earlier = kcp_datagram(60000, &[8, 0], &mt64::generate_pad(1, false));
        earlier[0..4].copy_from_slice(&3u32.to_le_bytes());
        earlier[16..20].copy_from_slice(&100u32.to_le_bytes());
        pipeline.feed_datagram(Direction::Incoming, &earlier, fixture.anchor - 5);
        for datagram in &fixture.datagrams {
            pipeline.feed_datagram(datagram.direction, &datagram.payload, fixture.anchor);
        }
        assert!(pipeline.session().ready());
        assert!(pipeline.complete());
        assert_eq!(counts(&pipeline), (1, 1, 1));
    }

    #[test]
    fn recognizes_login_key_after_command_id_changes() {
        let fixture = fixture();
        let mut datagram = fixture.datagrams[0].clone();
        let start = crate::kcp::HEADER_SIZE + 4;
        datagram.payload[start..start + 2].copy_from_slice(&60000u16.to_be_bytes());
        let mut pipeline = Pipeline::new(None, DEFAULT_BRUTE_WINDOW);
        pipeline.feed_datagram(datagram.direction, &datagram.payload, fixture.anchor);
        assert!(pipeline.session().authed());
        assert_eq!(pipeline.session().region(), Some("Europe"));
    }

    #[test]
    fn wrong_region_filter_blocks_auth() {
        let mut pipeline = Pipeline::new(Some("NonexistentRegion".into()), DEFAULT_BRUTE_WINDOW);
        let dm = Datamine::get();

        let seed_hex = dm.xor_seeds.values().next().unwrap();
        let seed = u64::from_str_radix(seed_hex, 16).unwrap();
        let initial_pad = mt64::generate_pad(seed, false);

        let token_body = token_sc_rsp_body(0xAABB_CCDD_EEFF_0011);
        let datagram = kcp_datagram(dm.cmd_player_get_token_sc_rsp, &token_body, &initial_pad);
        pipeline.feed_datagram(Direction::Incoming, &datagram, 0);
        assert!(!pipeline.session().authed());
    }

    #[test]
    fn empty_inventory_responses_still_complete_capture() {
        let mut pipeline = Pipeline::new(None, DEFAULT_BRUTE_WINDOW);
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
}
