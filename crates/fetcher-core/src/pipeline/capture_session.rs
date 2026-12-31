//! Capture-session ownership: login probing, connection retirement, and key
//! recovery coordination for incoming frames.

use crate::assets::embedded_pair;
use crate::crypto::mt64;
use crate::crypto::session::{AccountIdentity, KeyRecovery};
use crate::kcp::ConnectionId;
use crate::wire::RawFrame;
use protocol_pair::ProtocolPair;
use std::collections::BTreeSet;
use std::ops::RangeInclusive;

/// Default brute-force window around the anchor time (seconds).
pub const DEFAULT_BRUTE_WINDOW: i64 = 10;

/// Body sizes worth an RSA probe, also under the bundled login command: a body
/// of several megabytes could name tens of thousands of keys to try. The server
/// key alone needs 175 bytes (a tag, a two-byte length and the 172 base64
/// characters of an RSA-1024 block); real responses are far below the upper
/// bound.
const LOGIN_BODY_LEN: RangeInclusive<usize> = 175..=8192;

#[derive(Debug, Clone)]
pub struct CaptureSessionConfig {
    pub region_filter: Option<String>,
    pub anchor_override: Option<i64>,
    pub brute_window: i64,
}

impl Default for CaptureSessionConfig {
    fn default() -> Self {
        Self {
            region_filter: None,
            anchor_override: None,
            brute_window: DEFAULT_BRUTE_WINDOW,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    WaitingForLogin,
    RecoveringKey,
    Ready,
}

#[derive(Debug, PartialEq, Eq)]
pub struct NewCaptureSession {
    pub number: u64,
    pub region: String,
    pub retired_connection: Option<ConnectionId>,
    pub account: AccountIdentity,
}

#[derive(Debug, PartialEq, Eq)]
pub enum FrameOutcome {
    Login(Option<NewCaptureSession>),
    Frames(Vec<RawFrame>),
    Ignored,
}

/// Owns login detection, connection retirement, and key recovery for one run.
#[derive(Debug)]
pub struct CaptureSession {
    config: CaptureSessionConfig,
    pair: &'static ProtocolPair,
    recovery: KeyRecovery,
    #[cfg(test)]
    account: Option<AccountIdentity>,
    active_connection: Option<ConnectionId>,
    retired_connections: BTreeSet<ConnectionId>,
    session_number: u64,
}

impl CaptureSession {
    #[must_use]
    pub fn new(config: CaptureSessionConfig) -> Self {
        Self {
            config,
            pair: embedded_pair(),
            recovery: KeyRecovery::default(),
            #[cfg(test)]
            account: None,
            active_connection: None,
            retired_connections: BTreeSet::new(),
            session_number: 0,
        }
    }

    /// Accept one incoming framed game message and advance capture-session state.
    pub fn accept(
        &mut self,
        connection: ConnectionId,
        raw: RawFrame,
        arrival_unix: i64,
    ) -> FrameOutcome {
        if self.retired_connections.contains(&connection) {
            return FrameOutcome::Ignored;
        }
        if let Some(outcome) = self.try_login(connection, &raw, arrival_unix) {
            return outcome;
        }
        if self.active_connection != Some(connection) {
            return FrameOutcome::Ignored;
        }
        FrameOutcome::Frames(self.recovery.accept(raw, self.config.brute_window))
    }

    /// Probe `raw` as a login response when the command ID matches or the
    /// connection/state warrants a size-based RSA check.
    fn try_login(
        &mut self,
        connection: ConnectionId,
        raw: &RawFrame,
        arrival_unix: i64,
    ) -> Option<FrameOutcome> {
        let bundled_command = self.pair.login_command();
        let expected = raw.cmd == bundled_command;
        let new_connection = self.active_connection != Some(connection);
        // A game update can renumber the login command. Until key recovery
        // starts on this connection, probe any plausibly sized body.
        let plausible = LOGIN_BODY_LEN.contains(&raw.body.len());
        if !expected && !(plausible && (new_connection || !self.recovery.authed())) {
            return None;
        }
        let anchor = self.config.anchor_override.unwrap_or(arrival_unix);
        let login = plausible.then(|| {
            KeyRecovery::from_login_frame(
                self.pair,
                self.config.region_filter.as_deref(),
                raw,
                anchor,
            )
        });
        let Some((login, account)) = login.flatten() else {
            if expected {
                tracing::warn!(
                    "login response could not be validated; check region/protocol compatibility"
                );
                return Some(FrameOutcome::Ignored);
            }
            return None;
        };
        if !expected {
            tracing::warn!(
                "login command {} differs from bundled {bundled_command}; update protocol assets if inventory is unavailable",
                raw.cmd,
            );
        }
        Some(FrameOutcome::Login(
            self.apply_login(connection, login, account),
        ))
    }

    /// Start a new capture session unless `login` repeats the active one.
    fn apply_login(
        &mut self,
        connection: ConnectionId,
        login: KeyRecovery,
        account: AccountIdentity,
    ) -> Option<NewCaptureSession> {
        let new_connection = self.active_connection != Some(connection);
        if !new_connection && self.recovery.server_key() == login.server_key() {
            return None;
        }
        let retired_connection = self
            .active_connection
            .replace(connection)
            .filter(|&prev| prev != connection);
        if let Some(prev) = retired_connection {
            self.retired_connections.insert(prev);
        }
        let region = login.region().unwrap_or("?").to_owned();
        self.recovery = login;
        #[cfg(test)]
        {
            self.account = Some(account.clone());
        }
        self.session_number += 1;
        Some(NewCaptureSession {
            number: self.session_number,
            region,
            retired_connection,
            account,
        })
    }

    #[must_use]
    pub fn phase(&self) -> Phase {
        if self.recovery.ready() {
            Phase::Ready
        } else if self.recovery.authed() {
            Phase::RecoveringKey
        } else {
            Phase::WaitingForLogin
        }
    }

    #[must_use]
    pub fn active_connection(&self) -> Option<ConnectionId> {
        self.active_connection
    }

    #[must_use]
    pub fn region(&self) -> Option<&str> {
        self.recovery.region()
    }

    #[must_use]
    pub fn session_number(&self) -> u64 {
        self.session_number
    }

    #[must_use]
    pub fn session_pad(&self) -> Option<&[u8; mt64::PAD_SIZE]> {
        self.recovery.active_pad()
    }

    #[cfg(test)]
    #[must_use]
    pub fn account(&self) -> Option<&AccountIdentity> {
        self.account.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{write_tag, write_varint};
    use crate::testutil::{login_body, session_body};

    fn conn(conversation: u32) -> ConnectionId {
        ConnectionId {
            conversation,
            token: 2,
        }
    }

    fn login_cmd() -> u16 {
        embedded_pair().login_command()
    }

    fn login_frame(region: &str, server_key: u64) -> RawFrame {
        RawFrame {
            cmd: login_cmd(),
            body: login_body(region, server_key),
        }
    }

    fn assert_unverifiable_login(
        outcome: FrameOutcome,
        number: u64,
        region: &str,
        retired_connection: Option<ConnectionId>,
        expected_reason: crate::crypto::session::UnverifiableReason,
    ) {
        let FrameOutcome::Login(Some(session)) = outcome else {
            panic!("expected Login(Some(...)), got {outcome:?}");
        };
        assert_eq!(session.number, number);
        assert_eq!(session.region, region);
        assert_eq!(session.retired_connection, retired_connection);
        assert!(matches!(
            session.account,
            AccountIdentity::Unverifiable { reason, .. } if reason == expected_reason
        ));
    }

    #[test]
    fn reconnect_starts_new_capture_session_and_ignores_retired_connection() {
        use crate::crypto::session::UnverifiableReason;
        let anchor: i64 = 1_750_000_000;
        let region = "Europe";
        let key_a: u64 = 0x1122_3344_5566_7788;
        let key_b: u64 = 0x8877_6655_4433_2211;
        let mut session = CaptureSession::new(CaptureSessionConfig::default());

        // Connection A logs in and recovers its session pad.
        let outcome = session.accept(conn(1), login_frame(region, key_a), anchor);
        assert_unverifiable_login(
            outcome,
            1,
            region,
            None,
            UnverifiableReason::MissingAccountUid,
        );
        assert_eq!(session.phase(), Phase::RecoveringKey);

        let (_, raw_a, pad_a) = session_body(key_a, anchor);
        assert_eq!(
            session.accept(
                conn(1),
                RawFrame {
                    cmd: 100,
                    body: raw_a.clone(),
                },
                anchor,
            ),
            FrameOutcome::Frames(vec![RawFrame {
                cmd: 100,
                body: raw_a.clone(),
            }])
        );
        assert_eq!(session.phase(), Phase::Ready);
        assert_eq!(session.session_pad(), Some(&pad_a));

        // Connection B logs in, starting capture session 2 and retiring A.
        let outcome = session.accept(conn(3), login_frame(region, key_b), anchor);
        assert_unverifiable_login(
            outcome,
            2,
            region,
            Some(conn(1)),
            UnverifiableReason::MissingAccountUid,
        );
        assert_eq!(session.phase(), Phase::RecoveringKey);
        assert_eq!(session.session_pad(), None);

        // Late data and late login frames from retired connection A are ignored.
        assert_eq!(
            session.accept(
                conn(1),
                RawFrame {
                    cmd: 101,
                    body: raw_a
                },
                anchor
            ),
            FrameOutcome::Ignored
        );
        assert_eq!(
            session.accept(conn(1), login_frame(region, key_a), anchor),
            FrameOutcome::Ignored
        );

        // Connection B completes key recovery and yields its buffered frame.
        let (_, raw_b, pad_b) = session_body(key_b, anchor);
        assert_eq!(
            session.accept(
                conn(3),
                RawFrame {
                    cmd: 102,
                    body: raw_b.clone(),
                },
                anchor,
            ),
            FrameOutcome::Frames(vec![RawFrame {
                cmd: 102,
                body: raw_b,
            }])
        );
        assert_eq!(session.phase(), Phase::Ready);
        assert_eq!(session.session_pad(), Some(&pad_b));
    }

    #[test]
    fn changed_login_key_on_same_connection_replaces_ready_session() {
        let anchor: i64 = 1_750_000_000;
        let region = "Europe";
        let key_1: u64 = 0x1122_3344_5566_7788;
        let key_2: u64 = 0x8877_6655_4433_2211;
        let mut session = CaptureSession::new(CaptureSessionConfig::default());

        session.accept(conn(1), login_frame(region, key_1), anchor);
        let (_, raw_1, _) = session_body(key_1, anchor);
        session.accept(
            conn(1),
            RawFrame {
                cmd: 1,
                body: raw_1,
            },
            anchor,
        );
        assert_eq!(session.phase(), Phase::Ready);

        // Same connection logs in again with a new server key.
        let outcome = session.accept(conn(1), login_frame(region, key_2), anchor);
        assert_unverifiable_login(
            outcome,
            2,
            region,
            None,
            crate::crypto::session::UnverifiableReason::MissingAccountUid,
        );
        assert_eq!(session.phase(), Phase::RecoveringKey);
        assert_eq!(session.session_number(), 2);

        let (_, raw_2, pad_2) = session_body(key_2, anchor);
        assert_eq!(
            session.accept(
                conn(1),
                RawFrame {
                    cmd: 2,
                    body: raw_2.clone(),
                },
                anchor,
            ),
            FrameOutcome::Frames(vec![RawFrame {
                cmd: 2,
                body: raw_2,
            }])
        );
        assert_eq!(session.phase(), Phase::Ready);
        assert_eq!(session.session_pad(), Some(&pad_2));
    }

    #[test]
    fn earlier_connection_does_not_hide_login() {
        let anchor: i64 = 1_750_000_000;
        let region = "Europe";
        let server_key: u64 = 0x0102_0304_0506_0708;
        let mut session = CaptureSession::new(CaptureSessionConfig::default());

        assert_eq!(
            session.accept(
                conn(3),
                RawFrame {
                    cmd: 60000,
                    body: vec![8, 0],
                },
                anchor - 5,
            ),
            FrameOutcome::Ignored
        );
        assert_eq!(session.phase(), Phase::WaitingForLogin);

        assert_unverifiable_login(
            session.accept(conn(1), login_frame(region, server_key), anchor),
            1,
            region,
            None,
            crate::crypto::session::UnverifiableReason::MissingAccountUid,
        );
        assert_eq!(session.phase(), Phase::RecoveringKey);

        let (_, raw, _) = session_body(server_key, anchor);
        assert_eq!(
            session.accept(
                conn(1),
                RawFrame {
                    cmd: 10,
                    body: raw.clone(),
                },
                anchor,
            ),
            FrameOutcome::Frames(vec![RawFrame { cmd: 10, body: raw }])
        );
        assert_eq!(session.phase(), Phase::Ready);
    }

    #[test]
    fn recognizes_login_key_after_command_id_changes() {
        let anchor: i64 = 1_750_000_000;
        let region = "Europe";
        let mut session = CaptureSession::new(CaptureSessionConfig::default());

        let outcome = session.accept(
            conn(1),
            RawFrame {
                cmd: 60000,
                body: login_body(region, 0xABCD_EF01_2345_6789),
            },
            anchor,
        );
        assert_unverifiable_login(
            outcome,
            1,
            region,
            None,
            crate::crypto::session::UnverifiableReason::FallbackLoginCommand,
        );
        assert_eq!(session.phase(), Phase::RecoveringKey);
        assert_eq!(session.region(), Some(region));
    }

    #[test]
    fn repeated_identical_login_is_ignored() {
        let anchor: i64 = 1_750_000_000;
        let region = "Europe";
        let server_key: u64 = 0x5544_3322_1100_FFEE;
        let mut session = CaptureSession::new(CaptureSessionConfig::default());

        assert!(matches!(
            session.accept(conn(1), login_frame(region, server_key), anchor),
            FrameOutcome::Login(Some(_))
        ));
        // Repeated login while still recovering key does not reset or start a new capture session.
        let mut short_plain = Vec::new();
        write_tag(&mut short_plain, 1, 0);
        write_varint(&mut short_plain, 7);
        let (_, raw, pad) = session_body(server_key, anchor);
        let mut short_raw = short_plain;
        mt64::xor_with_pad(&mut short_raw, &pad);
        assert_eq!(
            session.accept(
                conn(1),
                RawFrame {
                    cmd: 1,
                    body: short_raw.clone(),
                },
                anchor,
            ),
            FrameOutcome::Frames(Vec::new())
        );
        assert_eq!(
            session.accept(conn(1), login_frame(region, server_key), anchor),
            FrameOutcome::Login(None)
        );
        assert_eq!(session.session_number(), 1);
        assert_eq!(session.phase(), Phase::RecoveringKey);

        // Key recovery completes and releases the frame buffered before the repeat login.
        let released = session.accept(
            conn(1),
            RawFrame {
                cmd: 2,
                body: raw.clone(),
            },
            anchor,
        );
        assert_eq!(
            released,
            FrameOutcome::Frames(vec![
                RawFrame {
                    cmd: 1,
                    body: short_raw,
                },
                RawFrame {
                    cmd: 2,
                    body: raw.clone(),
                },
            ])
        );
        assert_eq!(session.phase(), Phase::Ready);

        // Repeated login after Ready is also ignored without altering pad or capture session number.
        assert_eq!(
            session.accept(conn(1), login_frame(region, server_key), anchor),
            FrameOutcome::Login(None)
        );
        assert_eq!(session.session_number(), 1);
        assert_eq!(session.phase(), Phase::Ready);
        assert_eq!(session.session_pad(), Some(&pad));
        assert_eq!(
            session.accept(
                conn(1),
                RawFrame {
                    cmd: 3,
                    body: raw.clone(),
                },
                anchor,
            ),
            FrameOutcome::Frames(vec![RawFrame { cmd: 3, body: raw }])
        );
    }

    #[test]
    fn plausibly_sized_body_on_non_active_connection_is_probed_as_login() {
        let anchor: i64 = 1_750_000_000;
        let region = "Europe";
        let key_a: u64 = 0x1010_2020_3030_4040;
        let key_b: u64 = 0x5050_6060_7070_8080;
        let mut session = CaptureSession::new(CaptureSessionConfig::default());

        session.accept(conn(1), login_frame(region, key_a), anchor);
        let (_, raw_a, pad_a) = session_body(key_a, anchor);
        session.accept(
            conn(1),
            RawFrame {
                cmd: 1,
                body: raw_a,
            },
            anchor,
        );
        assert_eq!(session.phase(), Phase::Ready);

        // A plausibly sized non-login body on connection B is probed and ignored; A stays active.
        assert_eq!(
            session.accept(
                conn(2),
                RawFrame {
                    cmd: 60000,
                    body: vec![0xAA; 200],
                },
                anchor,
            ),
            FrameOutcome::Ignored
        );
        assert_eq!(session.phase(), Phase::Ready);
        assert_eq!(session.session_number(), 1);
        assert_eq!(session.session_pad(), Some(&pad_a));

        // A valid login body on connection B under an unbundled command ID is accepted.
        let outcome = session.accept(
            conn(2),
            RawFrame {
                cmd: 60000,
                body: login_body(region, key_b),
            },
            anchor,
        );
        assert_unverifiable_login(
            outcome,
            2,
            region,
            Some(conn(1)),
            crate::crypto::session::UnverifiableReason::FallbackLoginCommand,
        );
        assert_eq!(session.phase(), Phase::RecoveringKey);
    }

    #[test]
    fn pending_buffer_is_capped_at_256_and_holds_short_bodies() {
        let anchor: i64 = 1_750_000_000;
        let region = "Europe";
        let server_key: u64 = 0xCAFE_BABE_DEAD_BEEF;
        let mut session = CaptureSession::new(CaptureSessionConfig::default());
        assert!(!(1..=261).contains(&login_cmd()));

        session.accept(conn(1), login_frame(region, server_key), anchor);
        let (_, raw, pad) = session_body(server_key, anchor);

        let mut short_body = Vec::new();
        write_tag(&mut short_body, 1, 0);
        write_varint(&mut short_body, 42);
        mt64::xor_with_pad(&mut short_body, &pad);
        assert!(short_body.len() < 32);

        // A valid short body is held without triggering key recovery.
        assert_eq!(
            session.accept(
                conn(1),
                RawFrame {
                    cmd: 1,
                    body: short_body.clone(),
                },
                anchor,
            ),
            FrameOutcome::Frames(Vec::new())
        );
        assert_eq!(session.phase(), Phase::RecoveringKey);

        for cmd in 2..=260 {
            assert_eq!(
                session.accept(
                    conn(1),
                    RawFrame {
                        cmd,
                        body: short_body.clone(),
                    },
                    anchor,
                ),
                FrameOutcome::Frames(Vec::new())
            );
        }

        let FrameOutcome::Frames(released) = session.accept(
            conn(1),
            RawFrame {
                cmd: 261,
                body: raw,
            },
            anchor,
        ) else {
            panic!("expected key recovery to release pending frames");
        };
        assert_eq!(session.phase(), Phase::Ready);
        assert_eq!(released.len(), 256);
        let cmds: Vec<u16> = released.iter().map(|f| f.cmd).collect();
        assert_eq!(cmds, (6..=261).collect::<Vec<_>>());
    }

    #[test]
    fn an_oversized_login_is_never_probed_and_a_real_one_still_works() {
        let anchor: i64 = 1_750_000_000;
        let mut session = CaptureSession::new(CaptureSessionConfig::default());
        let seed = embedded_pair()
            .regions()
            .find(|(name, _)| *name == "Europe")
            .unwrap()
            .1;
        let initial_pad = mt64::generate_pad(seed, false);
        // A valid login followed by an unknown field of `padding` bytes.
        let padded = |padding: usize| {
            let mut body = login_body("Europe", 0x1111);
            mt64::xor_with_pad(&mut body, &initial_pad);
            write_tag(&mut body, 1000, 2);
            write_varint(&mut body, padding as u64);
            body.resize(body.len() + padding, 0);
            mt64::xor_with_pad(&mut body, &initial_pad);
            body
        };
        for cmd in [login_cmd(), 60000] {
            let raw = RawFrame {
                cmd,
                body: padded(LOGIN_BODY_LEN.end() + 1),
            };
            assert_eq!(session.accept(conn(1), raw, anchor), FrameOutcome::Ignored);
            assert_eq!(session.phase(), Phase::WaitingForLogin);
        }
        // Only its size was wrong. Real logins carry far less than this.
        let raw = RawFrame {
            cmd: login_cmd(),
            body: padded(7000),
        };
        assert!(matches!(
            session.accept(conn(1), raw, anchor),
            FrameOutcome::Login(Some(_))
        ));
    }

    #[test]
    fn anchor_override_supersedes_arrival_time() {
        let anchor: i64 = 1_750_000_000;
        let region = "Europe";
        let server_key: u64 = 0x2468_1357_9BDF_0246;
        let mut session = CaptureSession::new(CaptureSessionConfig {
            anchor_override: Some(anchor),
            ..Default::default()
        });

        assert!(matches!(
            session.accept(conn(1), login_frame(region, server_key), 0),
            FrameOutcome::Login(Some(_))
        ));
        let (_, raw, _) = session_body(server_key, anchor);
        assert_eq!(
            session.accept(
                conn(1),
                RawFrame {
                    cmd: 1,
                    body: raw.clone(),
                },
                0,
            ),
            FrameOutcome::Frames(vec![RawFrame { cmd: 1, body: raw }])
        );
        assert_eq!(session.phase(), Phase::Ready);
    }

    #[test]
    fn wrong_region_filter_ignores_expected_login() {
        let mut session = CaptureSession::new(CaptureSessionConfig {
            region_filter: Some("NonexistentRegion".into()),
            ..Default::default()
        });

        assert_eq!(
            session.accept(conn(1), login_frame("Europe", 0xAABB_CCDD_EEFF_0011), 0),
            FrameOutcome::Ignored
        );
        assert_eq!(session.phase(), Phase::WaitingForLogin);
        assert_eq!(session.region(), None);
        assert_eq!(session.session_number(), 0);
        assert_eq!(session.account(), None);
    }

    #[test]
    fn tracks_verified_account_across_logins_and_surfaces_unverifiable() {
        use crate::crypto::session::{AccountIdentity, UnverifiableReason, VerifiedAccount};
        use crate::testutil::login_body_with_account;

        let anchor: i64 = 1_750_000_000;
        let mut session = CaptureSession::new(CaptureSessionConfig::default());
        assert_eq!(session.account(), None);

        let FrameOutcome::Login(Some(first)) = session.accept(
            conn(1),
            RawFrame {
                cmd: login_cmd(),
                body: login_body_with_account("Europe", 0x1111_2222_3333_4444, Some(4242), Some(0)),
            },
            anchor,
        ) else {
            panic!("expected verified login");
        };
        let expected_first = AccountIdentity::Verified(VerifiedAccount {
            region: "Europe".into(),
            uid: 4242,
        });
        assert_eq!(first.account, expected_first);
        assert_eq!(session.account(), Some(&expected_first));

        // Account switch on a new connection updates account identity cleanly.
        let FrameOutcome::Login(Some(second)) = session.accept(
            conn(2),
            RawFrame {
                cmd: login_cmd(),
                body: login_body_with_account("Asia", 0x5555_6666_7777_8888, Some(9876), Some(0)),
            },
            anchor,
        ) else {
            panic!("expected second verified login");
        };
        let expected_second = AccountIdentity::Verified(VerifiedAccount {
            region: "Asia".into(),
            uid: 9876,
        });
        assert_eq!(second.account, expected_second);
        assert_eq!(session.account(), Some(&expected_second));

        // Fallback login command marks account unverifiable rather than keeping previous account.
        let FrameOutcome::Login(Some(third)) = session.accept(
            conn(3),
            RawFrame {
                cmd: 60000,
                body: login_body_with_account("Europe", 0x9999_AAAA_BBBB_CCCC, Some(4242), Some(0)),
            },
            anchor,
        ) else {
            panic!("expected fallback login");
        };
        assert!(matches!(
            third.account,
            AccountIdentity::Unverifiable {
                reason: UnverifiableReason::FallbackLoginCommand,
                ..
            }
        ));
        assert_eq!(session.account(), Some(&third.account));
    }
}
