//! Per-capture session state: XOR pads and key derivation.
//!
//! Protocol flow (as reverse-engineered by the ReversedRooms community):
//! 1. Before auth, bodies are XORed with a *region-specific* pad derived from a
//!    seed in the game's dispatch config (MT19937_64, little-endian storage).
//! 2. `PlayerGetTokenScRsp` carries the server's random key, RSA-encrypted with
//!    the client's static public key — decryptable by us.
//! 3. The client generated its own random key from a time-seeded .NET Random, so
//!    we brute-force it over a small window around the capture timestamp.
//! 4. After auth, both directions use one pad: MT19937_64 seeded with
//!    `client_rand ^ server_rand` (big-endian storage).

use crate::assets::Datamine;
use crate::crypto::{crandom, mt64, rsa};
use crate::proto::parse_strict;
use base64::Engine;

const MAX_PENDING_FRAMES: usize = 256;
#[derive(Debug)]
pub struct Handshake {
    region: String,
    server_key: u64,
    anchor: i64,
    pending: std::collections::VecDeque<crate::wire::RawFrame>,
}
#[derive(Debug)]
pub struct ReadySession {
    region: String,
    server_key: u64,
    pad: [u8; mt64::PAD_SIZE],
}
#[derive(Debug, Default)]
pub enum Session {
    #[default]
    WaitingForLogin,
    Recovering(Box<Handshake>),
    Ready(Box<ReadySession>),
}

impl Session {
    #[must_use]
    pub fn new() -> Self {
        Self::WaitingForLogin
    }

    /// The server random key has been extracted (auth handshake seen).
    #[must_use]
    pub fn authed(&self) -> bool {
        !matches!(self, Self::WaitingForLogin)
    }

    /// The session pad is ready; all bodies can be decoded.
    #[must_use]
    pub fn ready(&self) -> bool {
        matches!(self, Self::Ready(_))
    }

    /// Inventory decoding is available only after session recovery.
    #[must_use]
    pub fn active_pad(&self) -> Option<&[u8; mt64::PAD_SIZE]> {
        match self {
            Self::WaitingForLogin => None,
            Self::Recovering(_) => None,
            Self::Ready(s) => Some(&s.pad),
        }
    }

    pub fn region(&self) -> Option<&str> {
        match self {
            Self::WaitingForLogin => None,
            Self::Recovering(h) => Some(&h.region),
            Self::Ready(s) => Some(&s.region),
        }
    }
    pub fn server_key(&self) -> Option<u64> {
        match self {
            Self::WaitingForLogin => None,
            Self::Recovering(h) => Some(h.server_key),
            Self::Ready(s) => Some(s.server_key),
        }
    }
    pub fn accept(
        &mut self,
        raw: crate::wire::RawFrame,
        window: i64,
    ) -> Vec<crate::wire::RawFrame> {
        if self.ready() {
            return vec![raw];
        }
        let Self::Recovering(h) = self else {
            return Vec::new();
        };
        if h.pending.len() == MAX_PENDING_FRAMES {
            h.pending.pop_front();
            tracing::warn!("dropping oldest buffered message during session recovery");
        }
        h.pending.push_back(raw);
        let Some(last) = h.pending.back() else {
            return Vec::new();
        };
        if last.body.len() < 32 {
            return Vec::new();
        }
        // Take ownership before derivation transitions the state.
        let mut pending = std::mem::take(&mut h.pending);
        let body = &pending.back().unwrap().body;
        if let Some(delta) = self.try_derive_session_key(body, window) {
            tracing::info!("session key derived at delta={delta}s");
            pending.drain(..).collect()
        } else {
            if let Self::Recovering(h) = self {
                h.pending = pending;
            }
            Vec::new()
        }
    }

    /// Try to extract the server random key from a still-XORed ScRsp body by
    /// testing each region's initial pad. RSA decryption of the candidate
    /// `server_rand_key` field is the validity check, so false positives are
    /// effectively impossible.
    ///
    /// Returns `(region, server_rand_key)` on success and updates session state.
    pub fn try_extract_server_key(
        &mut self,
        datamine: &Datamine,
        region_filter: Option<&str>,
        raw_body: &[u8],
        anchor: i64,
    ) -> Option<(String, u64)> {
        let b64 = base64::engine::general_purpose::STANDARD;

        for (region, seed_hex) in &datamine.xor_seeds {
            if let Some(filter) = region_filter
                && !filter.eq_ignore_ascii_case(region)
            {
                continue;
            }
            let Ok(seed) = u64::from_str_radix(seed_hex, 16) else {
                tracing::warn!("region {region}: bad seed {seed_hex}");
                continue;
            };

            let pad = mt64::generate_pad(seed, false);
            let mut dec = raw_body.to_vec();
            mt64::xor_with_pad(&mut dec, &pad);

            let Ok(fields) = parse_strict(&dec) else {
                continue;
            };

            for f in &fields {
                let Some(bytes) = f.as_bytes() else {
                    continue;
                };
                let Ok(decoded) = b64.decode(bytes) else {
                    continue;
                };
                if decoded.len() != rsa::KEY_SIZE {
                    continue;
                }
                let Some(plain) = rsa::decrypt_pkcs1v15(&decoded) else {
                    continue;
                };
                let Ok(key_bytes) = plain.as_slice().try_into() else {
                    continue;
                };

                let key = u64::from_le_bytes(key_bytes);
                *self = Self::Recovering(Box::new(Handshake {
                    region: region.clone(),
                    server_key: key,
                    anchor,
                    pending: Default::default(),
                }));
                return Some((region.clone(), key));
            }
        }
        None
    }

    /// Brute-force the session key, using a still-XORed body as the verification
    /// target: the correct pad must make it parse as valid protobuf.
    ///
    /// Returns the seed delta (seconds) that worked, and updates session state.
    pub fn try_derive_session_key(&mut self, raw_body: &[u8], window_secs: i64) -> Option<i64> {
        let Self::Recovering(handshake) = self else {
            return None;
        };
        let server = handshake.server_key;

        for delta in -window_secs..=window_secs {
            let Some(time) = handshake.anchor.checked_add(delta) else {
                continue;
            };
            let seed = crandom::seed_from_unix_seconds(time);
            let client_key = crandom::client_rand_key(seed);
            let key = server ^ client_key;

            let pad = mt64::generate_pad(key, true);
            let mut dec = raw_body.to_vec();
            mt64::xor_with_pad(&mut dec, &pad);

            if parse_strict(&dec).is_ok() {
                let region = handshake.region.clone();
                *self = Self::Ready(Box::new(ReadySession {
                    region,
                    server_key: server,
                    pad,
                }));
                return Some(delta);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::mt64;
    use crate::proto::{write_tag, write_varint};

    #[test]
    fn full_key_derivation_roundtrip() {
        let datamine = Datamine::load();
        let mut session = Session::new();
        let anchor: i64 = 1_750_000_000;

        // Pick a region and its initial pad.
        let (region, seed_hex) = datamine.xor_seeds.iter().next().unwrap();
        let seed = u64::from_str_radix(seed_hex, 16).unwrap();
        let initial_pad = mt64::generate_pad(seed, false);

        // Server random key, RSA-encrypted like the real ScRsp.
        let server_key: u64 = 0xFEDC_BA98_7654_3210;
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

        // XOR with the initial pad (as the server would).
        let mut raw = body.clone();
        mt64::xor_with_pad(&mut raw, &initial_pad);

        let (got_region, got_key) = session
            .try_extract_server_key(&datamine, None, &raw, anchor)
            .expect("server key extraction failed");
        assert_eq!(got_region, *region);
        assert_eq!(got_key, server_key);
        assert!(session.authed());
        assert!(!session.ready());

        // Session: anchor time T, client Random seeded at T + 3.
        let client_seed = crandom::seed_from_unix_seconds(anchor + 3);
        let client_key = crandom::client_rand_key(client_seed);
        let session_key = server_key ^ client_key;
        let session_pad = mt64::generate_pad(session_key, true);

        // A post-auth message body (any valid protobuf works as the target).
        let mut msg = Vec::new();
        write_tag(&mut msg, 1, 0);
        write_varint(&mut msg, 12345);
        write_tag(&mut msg, 2, 2);
        write_varint(&mut msg, 3);
        msg.extend_from_slice(b"abc");
        let mut raw_msg = msg.clone();
        mt64::xor_with_pad(&mut raw_msg, &session_pad);

        let delta = session
            .try_derive_session_key(&raw_msg, 10)
            .expect("session key derivation failed");
        assert_eq!(delta, 3);
        assert!(session.ready());
        assert_eq!(session.active_pad(), Some(&session_pad));

        // Decoding with the active pad recovers the plaintext.
        let mut dec = raw_msg;
        mt64::xor_with_pad(&mut dec, session.active_pad().unwrap());
        assert_eq!(dec, msg);
    }

    #[test]
    fn derivation_fails_outside_window() {
        let datamine = Datamine::load();
        let mut session = Session::new();
        let anchor: i64 = 1_750_000_000;
        let (region, seed_hex) = datamine.xor_seeds.iter().next().unwrap();
        let seed = u64::from_str_radix(seed_hex, 16).unwrap();
        let pad = mt64::generate_pad(seed, false);

        let server_key: u64 = 0x0123_4567_89AB_CDEF;
        let ct = rsa::testutil::encrypt_pkcs1v15(&server_key.to_le_bytes());
        let b64_ct = base64::engine::general_purpose::STANDARD.encode(&ct);
        let mut body = Vec::new();
        write_tag(&mut body, 6, 2);
        write_varint(&mut body, b64_ct.len() as u64);
        body.extend_from_slice(b64_ct.as_bytes());
        let mut raw = body;
        mt64::xor_with_pad(&mut raw, &pad);

        session
            .try_extract_server_key(&datamine, Some(region), &raw, anchor)
            .unwrap();

        // Client seeded 100s after anchor — outside a ±5s window.
        let client_seed = crandom::seed_from_unix_seconds(anchor + 100);
        let client_key = crandom::client_rand_key(client_seed);
        let key = server_key ^ client_key;
        let sp = mt64::generate_pad(key, true);

        let mut msg = Vec::new();
        write_tag(&mut msg, 1, 0);
        write_varint(&mut msg, 42);
        // pad with a second field so the body is non-trivial
        write_tag(&mut msg, 3, 0);
        write_varint(&mut msg, 7);
        let mut raw_msg = msg;
        mt64::xor_with_pad(&mut raw_msg, &sp);

        assert!(session.try_derive_session_key(&raw_msg, 5).is_none());
        assert!(!session.ready());
    }
}
