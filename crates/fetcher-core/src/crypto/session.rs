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

use crate::crypto::{crandom, mt64, rsa};
use crate::proto::{UfsField, apply_xor, parse_strict};
use crate::wire::RawFrame;
use base64::Engine;
use protocol_pair::ProtocolPair;
use std::collections::VecDeque;

/// An account identity verified directly from the bundled login response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedAccount {
    pub region: String,
    pub uid: u32,
}

impl VerifiedAccount {
    #[must_use]
    pub fn id(&self) -> String {
        format!("{}:{}", self.region, self.uid)
    }
}

/// Why a capture session's account identity could not be verified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnverifiableReason {
    MissingAccountUid,
    FallbackLoginCommand,
    ProtocolMismatch,
}

/// Account identity determined for one capture session at login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountIdentity {
    Verified(VerifiedAccount),
    Unverifiable {
        reason: UnverifiableReason,
        message: String,
    },
}

impl AccountIdentity {
    #[must_use]
    pub fn verified(&self) -> Option<&VerifiedAccount> {
        match self {
            Self::Verified(account) => Some(account),
            Self::Unverifiable { .. } => None,
        }
    }

    fn unverifiable(reason: UnverifiableReason, message: impl Into<String>) -> Self {
        Self::Unverifiable {
            reason,
            message: message.into(),
        }
    }
}

type Pad = [u8; mt64::PAD_SIZE];

const MAX_PENDING_FRAMES: usize = 256;
/// Frames are held for a moment after login. The whole of the game's data
/// for an account takes a few megabytes.
const MAX_PENDING_BYTES: usize = 32 * 1024 * 1024;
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
pub struct SessionPad {
    region: String,
    server_key: u64,
    pad: Pad,
}
#[derive(Debug, Default)]
pub enum KeyRecovery {
    #[default]
    WaitingForLogin,
    RecoveringKey(Box<Handshake>),
    Ready(Box<SessionPad>),
}

impl Handshake {
    /// Brute-force the session pad, using a still-XORed body as the verification
    /// target: the correct pad must make it parse as valid protobuf.
    ///
    /// Returns the seed delta (seconds from the anchor) that worked, and the pad.
    /// None if several do: a wrong pad can make a short message parse by
    /// chance, and the next message tells them apart.
    fn find_pad(&self, raw_body: &[u8], window_secs: i64) -> Option<(i64, Pad)> {
        let mut fitting = (-window_secs..=window_secs).filter_map(|delta| {
            let time = self.anchor.checked_add(delta)?;
            let client_key = crandom::client_rand_key(crandom::seed_from_unix_seconds(time));
            let pad = mt64::generate_pad(self.server_key ^ client_key, true);
            open_with_pad(raw_body, &pad)?;
            // After earlier probes failed, one coincidental protobuf parse
            // must not commit the session. A repeat is not independent evidence.
            let mut earlier = self
                .pending
                .iter()
                .filter(|f| f.body.len() >= MIN_PROBE_BODY)
                .peekable();
            if earlier.peek().is_some()
                && !earlier.any(|f| f.body != raw_body && open_with_pad(&f.body, &pad).is_some())
            {
                return None;
            }
            Some((delta, pad))
        });
        let found = fitting.next()?;
        fitting.next().is_none().then_some(found)
    }

    /// Hold a frame until the pad is known, then try to derive the pad from it.
    fn buffer(&mut self, raw: RawFrame, window_secs: i64) -> Option<Pad> {
        let mut bytes: usize = self.pending.iter().map(|held| held.body.len()).sum();
        while self.pending.len() == MAX_PENDING_FRAMES
            || (bytes + raw.body.len() > MAX_PENDING_BYTES && !self.pending.is_empty())
        {
            bytes -= self.pending.pop_front().map_or(0, |held| held.body.len());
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
    fn from_login_fields(
        pair: &ProtocolPair,
        region_filter: Option<&str>,
        raw_body: &[u8],
        anchor: i64,
    ) -> Option<(Self, Vec<UfsField>)> {
        let b64 = base64::engine::general_purpose::STANDARD;

        for (region, seed) in pair.regions() {
            if let Some(filter) = region_filter
                && !filter.eq_ignore_ascii_case(region)
            {
                continue;
            }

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
                let recovery = Self::RecoveringKey(Box::new(Handshake {
                    region: region.to_owned(),
                    server_key,
                    anchor,
                    pending: VecDeque::new(),
                }));
                return Some((recovery, fields));
            }
        }
        None
    }

    /// Recognize a login response in a still-XORed body by testing each
    /// region's initial pad. RSA decryption of the candidate `server_rand_key`
    /// field is the validity check, so false positives are effectively
    /// impossible.
    ///
    /// Returns a state that knows its region and server key and is waiting
    /// to recover the client key.
    #[cfg(test)]
    pub fn from_login(
        pair: &ProtocolPair,
        region_filter: Option<&str>,
        raw_body: &[u8],
        anchor: i64,
    ) -> Option<Self> {
        Self::from_login_fields(pair, region_filter, raw_body, anchor).map(|(r, _)| r)
    }

    /// Recognize a login frame and verify account identity from the bundled
    /// login schema.
    pub fn from_login_frame(
        pair: &ProtocolPair,
        region_filter: Option<&str>,
        raw: &RawFrame,
        anchor: i64,
    ) -> Option<(Self, AccountIdentity)> {
        let (recovery, mut fields) =
            Self::from_login_fields(pair, region_filter, &raw.body, anchor)?;
        let region = recovery.region().unwrap_or("?");
        let account = extract_account_identity(pair, region, raw.cmd, &mut fields);
        Some((recovery, account))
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
                    *self = Self::Ready(Box::new(SessionPad {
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

fn extract_account_identity(
    pair: &ProtocolPair,
    region: &str,
    cmd: u16,
    fields: &mut [UfsField],
) -> AccountIdentity {
    if cmd != pair.login_command() {
        return AccountIdentity::unverifiable(
            UnverifiableReason::FallbackLoginCommand,
            format!(
                "login arrived on unbundled command {cmd}; expected {}",
                pair.login_command()
            ),
        );
    }
    let login = pair.login();
    let Some(uid_field) = login.uid_field else {
        return AccountIdentity::unverifiable(
            UnverifiableReason::ProtocolMismatch,
            "bundled protocol does not identify login account UID field",
        );
    };
    let Some(schema) = pair.schema_by_cmd(cmd) else {
        return AccountIdentity::unverifiable(
            UnverifiableReason::ProtocolMismatch,
            format!("missing schema for login command {cmd}"),
        );
    };
    if let Err(err) = apply_xor(fields, pair, schema) {
        return AccountIdentity::unverifiable(
            UnverifiableReason::ProtocolMismatch,
            format!("login protobuf schema mismatch: {err}"),
        );
    }
    if let Some(status_field) = login.status_field
        && let Some(field) = fields.iter().rev().find(|f| f.number == status_field)
    {
        let Some(status) = field.as_varint() else {
            return AccountIdentity::unverifiable(
                UnverifiableReason::ProtocolMismatch,
                "invalid login response status wire type",
            );
        };
        if status != 0 {
            return AccountIdentity::unverifiable(
                UnverifiableReason::MissingAccountUid,
                format!("login response returned status {}", status.cast_signed()),
            );
        }
    }
    match fields.iter().rev().find(|f| f.number == uid_field) {
        None => AccountIdentity::unverifiable(
            UnverifiableReason::MissingAccountUid,
            "login response omitted account UID",
        ),
        Some(field) => match field.as_u32() {
            None => AccountIdentity::unverifiable(
                UnverifiableReason::ProtocolMismatch,
                "login account UID field has unexpected wire type or overflow",
            ),
            Some(0) => AccountIdentity::unverifiable(
                UnverifiableReason::MissingAccountUid,
                "login response carried zero account UID",
            ),
            Some(uid) => AccountIdentity::Verified(VerifiedAccount {
                region: region.to_owned(),
                uid,
            }),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::embedded_pair;
    use crate::testutil::{login_body, session_body};

    #[test]
    fn full_key_derivation_roundtrip() {
        let pair = embedded_pair();
        let anchor: i64 = 1_750_000_000;
        let (region, _) = pair.regions().next().unwrap();
        let server_key: u64 = 0xFEDC_BA98_7654_3210;

        let mut recovery =
            KeyRecovery::from_login(pair, None, &login_body(region, server_key), anchor)
                .expect("server key extraction failed");
        assert_eq!(recovery.region(), Some(region));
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
    fn conflicting_login_frames_require_independent_confirmation() {
        let pair = embedded_pair();
        let anchor = 1_750_000_000;
        let server_key = 0x0123_4567_89AB_CDEF;
        let mut recovery =
            KeyRecovery::from_login(pair, None, &login_body("Europe", server_key), anchor).unwrap();
        // An earlier substantial message could not be decoded. A later
        // isolated match, even if repeated, must not release the backlog.
        let frame = |cmd, body| RawFrame { cmd, body };
        let (_, other, _) = session_body(server_key, anchor + 100);
        assert!(recovery.accept(frame(1, other), 0).is_empty());
        let (_, raw, pad) = session_body(server_key, anchor);
        for cmd in [2, 3] {
            assert!(recovery.accept(frame(cmd, raw.clone()), 0).is_empty());
        }
        assert!(!recovery.ready());
        let mut distinct = raw;
        *distinct.last_mut().unwrap() ^= 1;
        let released = recovery.accept(frame(4, distinct), 0);
        assert_eq!(
            released.iter().map(|f| f.cmd).collect::<Vec<_>>(),
            [1, 2, 3, 4]
        );
        assert_eq!(recovery.active_pad(), Some(&pad));
    }

    #[test]
    fn frames_held_for_the_key_are_limited_in_size() {
        let mut handshake = Handshake {
            region: "Europe".into(),
            server_key: 1,
            anchor: 0,
            pending: VecDeque::new(),
        };
        for cmd in 0..40 {
            let raw = RawFrame {
                cmd,
                body: vec![0xFF; MAX_PENDING_BYTES / 16],
            };
            assert!(handshake.buffer(raw, 0).is_none());
        }
        assert_eq!(handshake.pending.len(), 16);
        assert_eq!(handshake.pending.back().unwrap().cmd, 39);
    }

    #[test]
    fn derivation_fails_outside_window() {
        let pair = embedded_pair();
        let anchor: i64 = 1_750_000_000;
        let (region, _) = pair.regions().next().unwrap();
        let server_key: u64 = 0x0123_4567_89AB_CDEF;
        let mut recovery =
            KeyRecovery::from_login(pair, Some(region), &login_body(region, server_key), anchor)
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

    #[test]
    fn login_account_identity_requires_bundled_command_zero_status_and_nonzero_uid() {
        use crate::testutil::login_body_with_account;
        let pair = embedded_pair();
        let anchor: i64 = 1_750_000_000;
        let server_key: u64 = 0x1111_2222_3333_4444;
        let cmd = pair.login_command();

        // Verified: bundled command, zero status (omitted or explicit), nonzero UID.
        let raw = RawFrame {
            cmd,
            body: login_body_with_account("Europe", server_key, Some(10001234), Some(0)),
        };
        let (_, account) = KeyRecovery::from_login_frame(pair, None, &raw, anchor).unwrap();
        assert_eq!(
            account,
            AccountIdentity::Verified(VerifiedAccount {
                region: "Europe".into(),
                uid: 10001234,
            })
        );
        assert_eq!(
            account.verified().map(VerifiedAccount::id).as_deref(),
            Some("Europe:10001234")
        );

        // Missing or zero UID -> Unverifiable(MissingAccountUid).
        let raw_missing = RawFrame {
            cmd,
            body: login_body("Europe", server_key),
        };
        let (_, account) = KeyRecovery::from_login_frame(pair, None, &raw_missing, anchor).unwrap();
        assert!(matches!(
            account,
            AccountIdentity::Unverifiable {
                reason: UnverifiableReason::MissingAccountUid,
                ..
            }
        ));

        let raw_zero = RawFrame {
            cmd,
            body: login_body_with_account("Europe", server_key, Some(0), Some(0)),
        };
        let (_, account) = KeyRecovery::from_login_frame(pair, None, &raw_zero, anchor).unwrap();
        assert!(matches!(
            account,
            AccountIdentity::Unverifiable {
                reason: UnverifiableReason::MissingAccountUid,
                ..
            }
        ));

        // Nonzero status -> Unverifiable even if UID is populated.
        let raw_err = RawFrame {
            cmd,
            body: login_body_with_account("Europe", server_key, Some(10001234), Some(1)),
        };
        let (_, account) = KeyRecovery::from_login_frame(pair, None, &raw_err, anchor).unwrap();
        assert!(matches!(
            account,
            AccountIdentity::Unverifiable {
                reason: UnverifiableReason::MissingAccountUid,
                ..
            }
        ));

        // Fallback login command -> Unverifiable(FallbackLoginCommand) even with UID field.
        let raw_fallback = RawFrame {
            cmd: 60000,
            body: login_body_with_account("Europe", server_key, Some(10001234), Some(0)),
        };
        let (_, account) =
            KeyRecovery::from_login_frame(pair, None, &raw_fallback, anchor).unwrap();
        assert!(matches!(
            account,
            AccountIdentity::Unverifiable {
                reason: UnverifiableReason::FallbackLoginCommand,
                ..
            }
        ));

        // Corrupt UID wire type on bundled login command -> ProtocolMismatch.
        let (_, seed) = pair.regions().find(|(name, _)| *name == "Europe").unwrap();
        let mut mismatch_plain = login_body("Europe", server_key);
        mt64::xor_with_pad(&mut mismatch_plain, &mt64::generate_pad(seed, false));
        let uid_field = pair.login().uid_field.unwrap();
        crate::proto::write_tag(&mut mismatch_plain, uid_field, 2);
        crate::proto::write_varint(&mut mismatch_plain, 3);
        mismatch_plain.extend_from_slice(b"bad");
        mt64::xor_with_pad(&mut mismatch_plain, &mt64::generate_pad(seed, false));
        let (_, account) = KeyRecovery::from_login_frame(
            pair,
            None,
            &RawFrame {
                cmd,
                body: mismatch_plain,
            },
            anchor,
        )
        .unwrap();
        assert!(matches!(
            account,
            AccountIdentity::Unverifiable {
                reason: UnverifiableReason::ProtocolMismatch,
                ..
            }
        ));
    }

    #[test]
    fn a_wrong_key_that_fits_the_first_message_by_chance_is_not_accepted() {
        let mut wrong = 0;
        let mut unknown = 0;
        for login in 0..300 {
            let anchor = 1_766_000_000 + login;
            let (_, first, pad) = session_body(11, anchor);
            let mut second = b"\x08\x01\x12\x24an unrelated message of the same login".to_vec();
            second.truncate(2 + 2 + 0x24);
            mt64::xor_with_pad(&mut second, &pad);
            let mut handshake = Handshake {
                region: "Europe".into(),
                server_key: 11,
                anchor,
                pending: VecDeque::new(),
            };
            let found = [first, second]
                .into_iter()
                .find_map(|body| handshake.buffer(RawFrame { cmd: 1, body }, 10));
            match found {
                Some(found) if found == pad => {}
                Some(_) => wrong += 1,
                None => unknown += 1,
            }
        }
        assert_eq!((wrong, unknown), (0, 0), "of 300 logins");
    }
}
