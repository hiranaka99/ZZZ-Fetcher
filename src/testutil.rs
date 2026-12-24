//! Fixtures and frame builders shared by tests across modules.
use crate::assets::embedded_pair;
use crate::capture::{CaptureError, DatagramSource, Poll, TimedDatagram};
use crate::crypto::{crandom, mt64, rsa};
use crate::frame::{Direction, UdpDatagram};
use crate::kcp::ConnectionId;
use crate::proto::{self, FieldValue, UfsField, write_tag, write_varint};
use crate::wire;
use base64::Engine;
use protocol_pair::ProtocolPair;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

/// A login response body as the server would send it for `region`.
pub fn login_body(region: &str, server_key: u64) -> Vec<u8> {
    login_body_with_account(region, server_key, None, None)
}

/// A login response body carrying optional XORed account UID and status fields.
pub fn login_body_with_account(
    region: &str,
    server_key: u64,
    uid: Option<u32>,
    status: Option<i32>,
) -> Vec<u8> {
    let pair = embedded_pair();
    let (_, seed) = pair
        .regions()
        .find(|(name, _)| *name == region)
        .expect("bundled region");
    let ciphertext = rsa::testutil::encrypt_pkcs1v15(&server_key.to_le_bytes());
    let b64_ct = base64::engine::general_purpose::STANDARD.encode(&ciphertext);
    let login_layout = pair.login();
    let login_schema = pair.schema_by_cmd(login_layout.cmd).unwrap();
    // ScRsp body: field 6 (string) = b64 ciphertext, field 7 (string) = sign.
    let mut body = Vec::new();
    write_tag(&mut body, 6, 2);
    write_varint(&mut body, b64_ct.len() as u64);
    body.extend_from_slice(b64_ct.as_bytes());
    write_tag(&mut body, 7, 2);
    write_varint(&mut body, 4);
    body.extend_from_slice(b"sign");
    if let Some(uid) = uid {
        let uid_field = login_layout.uid_field.expect("bundled login uid field");
        let xor = u64::from(
            login_schema
                .field(uid_field)
                .and_then(|f| f.xor_value)
                .unwrap_or(0),
        );
        write_tag(&mut body, uid_field, 0);
        write_varint(&mut body, u64::from(uid) ^ xor);
    }
    if let Some(status) = status {
        let status_field = login_layout
            .status_field
            .expect("bundled login status field");
        let xor = u64::from(
            login_schema
                .field(status_field)
                .and_then(|f| f.xor_value)
                .unwrap_or(0),
        );
        write_tag(&mut body, status_field, 0);
        write_varint(&mut body, i64::from(status).cast_unsigned() ^ xor);
    }
    mt64::xor_with_pad(&mut body, &mt64::generate_pad(seed, false));
    body
}

/// A post-auth body (two varints and a string) XORed with the session pad
/// of a client that seeded its Random at `client_time`.
pub fn session_body(server_key: u64, client_time: i64) -> (Vec<u8>, Vec<u8>, [u8; mt64::PAD_SIZE]) {
    let client_key = crandom::client_rand_key(crandom::seed_from_unix_seconds(client_time));
    let pad = mt64::generate_pad(server_key ^ client_key, true);
    let mut plain = Vec::new();
    write_tag(&mut plain, 1, 0);
    write_varint(&mut plain, 12345);
    write_tag(&mut plain, 3, 0);
    write_varint(&mut plain, 7);
    write_tag(&mut plain, 2, 2);
    write_varint(&mut plain, 26);
    plain.extend_from_slice(b"abcdefghijklmnopqrstuvwxyz");
    let mut raw = plain.clone();
    mt64::xor_with_pad(&mut raw, &pad);
    (plain, raw, pad)
}

/// The independent Python/.NET capture in `tests/fixtures/inventory.json`:
/// a login followed by one response per inventory section.
pub struct Fixture {
    /// Unix seconds at which the fixture's client seeded its random key.
    pub anchor: i64,
    pub datagrams: Vec<UdpDatagram>,
    /// The ZOD export the capture must produce.
    pub expected: serde_json::Value,
}

pub fn fixture() -> Fixture {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../tests/fixtures/inventory.json")).unwrap();
    let datagrams = fixture["packets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|packet| {
            let hex = packet.as_str().unwrap();
            let bytes: Vec<u8> = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect();
            crate::frame::to_datagram(&bytes).unwrap()
        })
        .collect();
    Fixture {
        anchor: fixture["anchor"].as_i64().unwrap(),
        datagrams,
        expected: fixture["expected"].clone(),
    }
}

/// Thread-safe boolean flag readable by tests after the source moves into `run`.
#[derive(Clone, Default)]
pub struct Flag(Arc<AtomicBool>);

impl Flag {
    pub fn get(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    pub fn set(&self, value: bool) {
        self.0.store(value, Ordering::Release);
    }
}

/// A datagram source that replays a script, then ends. Records whether it
/// was finished, so tests can check cleanup after the source was moved away.
pub struct ScriptedSource {
    steps: VecDeque<Result<Poll, CaptureError>>,
    losses: VecDeque<(usize, String)>,
    polls: usize,
    finish_error: Option<&'static str>,
    finished: Flag,
}

impl ScriptedSource {
    pub fn new(steps: impl IntoIterator<Item = Result<Poll, CaptureError>>) -> Self {
        Self {
            steps: steps.into_iter().collect(),
            losses: VecDeque::new(),
            polls: 0,
            finish_error: None,
            finished: Flag::default(),
        }
    }

    /// The fixture's datagrams, all arriving at its anchor time.
    pub fn fixture() -> Self {
        Self::new(datagrams(&fixture()).into_iter().map(Ok))
    }

    /// Report capture loss after at least `poll_count` calls to `poll()`.
    #[must_use]
    pub fn with_loss_after(mut self, poll_count: usize, detail: impl Into<String>) -> Self {
        self.losses.push_back((poll_count, detail.into()));
        self
    }

    /// Fail `finish` with a backend error carrying `message`.
    #[must_use]
    pub fn failing_finish(mut self, message: &'static str) -> Self {
        self.finish_error = Some(message);
        self
    }

    /// Becomes `true` once the source is finished.
    pub fn finished(&self) -> Flag {
        self.finished.clone()
    }
}

impl DatagramSource for ScriptedSource {
    fn poll(&mut self) -> Result<Poll, CaptureError> {
        self.polls += 1;
        self.steps.pop_front().unwrap_or(Ok(Poll::Ended))
    }

    fn take_capture_loss(&mut self) -> Option<String> {
        if self
            .losses
            .front()
            .is_some_and(|(after, _)| self.polls >= *after)
        {
            return self.losses.pop_front().map(|(_, detail)| detail);
        }
        None
    }

    fn finish(&mut self) -> Result<(), CaptureError> {
        self.finished.set(true);
        self.finish_error
            .map_or(Ok(()), |message| Err(CaptureError::Backend(message.into())))
    }
}

/// Interactive source driven by a test thread while `run` executes concurrently.
pub struct ChannelSource {
    rx: mpsc::Receiver<TimedDatagram>,
    finished: Flag,
}

impl ChannelSource {
    pub fn pair() -> (mpsc::Sender<TimedDatagram>, Self) {
        let (tx, rx) = mpsc::channel();
        let source = Self {
            rx,
            finished: Flag::default(),
        };
        (tx, source)
    }

    pub fn finished(&self) -> Flag {
        self.finished.clone()
    }
}

impl DatagramSource for ChannelSource {
    fn poll(&mut self) -> Result<Poll, CaptureError> {
        match self.rx.recv_timeout(Duration::from_millis(20)) {
            Ok(datagram) => Ok(Poll::Datagram(datagram)),
            Err(mpsc::RecvTimeoutError::Disconnected) => Ok(Poll::Ended),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(Poll::Idle),
        }
    }

    fn finish(&mut self) -> Result<(), CaptureError> {
        self.finished.set(true);
        Ok(())
    }
}

/// The fixture's datagrams as polled from a source, all at its anchor time.
pub fn datagrams(fixture: &Fixture) -> Vec<Poll> {
    fixture
        .datagrams
        .iter()
        .map(|datagram| {
            Poll::Datagram(TimedDatagram {
                direction: datagram.direction,
                timestamp: fixture.anchor,
                payload: datagram.payload.clone(),
            })
        })
        .collect()
}

/// A backend failure, as when the capture driver disconnects.
pub fn disconnected() -> CaptureError {
    CaptureError::Backend("disconnected".into())
}

/// Helper to build realistic encrypted KCP datagrams for verified/unverified
/// login, full section responses, and incremental `PlayerSyncScNotify` updates.
pub struct LiveSessionBuilder {
    pub pair: &'static ProtocolPair,
    pub conn: ConnectionId,
    pub region: &'static str,
    pub server_key: u64,
    pub anchor: i64,
    pub session_pad: [u8; mt64::PAD_SIZE],
    pub next_sn: u32,
}

impl LiveSessionBuilder {
    pub fn new(conn: ConnectionId, region: &'static str, server_key: u64, anchor: i64) -> Self {
        let client_key = crandom::client_rand_key(crandom::seed_from_unix_seconds(anchor));
        let session_pad = mt64::generate_pad(server_key ^ client_key, true);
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

    pub fn incoming_poll(anchor: i64, payload: Vec<u8>) -> Poll {
        Poll::Datagram(TimedDatagram {
            direction: Direction::Incoming,
            timestamp: anchor,
            payload,
        })
    }

    pub fn complete_polls(
        &mut self,
        uid: Option<u32>,
        disc_uid: u32,
        wengine_uid: u32,
    ) -> [Result<Poll, CaptureError>; 5] {
        let anchor = self.anchor;
        [
            Ok(Self::incoming_poll(anchor, self.login(uid, Some(0)))),
            Ok(Self::incoming_poll(anchor, self.dummy_probe())),
            Ok(Self::incoming_poll(
                anchor,
                self.wengines_rsp(&[(wengine_uid, 12001, 50)]),
            )),
            Ok(Self::incoming_poll(
                anchor,
                self.discs_rsp(&[(disc_uid, 31041, 0)]),
            )),
            Ok(Self::incoming_poll(
                anchor,
                self.agents_rsp(&[(1021, 50, wengine_uid, &[disc_uid])]),
            )),
        ]
    }

    pub fn frame_kcp(&mut self, cmd: u16, body: Vec<u8>) -> Vec<u8> {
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

    pub fn login(&mut self, uid: Option<u32>, status: Option<i32>) -> Vec<u8> {
        let body = login_body_with_account(self.region, self.server_key, uid, status);
        self.frame_kcp(self.pair.login_command(), body)
    }

    pub fn encode_session_msg(&mut self, cmd: u16, plain: &[UfsField]) -> Vec<u8> {
        let schema = self.pair.schema_by_cmd(cmd).unwrap();
        let raw_bytes = proto::serialize(plain);
        let mut xored = apply_xor_encode(self.pair, schema, &raw_bytes);
        mt64::xor_with_pad(&mut xored, &self.session_pad);
        self.frame_kcp(cmd, xored)
    }

    pub fn dummy_probe(&mut self) -> Vec<u8> {
        let (_, body, _) = session_body(self.server_key, self.anchor);
        self.frame_kcp(9999, body)
    }

    pub fn wengines_rsp(&mut self, weapons: &[(u32, u32, u32)]) -> Vec<u8> {
        let w = &self.pair.inventory().wengines;
        let fields: Vec<_> = weapons
            .iter()
            .map(|&(uid, id, level)| UfsField {
                number: w.items_field,
                value: FieldValue::Message(vec![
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

    pub fn discs_rsp(&mut self, discs: &[(u32, u32, u32)]) -> Vec<u8> {
        let d = &self.pair.inventory().discs;
        let fields: Vec<_> = discs
            .iter()
            .map(|&(uid, id, level)| UfsField {
                number: d.items_field,
                value: FieldValue::Message(disc_ufs(d, uid, id, level)),
            })
            .collect();
        self.encode_session_msg(d.cmd, &fields)
    }

    pub fn agents_rsp(&mut self, agents: &[(u32, u32, u32, &[u32])]) -> Vec<u8> {
        let a = &self.pair.inventory().agents;
        let fields: Vec<_> = agents
            .iter()
            .map(|&(id, level, weapon_uid, discs)| UfsField {
                number: a.items_field,
                value: FieldValue::Message(agent_ufs(a, id, level, weapon_uid, discs)),
            })
            .collect();
        self.encode_session_msg(a.cmd, &fields)
    }

    pub fn player_sync(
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
                bag.push(UfsField {
                    number: sync.discs_field,
                    value: FieldValue::Message(disc_ufs(d, uid, id, level)),
                });
            }
            for &(uid, id, level) in wengines {
                bag.push(UfsField {
                    number: sync.wengines_field,
                    value: FieldValue::Message(vec![
                        varint(w.layout.uid, uid),
                        varint(w.layout.id, id),
                        varint(w.layout.level, level),
                        varint(w.layout.phase, 1),
                        varint(w.layout.modification, 0),
                    ]),
                });
            }
            fields.push(UfsField {
                number: sync.bag_field,
                value: FieldValue::Message(bag),
            });
        }
        if !agents.is_empty() {
            let mut container = Vec::new();
            for &(id, level, weapon_uid, equip_discs) in agents {
                container.push(UfsField {
                    number: sync.agents_field,
                    value: FieldValue::Message(agent_ufs(a, id, level, weapon_uid, equip_discs)),
                });
            }
            fields.push(UfsField {
                number: sync.agents_container_field,
                value: FieldValue::Message(container),
            });
        }
        self.encode_session_msg(sync.cmd, &fields)
    }
}

fn varint(number: u32, value: u32) -> UfsField {
    UfsField {
        number,
        value: FieldValue::Varint(u64::from(value)),
    }
}

pub fn disc_ufs(
    d: &protocol_pair::InventoryResponse<protocol_pair::DiscLayout>,
    uid: u32,
    id: u32,
    level: u32,
) -> Vec<UfsField> {
    let main_stat = match id % 10 {
        2 => 12103,
        3 => 13103,
        _ => 11103,
    };
    let mut out = vec![
        varint(d.layout.uid, uid),
        varint(d.layout.id, id),
        varint(d.layout.level, level),
        UfsField {
            number: d.layout.main_stat,
            value: FieldValue::Message(vec![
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
        out.push(UfsField {
            number: d.layout.sub_stats,
            value: FieldValue::Message(vec![
                varint(d.layout.stat.key, key),
                varint(d.layout.stat.add_value, rolls),
            ]),
        });
    }
    out
}

pub fn agent_ufs(
    a: &protocol_pair::InventoryResponse<protocol_pair::AgentLayout>,
    id: u32,
    level: u32,
    weapon_uid: u32,
    discs: &[u32],
) -> Vec<UfsField> {
    let mut out = vec![
        varint(a.layout.id, id),
        varint(a.layout.level, level),
        varint(a.layout.promotion, 6),
        varint(a.layout.weapon_uid, weapon_uid),
        varint(a.layout.mindscape, 0),
    ];
    for skill_type in [0, 1, 2, 3, 5, 6] {
        out.push(UfsField {
            number: a.layout.skills,
            value: FieldValue::Message(vec![
                varint(a.layout.skill.skill_type, skill_type),
                varint(a.layout.skill.level, 1),
            ]),
        });
    }
    for &uid in discs {
        out.push(UfsField {
            number: a.layout.dressed_equips,
            value: FieldValue::Message(vec![varint(a.layout.dressed_equip.uid, uid)]),
        });
    }
    out
}

fn apply_xor_encode(
    pair: &ProtocolPair,
    schema: &protocol_pair::MessageSchema,
    bytes: &[u8],
) -> Vec<u8> {
    let mut fields = proto::parse_strict(bytes).unwrap();
    fn encode_fields(
        fields: &mut [UfsField],
        pair: &ProtocolPair,
        schema: &protocol_pair::MessageSchema,
    ) {
        for f in fields.iter_mut() {
            let Some(nf) = schema.field(f.number) else {
                continue;
            };
            if nf.is_message() {
                if let FieldValue::Bytes(raw) = &f.value {
                    let nested_schema = pair.schema_by_name(&nf.ty).unwrap();
                    let mut nested = proto::parse_strict(raw).unwrap();
                    encode_fields(&mut nested, pair, nested_schema);
                    f.value = FieldValue::Bytes(proto::serialize(&nested));
                }
            } else if let Some(x) = nf.xor_value
                && let FieldValue::Varint(v) = &mut f.value
            {
                *v ^= u64::from(x);
            }
        }
    }
    encode_fields(&mut fields, pair, schema);
    proto::serialize(&fields)
}

/// Live Import out of date because of one Agent this version does not know.
pub fn unknown_agent_health(id: u32) -> crate::inventory::LiveHealth {
    use crate::export::{UnknownItem, UnknownItems};
    let items = UnknownItems::new([UnknownItem::Agent(id)]).unwrap();
    crate::inventory::LiveHealth::OutOfDate {
        detail: crate::update_notice::cause(&items),
        reason: crate::inventory::OutOfDateReason::UnknownItems(items),
        requires_new_login: true,
    }
}
