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
/// PktMon's packets in a row while another source has one ready.
const PKTMON_TURNS: usize = 8;
/// The same wait while packets wait for the filter's decision.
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

/// Whose packet is next. PktMon comes first, because the decoder starts a
/// connection at the first reply it gets: if a supplement missed that one, its
/// next would make PktMon's copy look old. But a burst from PktMon must not hold
/// up the others either. The decoder drops the second copy of a packet.
struct Turns<T> {
    /// From a supplement, until PktMon has had its turns.
    ready: Option<T>,
    /// How many of PktMon's went before it.
    passed: usize,
}

impl<T> Default for Turns<T> {
    fn default() -> Self {
        Self {
            ready: None,
            passed: 0,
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
        if self.passed < PKTMON_TURNS
            && let Some(packet) = pktmon(self.ready.is_none())?
        {
            self.passed += usize::from(self.ready.is_some());
            return Ok(Some(packet));
        }
        self.passed = 0;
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

    /// What comes out of two sources that hold these packets, until both are
    /// empty. PktMon may only wait once nothing else is ready.
    fn order(supplement: &[u32], pktmon: &[u32]) -> Vec<u32> {
        let mut supplement: VecDeque<_> = supplement.iter().copied().collect();
        let mut pktmon: VecDeque<_> = pktmon.iter().copied().collect();
        let mut turns = Turns::default();
        let mut order = Vec::new();
        loop {
            let left = supplement.len();
            let packet = turns.take(
                || supplement.pop_front(),
                |wait| {
                    assert!(!wait || left == 0, "{left} were ready");
                    Ok(pktmon.pop_front())
                },
            );
            match packet.unwrap() {
                Some(packet) => order.push(packet),
                None => return order,
            }
        }
    }

    #[test]
    fn a_reply_that_only_pktmon_has_comes_before_later_ones() {
        // The game's own packet is 0, and only PktMon delivers it.
        assert_eq!(order(&[2, 3], &[0, 1, 2, 3]), [0, 1, 2, 3, 2, 3]);
    }

    #[test]
    fn a_burst_from_pktmon_leaves_the_supplements_their_turn() {
        let burst: Vec<_> = (100..120).collect();
        let order = order(&[1, 2], &burst);
        let at = |packet| order.iter().position(|&it| it == packet).unwrap();
        assert_eq!((at(1), at(2)), (PKTMON_TURNS, 2 * PKTMON_TURNS + 1));
        assert_eq!(order.len(), 22);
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
