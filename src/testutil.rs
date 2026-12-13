//! Fixtures and frame builders shared by tests across modules.
use crate::assets::embedded_pair;
use crate::capture::{CaptureError, DatagramSource, Poll, TimedDatagram};
use crate::crypto::{crandom, mt64, rsa};
use crate::frame::UdpDatagram;
use crate::proto::{write_tag, write_varint};
use base64::Engine;
use std::cell::Cell;
use std::rc::Rc;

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

/// A datagram source that replays a script, then ends. Records whether it
/// was finished, so tests can check cleanup after the source was moved away.
pub struct ScriptedSource {
    steps: std::collections::VecDeque<Result<Poll, CaptureError>>,
    finish_error: Option<&'static str>,
    finished: Rc<Cell<bool>>,
}

impl ScriptedSource {
    pub fn new(steps: impl IntoIterator<Item = Result<Poll, CaptureError>>) -> Self {
        Self {
            steps: steps.into_iter().collect(),
            finish_error: None,
            finished: Rc::default(),
        }
    }

    /// The fixture's datagrams, all arriving at its anchor time.
    pub fn fixture() -> Self {
        Self::new(datagrams(&fixture()).into_iter().map(Ok))
    }

    /// Fail `finish` with a backend error carrying `message`.
    #[must_use]
    pub fn failing_finish(mut self, message: &'static str) -> Self {
        self.finish_error = Some(message);
        self
    }

    /// Becomes `true` once the source is finished.
    pub fn finished(&self) -> Rc<Cell<bool>> {
        Rc::clone(&self.finished)
    }
}

impl DatagramSource for ScriptedSource {
    fn poll(&mut self) -> Result<Poll, CaptureError> {
        self.steps.pop_front().unwrap_or(Ok(Poll::Ended))
    }

    fn finish(&mut self) -> Result<(), CaptureError> {
        self.finished.set(true);
        self.finish_error
            .map_or(Ok(()), |message| Err(CaptureError::Backend(message.into())))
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
