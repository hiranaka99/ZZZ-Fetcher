//! Where the packets come from. PktMon, Windows' own packet monitor, sees
//! everything on the game's port but skips a packet now and then. The others
//! supplement it with a second copy of what the server sends.
use crate::filter::GameFilter;
use crate::{Loss, Options, Packet, npcap, raw};
use fetcher_core::frame::{FrameKind, GAME_PORT};
use pktmon::PacketPayload;
use pktmon::filter::{OptionPair, PktMonFilter, TransportProtocol};
use std::collections::VecDeque;
use std::io;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Packets dropped in a row before the caller gets its turn.
const BATCH: usize = 256;
/// How long PktMon is waited for while the other sources may have a packet.
const SUPPLEMENT_WAIT: Duration = Duration::from_millis(25);
/// The same while packets wait for the filter's decision.
const DECISION_WAIT: Duration = Duration::from_millis(10);

/// A packet that may belong to anyone.
#[derive(Debug, Clone)]
pub(crate) struct Seen {
    pub(crate) packet: Packet,
    /// From a source beside PktMon. What the game sends shows whom it writes
    /// to, but decoding this copy could acknowledge a packet that PktMon has
    /// yet to deliver.
    pub(crate) supplement: bool,
}

impl Seen {
    pub(crate) fn supplement(kind: FrameKind, bytes: Vec<u8>) -> Self {
        Self {
            packet: packet(kind, bytes),
            supplement: true,
        }
    }
}

fn packet(kind: FrameKind, bytes: Vec<u8>) -> Packet {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    Packet {
        kind,
        bytes,
        timestamp: now.as_secs().cast_signed(),
    }
}

pub(crate) trait Source {
    /// The next packet, or None once `timeout` passes without one.
    fn poll(&mut self, timeout: Duration) -> io::Result<Option<Seen>>;
    fn loss(&self) -> Loss;
}

pub(crate) struct Sources {
    pktmon: pktmon::Capture,
    raw: Option<raw::Raw>,
    npcap: Option<npcap::Supplement>,
    turns: Turns<Seen>,
}

impl Sources {
    pub(crate) fn open(options: Options) -> io::Result<Self> {
        let mut pktmon = if options.compatibility {
            pktmon::Capture::new_network_interfaces()?
        } else {
            pktmon::Capture::new_realtime_network_interfaces()?
        };
        pktmon.add_filter(PktMonFilter {
            name: "ZZZ game UDP".into(),
            transport_protocol: Some(TransportProtocol::UDP),
            port: OptionPair::Some(GAME_PORT),
            ..Default::default()
        })?;
        let raw = raw::Raw::open(is_late(&pktmon))
            .inspect_err(|error| tracing::warn!("raw sockets are unavailable: {error}"));
        let npcap = options.npcap.then(npcap::Supplement::open).flatten();
        pktmon.start()?;
        tracing::info!(
            "PktMon sources: {}",
            if pktmon.network_interfaces_only() {
                "network interfaces only"
            } else {
                "all components (compatibility fallback)"
            }
        );
        Ok(Self {
            pktmon,
            raw: raw.ok(),
            npcap,
            turns: Turns::default(),
        })
    }

    pub(crate) fn late(&self) -> bool {
        is_late(&self.pktmon)
    }

    pub(crate) fn stop(&mut self) -> io::Result<()> {
        self.raw = None;
        self.npcap = None;
        let stopped = self.pktmon.stop();
        if let Some(loss) = self.pktmon.loss() {
            tracing::info!(
                "PktMon buffer loss total: {} missed reads / {} missed writes",
                loss.missed_reads,
                loss.missed_writes
            );
        } else {
            tracing::info!("PktMon buffer loss counters unavailable on the legacy backend");
        }
        stopped
    }
}

impl Source for Sources {
    fn poll(&mut self, timeout: Duration) -> io::Result<Option<Seen>> {
        let (raw, npcap) = (&mut self.raw, &mut self.npcap);
        let timeout = if raw.is_some() || npcap.is_some() {
            timeout.min(SUPPLEMENT_WAIT)
        } else {
            timeout
        };
        self.turns.take(
            || {
                let npcap = npcap.as_mut().and_then(npcap::Supplement::poll);
                npcap.or_else(|| raw.as_mut()?.poll())
            },
            |wait| next_packet(&self.pktmon, if wait { timeout } else { Duration::ZERO }),
        )
    }

    fn loss(&self) -> Loss {
        let loss = self.pktmon.loss().unwrap_or_default();
        Loss {
            reads: loss.missed_reads,
            writes: loss.missed_writes,
        }
    }
}

/// Whether PktMon delivers a second or two late, as on Windows 10. Only its
/// newer interface counts losses.
fn is_late(pktmon: &pktmon::Capture) -> bool {
    pktmon.loss().is_none()
}

fn next_packet(capture: &pktmon::Capture, timeout: Duration) -> io::Result<Option<Seen>> {
    match capture.next_packet_timeout(timeout) {
        Ok(packet) => Ok(from_pktmon(packet.payload)),
        Err(RecvTimeoutError::Timeout) if !capture.ended() => Ok(None),
        Err(_) => Err(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "Windows ended the capture",
        )),
    }
}

fn from_pktmon(payload: PacketPayload) -> Option<Seen> {
    let (kind, bytes) = match payload {
        PacketPayload::Ethernet(bytes) => (FrameKind::Ethernet, bytes),
        PacketPayload::IP(bytes) => (FrameKind::Ip, bytes),
        PacketPayload::UDP(bytes) | PacketPayload::L4Payload(bytes) => (FrameKind::Udp, bytes),
        PacketPayload::Unknown(bytes) => (FrameKind::Unknown, bytes),
        _ => return None,
    };
    Some(Seen {
        packet: packet(kind, bytes),
        supplement: false,
    })
}

/// Alternates, so that a burst from one cannot hold up the other. The decoder
/// puts the packets in order and drops the second copy of each.
struct Turns<T> {
    /// From a supplement, while PktMon has its turn.
    ready: Option<T>,
    supplement_next: bool,
}

impl<T> Default for Turns<T> {
    fn default() -> Self {
        Self {
            ready: None,
            supplement_next: false,
        }
    }
}

impl<T> Turns<T> {
    /// `supplement` never waits. `pktmon` may only if it is given true, as
    /// nothing else is ready then.
    fn take(
        &mut self,
        mut supplement: impl FnMut() -> Option<T>,
        pktmon: impl FnOnce(bool) -> io::Result<Option<T>>,
    ) -> io::Result<Option<T>> {
        if self.ready.is_none() {
            self.ready = supplement();
        }
        if (self.ready.is_none() || !self.supplement_next)
            && let Some(packet) = pktmon(self.ready.is_none())?
        {
            self.supplement_next = self.ready.is_some();
            return Ok(Some(packet));
        }
        self.supplement_next = false;
        Ok(self.ready.take().or_else(supplement))
    }
}

/// A source without the packets that the filter refuses. It filters before
/// anything waits for the caller: other programs' packets would otherwise fill
/// its queues and push out the game's.
pub(crate) struct Filtered<S> {
    pub(crate) source: S,
    filter: GameFilter,
    ready: VecDeque<Packet>,
}

impl<S: Source> Filtered<S> {
    pub(crate) fn new(source: S, filter: GameFilter) -> Self {
        Self {
            source,
            filter,
            ready: VecDeque::new(),
        }
    }

    /// Also None after many refused packets in a row, so that a flood cannot
    /// keep the caller from its other work.
    pub(crate) fn poll(&mut self, mut timeout: Duration) -> io::Result<Option<Packet>> {
        for _ in 0..BATCH {
            if let Some(packet) = self.ready.pop_front() {
                return Ok(Some(packet));
            }
            if self.filter.is_waiting() {
                timeout = timeout.min(DECISION_WAIT);
            }
            let seen = self.source.poll(timeout)?;
            let last = seen.is_none();
            let now = Instant::now();
            self.ready.extend(match seen {
                Some(seen) => self.filter.judge(seen, now),
                None => self.filter.settled(now),
            });
            if last {
                break;
            }
            timeout = Duration::ZERO;
        }
        Ok(self.ready.pop_front())
    }

    pub(crate) fn loss(&self) -> Loss {
        let loss = self.source.loss();
        Loss {
            reads: loss.reads.saturating_add(self.filter.lost()),
            ..loss
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::testing::{GAME, NEIGHBOR, SERVER, reply, sent};
    use fetcher_core::frame::from_captured;
    use fetcher_core::kcp::ConnectionId;
    use fetcher_core::pipeline::{CaptureSessionConfig, Pipeline};
    use fetcher_core::testutil::LiveSessionBuilder;

    #[test]
    fn pktmon_payload_types_keep_their_kind_and_bytes() {
        let bytes = vec![1, 2, 3];
        for (payload, kind) in [
            (PacketPayload::Ethernet(bytes.clone()), FrameKind::Ethernet),
            (PacketPayload::IP(bytes.clone()), FrameKind::Ip),
            (PacketPayload::UDP(bytes.clone()), FrameKind::Udp),
            (PacketPayload::L4Payload(bytes.clone()), FrameKind::Udp),
            (PacketPayload::Unknown(bytes.clone()), FrameKind::Unknown),
        ] {
            let seen = from_pktmon(payload).unwrap();
            assert_eq!((seen.packet.kind, &seen.packet.bytes), (kind, &bytes));
            assert!(!seen.supplement);
        }
        assert!(from_pktmon(PacketPayload::TCP(bytes)).is_none());
    }

    /// PktMon and a supplement that hold these packets.
    struct Two {
        pktmon: VecDeque<Seen>,
        supplement: VecDeque<Seen>,
        turns: Turns<Seen>,
    }

    impl Source for Two {
        fn poll(&mut self, _: Duration) -> io::Result<Option<Seen>> {
            let left = self.supplement.len();
            self.turns.take(
                || self.supplement.pop_front(),
                |wait| {
                    assert!(!wait || left == 0, "{left} were ready");
                    Ok(self.pktmon.pop_front())
                },
            )
        }

        fn loss(&self) -> Loss {
            Loss::default()
        }
    }

    #[test]
    fn a_login_survives_whatever_one_source_missed() {
        let id = ConnectionId {
            conversation: 1,
            token: 1,
        };
        // Other packets before PktMon's replies, and who missed how many.
        for (before, pktmon_missed, supplement_missed) in
            (0..12).flat_map(|before| (0..3).flat_map(move |n| [(before, n, 0), (before, 0, n)]))
        {
            let mut game = LiveSessionBuilder::new(id, "Europe", 1, 1_766_000_000);
            let replies = game.complete_packets(Some(42), 1, 2);
            let copy = |missed: usize, supplement| {
                let replies = replies.iter().skip(missed);
                replies.map(move |payload| Seen {
                    supplement,
                    ..reply(SERVER, GAME, payload)
                })
            };
            let mut pktmon = VecDeque::from([sent(GAME, b"hello")]);
            pktmon.extend((0..before).map(|_| sent(GAME + 1, b"other")));
            pktmon.extend(copy(pktmon_missed, false));
            let source = Two {
                pktmon,
                supplement: copy(supplement_missed, true).collect(),
                turns: Turns::default(),
            };
            let filter = GameFilter::with_ports([GAME], [[192, 168, 1, 2].into()]);
            let mut filtered = Filtered::new(source, filter);
            let mut pipeline = Pipeline::new(CaptureSessionConfig::default(), true);
            let started = Instant::now();
            while started.elapsed() < Duration::from_millis(5)
                || filtered.filter.is_waiting()
                || !filtered.source.pktmon.is_empty()
            {
                if let Some(packet) = filtered.poll(Duration::ZERO).unwrap() {
                    let datagram = from_captured(packet.kind, &packet.bytes).unwrap();
                    pipeline.feed_datagram(datagram.direction, &datagram.payload, 1_766_000_000);
                }
            }
            pipeline.poll_pending(Instant::now() + Duration::from_secs(3));
            assert!(
                pipeline.complete() && pipeline.capture_session_number() == 1,
                "{before} before; missed {pktmon_missed} and {supplement_missed}"
            );
        }
    }

    #[test]
    fn a_burst_from_pktmon_leaves_the_supplements_their_turn() {
        let (mut supplement, mut pktmon) = (vec!["s2", "s1"], vec!["p3", "p2", "p1"]);
        let mut turns = Turns::default();
        let mut take = || turns.take(|| supplement.pop(), |_| Ok(pktmon.pop()));
        let order: Vec<_> = std::iter::from_fn(|| take().unwrap()).collect();
        assert_eq!(order, ["p1", "s1", "p2", "s2", "p3"]);
    }

    #[test]
    fn a_capture_that_ended_is_reported_while_supplements_go_on() {
        let mut turns = Turns::default();
        let ended = |_| Err(io::ErrorKind::BrokenPipe.into());
        assert!(turns.take(|| Some(1), ended).is_err());
    }

    /// One packet of the game between many others, for as long as it is read.
    struct Flood {
        seen: usize,
        game: u32,
    }

    impl Source for Flood {
        fn poll(&mut self, _: Duration) -> io::Result<Option<Seen>> {
            self.seen += 1;
            Ok(Some(if self.seen == 1 {
                sent(GAME, b"hello")
            } else if self.seen.is_multiple_of(2000) {
                self.game += 1;
                reply(SERVER, GAME, &self.game.to_le_bytes())
            } else if self.seen.is_multiple_of(2) {
                reply(SERVER, GAME + 1, &[7; 1200])
            } else {
                reply(NEIGHBOR, GAME, &[7; 1200])
            }))
        }

        fn loss(&self) -> Loss {
            Loss {
                reads: 3,
                writes: 4,
            }
        }
    }

    #[test]
    fn a_flood_costs_the_game_nothing_and_gives_the_caller_its_turn() {
        let filter = GameFilter::with_ports([GAME], [[192, 168, 1, 2].into()]);
        let mut filtered = Filtered::new(Flood { seen: 0, game: 0 }, filter);
        let (mut passed, mut turns) = (Vec::new(), 0);
        while passed.len() < 101 {
            match filtered.poll(Duration::ZERO).unwrap() {
                Some(packet) => passed.push(packet.bytes[28..].to_vec()),
                None => turns += 1,
            }
        }
        let replies = (1..=100_u32).map(|number| number.to_le_bytes().to_vec());
        let expected: Vec<_> = [b"hello".to_vec()].into_iter().chain(replies).collect();
        assert_eq!(passed, expected);
        assert!(turns >= 100 * 2000 / BATCH - 101, "{turns}");
        let loss = filtered.loss();
        assert_eq!((loss.reads, loss.writes), (3, 4));
    }
}
