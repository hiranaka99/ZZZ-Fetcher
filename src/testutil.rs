//! Fixtures and frame builders shared by tests across modules.
use crate::assets::Datamine;
use crate::crypto::{crandom, mt64, rsa};
use crate::frame::UdpDatagram;
use crate::proto::{write_tag, write_varint};
use base64::Engine;

/// A login response body as the server would send it for `region`.
pub fn login_body(region: &str, server_key: u64) -> Vec<u8> {
    let seed = u64::from_str_radix(&Datamine::get().xor_seeds[region], 16).unwrap();
    let ciphertext = rsa::testutil::encrypt_pkcs1v15(&server_key.to_le_bytes());
    let b64_ct = base64::engine::general_purpose::STANDARD.encode(&ciphertext);
    // ScRsp body: field 6 (string) = b64 ciphertext, field 7 (string) = sign.
    let mut body = Vec::new();
    write_tag(&mut body, 6, 2);
    write_varint(&mut body, b64_ct.len() as u64);
    body.extend_from_slice(b64_ct.as_bytes());
    write_tag(&mut body, 7, 2);
    write_varint(&mut body, 4);
    body.extend_from_slice(b"sign");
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
