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

use crate::assets::{Datamine, IdMaps};
use crate::crypto::session::Session;
use crate::data::{AgentInfo, DiscInfo, WeaponInfo};
use crate::frame::Direction;
use crate::kcp::KcpStreams;
use crate::proto::Protocol;
use crate::wire::{self, Message};
use std::collections::{BTreeMap, VecDeque};

/// Default brute-force window around the anchor time (seconds).
pub const DEFAULT_BRUTE_WINDOW: i64 = 10;

#[derive(Debug, Default)]
pub struct Stats {
    pub datagrams: u64,
    pub kcp_messages: u64,
    pub decoded_messages: u64,
    pub failed_decodes: u64,
    pub framed_messages: u64,
    pub incoming_commands: BTreeMap<u16, u64>,
}

/// Accumulates everything the capture pipeline has decoded.
#[derive(Debug)]
pub struct Pipeline {
    session: Session,
    kcp: KcpStreams,
    proto: Protocol,
    datamine: Datamine,
    region_filter: Option<String>,
    brute_window: i64,
    auth_anchor: Option<i64>,
    pending: VecDeque<wire::RawFrame>,
    seen_discs: bool,
    seen_agents: bool,
    seen_wengines: bool,

    discs: BTreeMap<u32, DiscInfo>,
    agents: BTreeMap<u32, AgentInfo>,
    wengines: BTreeMap<u32, WeaponInfo>,
    pub stats: Stats,
}

impl Pipeline {
    #[must_use]
    pub fn new(region_filter: Option<String>, brute_window: i64) -> Self {
        Self {
            session: Session::new(),
            kcp: KcpStreams::new(),
            proto: Protocol::load(),
            datamine: Datamine::load(),
            region_filter,
            brute_window,
            auth_anchor: None,
            pending: VecDeque::new(),
            seen_discs: false,
            seen_agents: false,
            seen_wengines: false,
            discs: BTreeMap::new(),
            agents: BTreeMap::new(),
            wengines: BTreeMap::new(),
            stats: Stats::default(),
        }
    }

    /// Feed one UDP datagram (raw bytes after the UDP header).
    pub fn feed_datagram(&mut self, direction: Direction, payload: &[u8], anchor_unix: i64) {
        self.stats.datagrams += 1;
        for message in self.kcp.receive(payload, direction) {
            self.stats.kcp_messages += 1;
            self.process_message(&message, direction, anchor_unix);
        }
    }

    fn process_message(&mut self, payload: &[u8], direction: Direction, anchor_unix: i64) {
        let Some(raw) = wire::split_frame(payload) else {
            return;
        };
        self.stats.framed_messages += 1;
        if direction == Direction::Incoming {
            *self.stats.incoming_commands.entry(raw.cmd).or_default() += 1;
        }

        // Validate login responses by their RSA-encrypted key as well as the
        // vendored command ID. Command IDs can change after a game hotfix.
        let expected_token = raw.cmd == self.datamine.cmd_player_get_token_sc_rsp;
        let mut authenticated = false;
        if direction == Direction::Incoming
            && !self.session.authed()
            && (expected_token || (175..=8192).contains(&raw.body.len()))
        {
            match self.session.try_extract_server_key(
                &self.datamine,
                self.region_filter.as_deref(),
                &raw.body,
            ) {
                Some((region, _)) => {
                    authenticated = true;
                    self.auth_anchor = Some(anchor_unix);
                    tracing::info!("auth: region={region}");
                    if !expected_token {
                        tracing::warn!(
                            "login response command {} differs from bundled command {}; inventory protocol assets may need updating",
                            raw.cmd,
                            self.datamine.cmd_player_get_token_sc_rsp,
                        );
                    }
                }
                None if expected_token => {
                    tracing::warn!(
                        "login response seen but its server key could not be recovered; check region/protocol compatibility"
                    );
                }
                None => {}
            }
        }

        // Decode the handshake with the initial pad; all later inventory uses
        // the session pad. Do not mistake a short body for valid initial data.
        if self.session.ready() || expected_token || authenticated {
            self.decode(&raw);
            return;
        }

        if !self.session.authed() {
            return;
        }

        // Keep small responses until a larger body can validate the session key.
        // A bounded queue avoids losing inventory that arrives before that body.
        let derived = raw.body.len() >= 32
            && self
                .session
                .try_derive_session_key(
                    &raw.body,
                    self.auth_anchor.unwrap_or(anchor_unix),
                    self.brute_window,
                )
                .map(|delta| {
                    tracing::info!("session key derived at delta={delta}s");
                })
                .is_some();
        if self.pending.len() == 256 {
            self.pending.pop_front();
            tracing::warn!("session key still unavailable; dropping oldest buffered message");
        }
        self.pending.push_back(raw);
        if derived {
            while let Some(raw) = self.pending.pop_front() {
                self.decode(&raw);
            }
        }
    }

    fn decode(&mut self, raw: &wire::RawFrame) {
        if let Some(pad) = self.session.active_pad() {
            match wire::decode_frame(raw, pad, &self.proto) {
                Ok(Some(msg)) => {
                    self.stats.decoded_messages += 1;
                    self.extract(&msg);
                }
                Ok(None) => self.stats.decoded_messages += 1,
                Err(_) => self.stats.failed_decodes += 1,
            }
        }
    }

    fn extract(&mut self, msg: &Message) {
        let dm = &self.datamine;
        match msg.cmd {
            cmd if cmd == dm.cmd_get_equip_data_sc_rsp => {
                self.seen_discs = true;
                for d in DiscInfo::from_message(&msg.fields, dm) {
                    self.discs.insert(d.uid, d);
                }
            }
            cmd if cmd == dm.cmd_get_weapon_data_sc_rsp => {
                self.seen_wengines = true;
                for w in WeaponInfo::from_message(&msg.fields, dm) {
                    self.wengines.insert(w.uid, w);
                }
            }
            cmd if cmd == dm.cmd_get_avatar_data_sc_rsp => {
                self.seen_agents = true;
                for a in AgentInfo::from_message(&msg.fields, dm) {
                    self.agents.insert(a.id, a);
                }
            }
            _ => {}
        }
    }

    #[must_use]
    pub fn session(&self) -> &Session {
        &self.session
    }

    /// True once discs, agents and wengines have all been seen at least once.
    #[must_use]
    pub fn complete(&self) -> bool {
        self.seen_discs && self.seen_agents && self.seen_wengines
    }

    /// Build the ZOD export from everything collected so far.
    #[must_use]
    pub fn build_export(
        &self,
        maps: &IdMaps,
        source: &str,
    ) -> (crate::export::Zood, crate::export::ExportReport) {
        let discs: Vec<DiscInfo> = self.discs.values().cloned().collect();
        let agents: Vec<AgentInfo> = self.agents.values().cloned().collect();
        let wengines: Vec<WeaponInfo> = self.wengines.values().cloned().collect();
        crate::export::build_zood(&agents, &discs, &wengines, maps, source)
    }

    #[must_use]
    pub fn counts(&self) -> (usize, usize, usize) {
        (self.discs.len(), self.agents.len(), self.wengines.len())
    }

    /// Metadata only: no account IDs, payloads, or session keys are logged.
    pub fn command_summary(&self) -> String {
        let mut commands: Vec<_> = self.stats.incoming_commands.iter().collect();
        commands.sort_by_key(|(cmd, count)| (std::cmp::Reverse(**count), **cmd));
        commands
            .into_iter()
            .take(12)
            .map(|(cmd, count)| format!("{cmd}:{count}"))
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub fn progress(&self) -> String {
        let (discs, agents, wengines) = self.counts();
        let stage = if self.stats.datagrams == 0 {
            "waiting for game traffic"
        } else if self.stats.kcp_messages == 0 {
            "waiting for complete game messages"
        } else if self.stats.framed_messages == 0 {
            "game messages received but framing is not recognized"
        } else if !self.session.authed() {
            "login not decoded; waiting for handshake or checking protocol compatibility"
        } else if !self.session.ready() {
            "login received; recovering session key"
        } else {
            "session ready; collecting inventory"
        };
        format!(
            "{} game datagrams / {} KCP messages / {} frames / {} decoded; {} discs / {} agents / {} wengines; {stage}",
            self.stats.datagrams,
            self.stats.kcp_messages,
            self.stats.framed_messages,
            self.stats.decoded_messages,
            discs,
            agents,
            wengines
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{mt64, rsa};
    use base64::Engine;

    /// Build a full KCP push datagram carrying one framed message.
    fn kcp_datagram(cmd: u16, body: &[u8], pad: &[u8; mt64::PAD_SIZE]) -> Vec<u8> {
        // 12-byte message header (big-endian fields) + XORed body.
        let mut msg = vec![0u8; wire::HEADER_SIZE];
        msg[4..6].copy_from_slice(&cmd.to_be_bytes());
        msg[8..12].copy_from_slice(&(body.len() as u32).to_be_bytes());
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
        d[24..28].copy_from_slice(&(msg.len() as u32).to_le_bytes());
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
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/inventory.json")).unwrap();
        let anchor = fixture["anchor"].as_i64().unwrap();
        let mut pipeline = Pipeline::new(None, DEFAULT_BRUTE_WINDOW);
        for (i, packet) in fixture["packets"].as_array().unwrap().iter().enumerate() {
            let hex = packet.as_str().unwrap();
            let bytes: Vec<u8> = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect();
            let datagram = crate::frame::to_datagram(&bytes).unwrap();
            // Data can arrive minutes after login; retain the handshake anchor.
            let timestamp = if i == 0 { anchor } else { anchor + 120 };
            pipeline.feed_datagram(datagram.direction, &datagram.payload, timestamp);
        }
        assert!(pipeline.session().ready());
        assert_eq!(pipeline.session().region.as_deref(), Some("Europe"));
        assert!(pipeline.complete());
        assert_eq!(pipeline.counts(), (1, 1, 1));
        assert_eq!(pipeline.stats.decoded_messages, 4);
        assert_eq!(pipeline.stats.failed_decodes, 0);
        let (export, report) = pipeline.build_export(&IdMaps::load(), "fixture");
        assert!(report.messages.is_empty(), "{:?}", report.messages);
        assert_eq!(serde_json::to_value(export).unwrap(), fixture["expected"]);
    }

    #[test]
    fn earlier_connection_does_not_hide_login() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/inventory.json")).unwrap();
        let anchor = fixture["anchor"].as_i64().unwrap();
        let mut pipeline = Pipeline::new(None, DEFAULT_BRUTE_WINDOW);
        let mut earlier = kcp_datagram(60000, &[8, 0], &mt64::generate_pad(1, false));
        earlier[0..4].copy_from_slice(&3u32.to_le_bytes());
        earlier[16..20].copy_from_slice(&100u32.to_le_bytes());
        pipeline.feed_datagram(Direction::Incoming, &earlier, anchor - 5);
        for hex in fixture["packets"].as_array().unwrap() {
            let hex = hex.as_str().unwrap();
            let bytes: Vec<u8> = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect();
            let datagram = crate::frame::to_datagram(&bytes).unwrap();
            pipeline.feed_datagram(datagram.direction, &datagram.payload, anchor);
        }
        assert!(pipeline.session().ready());
        assert!(pipeline.complete());
        assert_eq!(pipeline.counts(), (1, 1, 1));
    }

    #[test]
    fn recognizes_login_key_after_command_id_changes() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/inventory.json")).unwrap();
        let hex = fixture["packets"][0].as_str().unwrap();
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let mut datagram = crate::frame::to_datagram(&bytes).unwrap();
        let start = crate::kcp::HEADER_SIZE + 4;
        datagram.payload[start..start + 2].copy_from_slice(&60000u16.to_be_bytes());
        let mut pipeline = Pipeline::new(None, DEFAULT_BRUTE_WINDOW);
        pipeline.feed_datagram(
            datagram.direction,
            &datagram.payload,
            fixture["anchor"].as_i64().unwrap(),
        );
        assert!(pipeline.session().authed());
        assert_eq!(pipeline.session().region.as_deref(), Some("Europe"));
    }

    #[test]
    fn wrong_region_filter_blocks_auth() {
        let mut pipeline = Pipeline::new(Some("NonexistentRegion".into()), DEFAULT_BRUTE_WINDOW);
        let dm = Datamine::load();

        let (region, seed_hex) = dm.xor_seeds.iter().next().unwrap();
        let _ = region;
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
        let dm = Datamine::load();
        for cmd in [
            dm.cmd_get_equip_data_sc_rsp,
            dm.cmd_get_avatar_data_sc_rsp,
            dm.cmd_get_weapon_data_sc_rsp,
        ] {
            pipeline.extract(&Message {
                cmd,
                fields: vec![],
            });
        }
        assert!(pipeline.complete());
        assert_eq!(pipeline.counts(), (0, 0, 0));
    }
}
