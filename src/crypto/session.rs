//! Key recovery state machine: XOR pads and session-key derivation.
//!
//! Protocol flow (as reverse-engineered by the ReversedRooms community):
//! 1. Before auth, bodies are XORed with a *region-specific* pad derived from a
//!    seed in the game's dispatch config (MT19937_64, little-endian storage).
//! 2. `PlayerGetTokenScRsp` carries the server's random key, RSA-encrypted with
//!    the client's static public key — decryptable by us.
//! 3. The client generated its own random key from a time-seeded .NET Random, so
//!    we brute-force it over a small window around the capture timestamp.
//! 4. After auth, both directions use one session pad: MT19937_64 seeded with
//!    `client_rand ^ server_rand` (big-endian storage).

use crate::assets::Datamine;
use crate::crypto::{crandom, mt64, rsa};
use crate::proto::{UfsField, parse_strict};
use crate::wire::RawFrame;
use base64::Engine;
use std::collections::VecDeque;

type Pad = [u8; mt64::PAD_SIZE];

const MAX_PENDING_FRAMES: usize = 256;
/// Shorter bodies parse as protobuf under too many wrong pads to verify a key.
const MIN_PROBE_BODY: usize = 32;

/// XOR a copy of `raw_body` with `pad` and parse it as strict protobuf.
fn open_with_pad(raw_body: &[u8], pad: &Pad) -> Option<Vec<UfsField>> {
    let mut dec = raw_body.to_vec();
    mt64::xor_with_pad(&mut dec, pad);
    parse_strict(&dec).ok()
}

#[derive(Debug)]
pub struct Handshake {
    region: String,
    server_key: u64,
    anchor: i64,
    pending: VecDeque<RawFrame>,
}
#[derive(Debug)]
pub struct RecoveredKey {
    region: String,
    server_key: u64,
    pad: Pad,
}
#[derive(Debug, Default)]
pub enum KeyRecovery {
    #[default]
    WaitingForLogin,
    RecoveringKey(Box<Handshake>),
    Ready(Box<RecoveredKey>),
}

impl Handshake {
    /// Brute-force the session pad, using a still-XORed body as the verification
    /// target: the correct pad must make it parse as valid protobuf.
    ///
    /// Returns the seed delta (seconds from the anchor) that worked, and the pad.
    fn find_pad(&self, raw_body: &[u8], window_secs: i64) -> Option<(i64, Pad)> {
        (-window_secs..=window_secs).find_map(|delta| {
            let time = self.anchor.checked_add(delta)?;
            let client_key = crandom::client_rand_key(crandom::seed_from_unix_seconds(time));
            let pad = mt64::generate_pad(self.server_key ^ client_key, true);
            open_with_pad(raw_body, &pad).map(|_| (delta, pad))
        })
    }

    /// Hold a frame until the pad is known, then try to derive the pad from it.
    fn buffer(&mut self, raw: RawFrame, window_secs: i64) -> Option<Pad> {
        if self.pending.len() == MAX_PENDING_FRAMES {
            self.pending.pop_front();
            tracing::warn!("dropping oldest buffered message during key recovery");
        }
        let found = (raw.body.len() >= MIN_PROBE_BODY)
            .then(|| self.find_pad(&raw.body, window_secs))
            .flatten();
        self.pending.push_back(raw);
        let (delta, pad) = found?;
        tracing::info!("session key derived at delta={delta}s");
        Some(pad)
    }
}

impl KeyRecovery {
    /// Recognize a login response in a still-XORed body by testing each
    /// region's initial pad. RSA decryption of the candidate `server_rand_key`
    /// field is the validity check, so false positives are effectively
    /// impossible.
    ///
    /// Returns a state that knows its region and server key and is waiting
    /// to recover the client key.
    pub fn from_login(
        datamine: &Datamine,
        region_filter: Option<&str>,
        raw_body: &[u8],
        anchor: i64,
    ) -> Option<Self> {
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
            let Some(fields) = open_with_pad(raw_body, &pad) else {
                continue;
            };

            let server_key = fields.iter().find_map(|f| {
                let decoded = b64.decode(f.as_bytes()?).ok()?;
                let plain = rsa::decrypt_pkcs1v15(&decoded)?;
                Some(u64::from_le_bytes(plain.as_slice().try_into().ok()?))
            });
            if let Some(server_key) = server_key {
                return Some(Self::RecoveringKey(Box::new(Handshake {
                    region: region.clone(),
                    server_key,
                    anchor,
                    pending: VecDeque::new(),
                })));
            }
        }
        None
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

    /// Inventory decoding is available only after key recovery.
    #[must_use]
    pub fn active_pad(&self) -> Option<&Pad> {
        match self {
            Self::WaitingForLogin | Self::RecoveringKey(_) => None,
            Self::Ready(r) => Some(&r.pad),
        }
    }

    pub fn region(&self) -> Option<&str> {
        match self {
            Self::WaitingForLogin => None,
            Self::RecoveringKey(h) => Some(&h.region),
            Self::Ready(r) => Some(&r.region),
        }
    }
    pub fn server_key(&self) -> Option<u64> {
        match self {
            Self::WaitingForLogin => None,
            Self::RecoveringKey(h) => Some(h.server_key),
            Self::Ready(r) => Some(r.server_key),
        }
    }

    /// Take one frame and return the frames that can now be decoded.
    ///
    /// Frames seen while the client key is still unknown are buffered; the
    /// first one that verifies a candidate pad releases the whole backlog.
    pub fn accept(&mut self, raw: RawFrame, window_secs: i64) -> Vec<RawFrame> {
        match std::mem::take(self) {
            Self::WaitingForLogin => Vec::new(),
            ready @ Self::Ready(_) => {
                *self = ready;
                vec![raw]
            }
            Self::RecoveringKey(mut handshake) => match handshake.buffer(raw, window_secs) {
                Some(pad) => {
                    let Handshake {
                        region,
                        server_key,
                        pending,
                        ..
                    } = *handshake;
                    *self = Self::Ready(Box::new(RecoveredKey {
                        region,
                        server_key,
                        pad,
                    }));
                    pending.into()
                }
                None => {
                    *self = Self::RecoveringKey(handshake);
                    Vec::new()
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{write_tag, write_varint};

    /// A login response body as the server would send it for `region`.
    fn login_body(region: &str, server_key: u64) -> Vec<u8> {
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
    fn session_body(server_key: u64, client_time: i64) -> (Vec<u8>, Vec<u8>, Pad) {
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

    #[test]
    fn full_key_derivation_roundtrip() {
        let datamine = Datamine::get();
        let anchor: i64 = 1_750_000_000;
        let region = datamine.xor_seeds.keys().next().unwrap();
        let server_key: u64 = 0xFEDC_BA98_7654_3210;

        let mut recovery =
            KeyRecovery::from_login(datamine, None, &login_body(region, server_key), anchor)
                .expect("server key extraction failed");
        assert_eq!(recovery.region(), Some(region.as_str()));
        assert_eq!(recovery.server_key(), Some(server_key));
        assert!(recovery.authed());
        assert!(!recovery.ready());

        // Anchor time T, client Random seeded at T + 3.
        let (plain, raw, pad) = session_body(server_key, anchor + 3);
        let KeyRecovery::RecoveringKey(handshake) = &recovery else {
            panic!("login must wait for key recovery");
        };
        assert_eq!(
            handshake.find_pad(&raw, 10).map(|(delta, _)| delta),
            Some(3)
        );

        // A frame too short to verify a pad is held, then released in order.
        let short = RawFrame {
            cmd: 1,
            body: vec![0; MIN_PROBE_BODY - 1],
        };
        assert!(recovery.accept(short, 10).is_empty());
        let released = recovery.accept(
            RawFrame {
                cmd: 2,
                body: raw.clone(),
            },
            10,
        );
        assert_eq!(
            released.iter().map(|frame| frame.cmd).collect::<Vec<_>>(),
            [1, 2]
        );
        assert!(recovery.ready());
        assert_eq!(recovery.active_pad(), Some(&pad));

        // Decoding with the active pad recovers the plaintext.
        let mut dec = raw;
        mt64::xor_with_pad(&mut dec, recovery.active_pad().unwrap());
        assert_eq!(dec, plain);
    }

    #[test]
    fn derivation_fails_outside_window() {
        let datamine = Datamine::get();
        let anchor: i64 = 1_750_000_000;
        let region = datamine.xor_seeds.keys().next().unwrap();
        let server_key: u64 = 0x0123_4567_89AB_CDEF;
        let mut recovery = KeyRecovery::from_login(
            datamine,
            Some(region),
            &login_body(region, server_key),
            anchor,
        )
        .unwrap();

        // Client seeded 100s after anchor — outside a ±5s window.
        let (_, raw, _) = session_body(server_key, anchor + 100);
        assert!(
            recovery
                .accept(RawFrame { cmd: 1, body: raw }, 5)
                .is_empty()
        );
        assert!(recovery.authed());
        assert!(!recovery.ready());
    }
}
