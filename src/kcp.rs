//! KCP stream reassembly for the ZZZ game protocol.
//!
//! The game uses a custom KCP variant over UDP: 28-byte header
//! (`conv u32 LE, token u32 LE, cmd u8, frg u8, wnd u16 LE, ts u32 LE,
//! sn u32 LE, una u32 LE, len u32 LE`) followed by the segment payload.
//! `cmd == 81` (push) carries data; larger messages are split into segments
//! with `frg = N-1 .. 0`. Acks/wins carry no message data, but their cumulative
//! acknowledgements let a passive capture recover from missed segments.
//! 20-byte connection control packets are skipped.
//!
//! Ported from AleXu224/zzz_packet_capture (`src/kcp/kcp.hpp`).

use crate::frame::Direction;
use std::collections::BTreeMap;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub const HEADER_SIZE: usize = 28;
const CMD_PUSH: u8 = 81;
/// Last KCP command. Push (81), ack (82), window probe (83) and window size
/// (84) all carry the sender's cumulative acknowledgement.
const CMD_WINS: u8 = 84;
const MAX_RCV_BUF: usize = 1024;
// PktMon can deliver the game's ACK before the incoming packet it acknowledges.
// Only wait on holes, never on a contiguous message.
const REORDER_WINDOW: Duration = Duration::from_millis(150);

#[derive(Debug, Clone)]
struct Segment {
    sn: u32,
    frg: u8,
    data: Vec<u8>,
    received_at: Instant,
}

#[derive(Debug, Default)]
struct Stream {
    rcv_buf: BTreeMap<u32, Segment>,
    rcv_queue: VecDeque<Segment>,
    rcv_nxt: u32,
    rcv_nxt_known: bool,
    last_delivered: Option<u32>,
    peer_una: Option<u32>,
    recovered_gaps: u64,
    discarded_fragments: u64,
}

impl Stream {
    fn buffered(&self) -> usize {
        self.rcv_buf.len() + self.rcv_queue.len()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ConnectionId {
    pub conversation: u32,
    pub token: u32,
}

#[derive(Debug)]
pub enum KcpEvent {
    Message {
        connection: ConnectionId,
        direction: Direction,
        payload: Vec<u8>,
    },
    Gap {
        connection: ConnectionId,
        direction: Direction,
        /// First fragment and countdown only when the gap stays inside one message.
        interrupted: Option<(Vec<u8>, u8)>,
    },
}

#[derive(Debug, Default)]
pub struct Diagnostics {
    pub buffered_incoming: usize,
    pub buffered_outgoing: usize,
    pub recovered_gaps: u64,
    pub discarded_fragments: u64,
}

/// Independent reassembly state per connection and direction.
#[derive(Debug, Default)]
pub struct KcpStreams {
    incoming: BTreeMap<ConnectionId, Stream>,
    outgoing: BTreeMap<ConnectionId, Stream>,
}

impl KcpStreams {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed one UDP datagram (raw bytes after the UDP header) and return all
    /// fully reassembled messages and capture gaps in stream order.
    pub fn receive(&mut self, data: &[u8], direction: Direction) -> Vec<KcpEvent> {
        let now = Instant::now();
        let (streams, peers) = match direction {
            Direction::Incoming => (&mut self.incoming, &mut self.outgoing),
            Direction::Outgoing => (&mut self.outgoing, &mut self.incoming),
        };

        let mut offset = 0;
        while data.len() - offset >= HEADER_SIZE {
            let h = &data[offset..offset + HEADER_SIZE];
            let cmd = h[8];
            let frg = h[9];
            let sn = u32::from_le_bytes(h[16..20].try_into().unwrap());
            let una = u32::from_le_bytes(h[20..24].try_into().unwrap());
            let len = u32::from_le_bytes(h[24..28].try_into().unwrap()) as usize;

            if data.len() - offset - HEADER_SIZE < len {
                break; // incomplete segment at the tail of this datagram
            }

            if (CMD_PUSH..=CMD_WINS).contains(&cmd) {
                let connection = ConnectionId {
                    conversation: u32::from_le_bytes(h[0..4].try_into().unwrap()),
                    token: u32::from_le_bytes(h[4..8].try_into().unwrap()),
                };
                // UNA is the sender's next expected sequence in the opposite
                // direction. Below it, missing capture segments have already
                // reached the game and will not be retransmitted by KCP.
                let peer = peers.entry(connection).or_default();
                if peer
                    .peer_una
                    .is_none_or(|old| una.wrapping_sub(old).cast_signed() > 0)
                {
                    peer.peer_una = Some(una);
                }
                if cmd == CMD_PUSH && len > 0 {
                    let stream = streams.entry(connection).or_default();
                    let payload = data[offset + HEADER_SIZE..offset + HEADER_SIZE + len].to_vec();
                    push_segment(
                        stream,
                        Segment {
                            sn,
                            frg,
                            data: payload,
                            received_at: now,
                        },
                    );
                }
            }

            offset += HEADER_SIZE + len;
        }

        self.drain(now)
    }

    /// Also called on idle polls so an acknowledged hole cannot stall a quiet stream.
    pub fn drain(&mut self, now: Instant) -> Vec<KcpEvent> {
        let mut events = Vec::new();
        for (direction, streams) in [
            (Direction::Incoming, &mut self.incoming),
            (Direction::Outgoing, &mut self.outgoing),
        ] {
            for (&connection, stream) in streams {
                drain_available(stream, connection, direction, now, &mut events);
            }
        }
        events
    }

    /// Drop any reassembly streams held for `connection` in both directions.
    pub fn forget(&mut self, connection: ConnectionId) {
        self.incoming.remove(&connection);
        self.outgoing.remove(&connection);
    }

    fn stream(&self, connection: ConnectionId, direction: Direction) -> Option<&Stream> {
        let streams = match direction {
            Direction::Incoming => &self.incoming,
            Direction::Outgoing => &self.outgoing,
        };
        streams.get(&connection)
    }

    /// Count buffered fragments held for `connection` in `direction`.
    #[must_use]
    pub fn buffered(&self, connection: ConnectionId, direction: Direction) -> usize {
        self.stream(connection, direction)
            .map_or(0, Stream::buffered)
    }

    /// Count capture gaps skipped for `connection` in `direction`.
    #[cfg(test)]
    #[must_use]
    pub fn recovered_gaps(&self, connection: ConnectionId, direction: Direction) -> u64 {
        self.stream(connection, direction)
            .map_or(0, |s| s.recovered_gaps)
    }

    pub fn diagnostics(&self) -> Diagnostics {
        let buffered =
            |streams: &BTreeMap<ConnectionId, Stream>| streams.values().map(Stream::buffered).sum();
        Diagnostics {
            buffered_incoming: buffered(&self.incoming),
            buffered_outgoing: buffered(&self.outgoing),
            recovered_gaps: self
                .incoming
                .values()
                .chain(self.outgoing.values())
                .map(|s| s.recovered_gaps)
                .sum(),
            discarded_fragments: self
                .incoming
                .values()
                .chain(self.outgoing.values())
                .map(|s| s.discarded_fragments)
                .sum(),
        }
    }
}

fn push_segment(stream: &mut Stream, segment: Segment) {
    let sn = segment.sn;
    if stream
        .last_delivered
        .is_some_and(|last| sn.wrapping_sub(last).cast_signed() <= 0)
        || stream.rcv_buf.contains_key(&sn)
        || stream.rcv_queue.iter().any(|seg| seg.sn == sn)
    {
        return;
    }
    if !stream.rcv_nxt_known {
        stream.rcv_nxt = sn;
        stream.rcv_nxt_known = true;
    }

    let diff = sn.wrapping_sub(stream.rcv_nxt).cast_signed();
    if diff < 0 {
        // Late segment (UDP reordering or a KCP retransmission of a datagram
        // we missed): pull the promoted queue back into the buffer so this
        // segment lands in sn order. Already delivered segments were rejected
        // above, including duplicate captures from different PktMon components.
        while let Some(seg) = stream.rcv_queue.pop_front() {
            stream.rcv_buf.insert(seg.sn, seg);
        }
        stream.rcv_nxt = sn;
    }
    stream.rcv_buf.insert(sn, segment);
    promote(stream);
}

/// A passive capture must not wait forever for a segment that only the
/// capture missed. Preserve normal reordering/retransmission until the peer's
/// cumulative acknowledgement proves the gap was received, or the bounded
/// receive buffer overflows. Never join fragments across that gap.
fn drain_available(
    stream: &mut Stream,
    connection: ConnectionId,
    direction: Direction,
    now: Instant,
    events: &mut Vec<KcpEvent>,
) {
    loop {
        events.extend(
            drain_messages(stream)
                .into_iter()
                .map(|payload| KcpEvent::Message {
                    connection,
                    direction,
                    payload,
                }),
        );
        let Some(oldest) = stream
            .rcv_buf
            .values()
            .min_by_key(|seg| seg.sn.wrapping_sub(stream.rcv_nxt))
        else {
            break;
        };
        let overflow = stream.rcv_buf.len() > MAX_RCV_BUF;
        if !overflow && now.duration_since(oldest.received_at) < REORDER_WINDOW {
            break;
        }
        let distance = oldest.sn.wrapping_sub(stream.rcv_nxt);
        let mut next = if let Some(una) = stream
            .peer_una
            .filter(|&una| una.wrapping_sub(stream.rcv_nxt).cast_signed() > 0)
        {
            stream
                .rcv_nxt
                .wrapping_add(distance.min(una.wrapping_sub(stream.rcv_nxt)))
        } else if overflow {
            oldest.sn
        } else {
            break;
        };

        // If the gap interrupted a known message, its observed tail belongs
        // to that damaged message too. Discard it through its final sequence.
        let before = stream.buffered();
        let mut interrupted = None;
        if let Some(first) = stream.rcv_queue.pop_front() {
            let after_message = first.sn.wrapping_add(u32::from(first.frg)).wrapping_add(1);
            if after_message.wrapping_sub(next).cast_signed() >= 0 {
                next = after_message;
                // A contradictory countdown could conceal another message.
                let consistent = |seg: &Segment| {
                    seg.sn.wrapping_add(u32::from(seg.frg)).wrapping_add(1) == after_message
                };
                if stream.rcv_queue.iter().all(consistent)
                    && stream
                        .rcv_buf
                        .values()
                        .filter(|seg| seg.sn.wrapping_sub(next).cast_signed() < 0)
                        .all(consistent)
                {
                    interrupted = Some((first.data, first.frg));
                }
            }
        }
        events.push(KcpEvent::Gap {
            connection,
            direction,
            interrupted,
        });
        stream.rcv_queue.clear();
        stream
            .rcv_buf
            .retain(|&sn, _| sn.wrapping_sub(next).cast_signed() >= 0);
        let discarded = before - stream.rcv_buf.len();
        stream.recovered_gaps += 1;
        stream.discarded_fragments += discarded as u64;
        tracing::warn!(
            "KCP capture gap ({direction:?}): continuing past missing segments; discarded {discarded} incomplete fragments"
        );
        stream.rcv_nxt = next;
        stream.last_delivered = Some(next.wrapping_sub(1));
        promote(stream);
    }
}

fn promote(stream: &mut Stream) {
    while let Some(seg) = stream.rcv_buf.remove(&stream.rcv_nxt) {
        stream.rcv_queue.push_back(seg);
        stream.rcv_nxt = stream.rcv_nxt.wrapping_add(1);
    }
}

/// Pop complete (frg-contiguous) messages from the queue.
fn drain_messages(stream: &mut Stream) -> Vec<Vec<u8>> {
    let mut messages = Vec::new();

    while !stream.rcv_queue.is_empty() {
        let expected_count = stream.rcv_queue.front().unwrap().frg as usize + 1;
        if stream.rcv_queue.len() < expected_count {
            break;
        }

        // Verify the fragment sequence: frg must run N-1, N-2, ..., 0.
        let complete = (0..expected_count)
            .all(|i| usize::from(stream.rcv_queue[i].frg) == expected_count - 1 - i);

        if !complete {
            // Corrupted sequence — drop the head and resync.
            stream.last_delivered = stream.rcv_queue.pop_front().map(|seg| seg.sn);
            continue;
        }

        let mut payload = Vec::new();
        for segment in stream.rcv_queue.drain(..expected_count) {
            payload.extend_from_slice(&segment.data);
            stream.last_delivered = Some(segment.sn);
        }
        messages.push(payload);
    }

    messages
}

#[cfg(test)]
pub mod testutil {
    use super::{CMD_PUSH, ConnectionId, HEADER_SIZE};

    fn header(connection: ConnectionId, cmd: u8, sn: u32) -> Vec<u8> {
        let mut d = vec![0u8; HEADER_SIZE];
        d[0..4].copy_from_slice(&connection.conversation.to_le_bytes());
        d[4..8].copy_from_slice(&connection.token.to_le_bytes());
        d[8] = cmd;
        d[16..20].copy_from_slice(&sn.to_le_bytes());
        d
    }

    fn map_segments(datagram: &[u8], mut edit: impl FnMut(&mut [u8])) -> Vec<u8> {
        let mut out = datagram.to_vec();
        let mut offset = 0;
        while out.len() - offset >= HEADER_SIZE {
            let len =
                u32::from_le_bytes(out[offset + 24..offset + 28].try_into().unwrap()) as usize;
            if out.len() - offset - HEADER_SIZE < len {
                break;
            }
            edit(&mut out[offset..offset + HEADER_SIZE]);
            offset += HEADER_SIZE + len;
        }
        out
    }

    /// Build a raw KCP push datagram for `connection`.
    pub fn push(connection: ConnectionId, sn: u32, frg: u8, data: &[u8]) -> Vec<u8> {
        let mut d = header(connection, CMD_PUSH, sn);
        d[9] = frg;
        d[10..12].copy_from_slice(&10u16.to_le_bytes()); // wnd
        d[24..28].copy_from_slice(&u32::try_from(data.len()).unwrap().to_le_bytes());
        d.extend_from_slice(data);
        d
    }

    /// Build a raw KCP acknowledgement datagram for `connection`.
    pub fn ack(connection: ConnectionId, sn: u32, una: u32) -> Vec<u8> {
        let mut d = header(connection, 82, sn);
        d[20..24].copy_from_slice(&una.to_le_bytes());
        d
    }

    /// Read the connection identifier from a KCP datagram's first header.
    pub fn connection_of(datagram: &[u8]) -> ConnectionId {
        ConnectionId {
            conversation: u32::from_le_bytes(datagram[0..4].try_into().unwrap()),
            token: u32::from_le_bytes(datagram[4..8].try_into().unwrap()),
        }
    }

    /// Return a copy of `datagram` tagged with `connection`.
    pub fn with_connection(datagram: &[u8], connection: ConnectionId) -> Vec<u8> {
        map_segments(datagram, |h| {
            h[0..4].copy_from_slice(&connection.conversation.to_le_bytes());
            h[4..8].copy_from_slice(&connection.token.to_le_bytes());
        })
    }

    /// Return a copy of `datagram` with every segment's `sn` shifted by `delta`.
    pub fn with_shifted_sn(datagram: &[u8], delta: u32) -> Vec<u8> {
        map_segments(datagram, |h| {
            let sn = u32::from_le_bytes(h[16..20].try_into().unwrap());
            h[16..20].copy_from_slice(&sn.wrapping_add(delta).to_le_bytes());
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    impl KcpStreams {
        fn receive_payloads(&mut self, data: &[u8], direction: Direction) -> Vec<Vec<u8>> {
            self.receive(data, direction)
                .into_iter()
                .filter_map(|event| match event {
                    KcpEvent::Message { payload, .. } => Some(payload),
                    KcpEvent::Gap { .. } => None,
                })
                .collect()
        }
    }

    /// Build a raw KCP push datagram.
    fn push(sn: u32, frg: u8, data: &[u8]) -> Vec<u8> {
        testutil::push(
            ConnectionId {
                conversation: 1,
                token: 2,
            },
            sn,
            frg,
            data,
        )
    }

    fn ack(sn: u32) -> Vec<u8> {
        testutil::ack(
            ConnectionId {
                conversation: 1,
                token: 0,
            },
            sn,
            0,
        )
    }

    #[test]
    fn single_segment_message() {
        let mut kcp = KcpStreams::new();
        let datagram = push(7, 0, b"hello world");
        let msgs = kcp.receive_payloads(&datagram, Direction::Incoming);
        assert_eq!(msgs, vec![b"hello world".to_vec()]);
    }

    #[test]
    fn retransmissions_do_not_emit_duplicate_messages() {
        let mut kcp = KcpStreams::new();
        let first = push(10, 1, b"hello ");
        let last = push(11, 0, b"world");
        assert!(kcp.receive_payloads(&first, Direction::Incoming).is_empty());
        assert_eq!(
            kcp.receive_payloads(&last, Direction::Incoming),
            vec![b"hello world".to_vec()]
        );
        assert!(kcp.receive_payloads(&last, Direction::Incoming).is_empty());
        assert!(kcp.receive_payloads(&first, Direction::Incoming).is_empty());
    }

    #[test]
    fn new_conversations_can_restart_sequence_numbers() {
        let mut kcp = KcpStreams::new();
        assert_eq!(
            kcp.receive_payloads(&push(100, 0, b"old connection"), Direction::Incoming),
            vec![b"old connection".to_vec()]
        );
        let mut login = push(0, 0, b"new login");
        login[0..4].copy_from_slice(&3u32.to_le_bytes());
        assert_eq!(
            kcp.receive_payloads(&login, Direction::Incoming),
            vec![b"new login".to_vec()]
        );
    }

    #[test]
    fn interleaved_conversations_do_not_share_fragments() {
        let mut kcp = KcpStreams::new();
        let first_a = push(0, 1, b"first ");
        let last_a = push(1, 0, b"connection");
        let mut first_b = push(0, 1, b"second ");
        let mut last_b = push(1, 0, b"connection");
        first_b[4..8].copy_from_slice(&3u32.to_le_bytes());
        last_b[4..8].copy_from_slice(&3u32.to_le_bytes());
        assert!(
            kcp.receive_payloads(&first_a, Direction::Incoming)
                .is_empty()
        );
        assert!(
            kcp.receive_payloads(&first_b, Direction::Incoming)
                .is_empty()
        );
        assert_eq!(
            kcp.receive_payloads(&last_a, Direction::Incoming),
            vec![b"first connection".to_vec()]
        );
        assert_eq!(
            kcp.receive_payloads(&last_b, Direction::Incoming),
            vec![b"second connection".to_vec()]
        );
    }

    #[test]
    fn sequence_numbers_wrap() {
        let mut kcp = KcpStreams::new();
        assert!(
            kcp.receive_payloads(&push(u32::MAX, 1, b"A"), Direction::Incoming)
                .is_empty()
        );
        assert_eq!(
            kcp.receive_payloads(&push(0, 0, b"B"), Direction::Incoming),
            vec![b"AB".to_vec()]
        );
        assert_eq!(
            kcp.receive_payloads(&push(1, 0, b"next"), Direction::Incoming),
            vec![b"next".to_vec()]
        );
    }

    #[test]
    fn multi_segment_in_order() {
        let mut kcp = KcpStreams::new();
        // 3 fragments: frg=2 first, then 1, then 0.
        let d1 = push(10, 2, b"AAA");
        let d2 = push(11, 1, b"BBB");
        let d3 = push(12, 0, b"CCC");

        let m = kcp.receive_payloads(&d1, Direction::Incoming);
        assert!(m.is_empty());
        let m = kcp.receive_payloads(&d2, Direction::Incoming);
        assert!(m.is_empty());
        let m = kcp.receive_payloads(&d3, Direction::Incoming);
        assert_eq!(m, vec![b"AAABBBCCC".to_vec()]);
    }

    #[test]
    fn out_of_order_segments() {
        let mut kcp = KcpStreams::new();
        let d1 = push(20, 2, b"AAA");
        let d2 = push(21, 1, b"BBB");
        let d3 = push(22, 0, b"CCC");

        // Deliver in order: middle, first, last.
        assert!(kcp.receive_payloads(&d2, Direction::Incoming).is_empty());
        assert!(kcp.receive_payloads(&d1, Direction::Incoming).is_empty());
        let m = kcp.receive_payloads(&d3, Direction::Incoming);
        assert_eq!(m, vec![b"AAABBBCCC".to_vec()]);
    }

    #[test]
    fn multiple_kcp_headers_per_datagram() {
        let mut kcp = KcpStreams::new();
        // One datagram carrying an ack followed by a push (KCP packs these).
        let mut d = ack(5);
        d.extend_from_slice(&push(30, 0, b"payload"));

        let m = kcp.receive_payloads(&d, Direction::Incoming);
        assert_eq!(m, vec![b"payload".to_vec()]);
    }

    #[test]
    fn peer_ack_recovers_messages_after_a_capture_gap() {
        let mut kcp = KcpStreams::new();
        assert_eq!(
            kcp.receive_payloads(&push(0, 0, b"login"), Direction::Incoming),
            vec![b"login".to_vec()]
        );
        // Segment 1 reached the game but was missed by the capture.
        assert!(
            kcp.receive_payloads(&push(2, 0, b"inventory"), Direction::Incoming)
                .is_empty()
        );
        let mut acknowledgement = ack(2);
        acknowledgement[4..8].copy_from_slice(&2u32.to_le_bytes());
        acknowledgement[20..24].copy_from_slice(&3u32.to_le_bytes());
        assert!(
            kcp.receive(&acknowledgement, Direction::Outgoing)
                .is_empty()
        );
        let recovered = kcp.drain(Instant::now() + REORDER_WINDOW);
        assert!(matches!(recovered.as_slice(), [
            KcpEvent::Gap { interrupted: None, .. },
            KcpEvent::Message { connection: ConnectionId { conversation: 1, token: 2 }, direction: Direction::Incoming, payload }
        ] if payload == b"inventory"));
        assert_eq!(
            kcp.receive_payloads(&push(3, 0, b"next"), Direction::Incoming),
            vec![b"next".to_vec()]
        );
        assert!(
            kcp.receive_payloads(&push(1, 0, b"late duplicate"), Direction::Incoming)
                .is_empty()
        );
        assert_eq!(kcp.diagnostics().recovered_gaps, 1);
        assert_eq!(kcp.diagnostics().buffered_incoming, 0);
    }

    #[test]
    fn capture_gap_discards_the_damaged_message_without_joining_its_tail() {
        let mut kcp = KcpStreams::new();
        kcp.receive(&push(0, 0, b"login"), Direction::Incoming);
        kcp.receive(&push(1, 2, b"damaged first"), Direction::Incoming);
        // Missing sn=2, frg=1. The final fragment cannot form a message alone.
        kcp.receive(&push(3, 0, b"damaged tail"), Direction::Incoming);
        kcp.receive(&push(4, 1, b"whole "), Direction::Incoming);
        kcp.receive(&push(5, 0, b"inventory"), Direction::Incoming);
        let mut acknowledgement = ack(5);
        acknowledgement[4..8].copy_from_slice(&2u32.to_le_bytes());
        acknowledgement[20..24].copy_from_slice(&6u32.to_le_bytes());
        assert!(
            kcp.receive(&acknowledgement, Direction::Outgoing)
                .is_empty()
        );
        let recovered = kcp.drain(Instant::now() + REORDER_WINDOW);
        assert!(matches!(recovered.as_slice(), [
            KcpEvent::Gap { interrupted: Some((first, 2)), .. },
            KcpEvent::Message { payload, .. }
        ] if first == b"damaged first" && payload == b"whole inventory"));
        assert_eq!(kcp.diagnostics().discarded_fragments, 2);
    }

    #[test]
    fn gap_extending_past_a_fragmented_message_is_not_attributed_to_it() {
        let mut kcp = KcpStreams::new();
        let conn = ConnectionId {
            conversation: 1,
            token: 2,
        };
        kcp.receive(&push(0, 1, b"first"), Direction::Incoming);
        // Missing both the tail at 1 and an unidentified message at 2.
        kcp.receive(&push(3, 0, b"next"), Direction::Incoming);
        kcp.receive(&testutil::ack(conn, 3, 4), Direction::Outgoing);
        let recovered = kcp.drain(Instant::now() + REORDER_WINDOW);
        assert!(matches!(recovered.as_slice(), [
            KcpEvent::Gap { interrupted: None, .. },
            KcpEvent::Message { payload, .. }
        ] if payload == b"next"));
    }

    #[test]
    fn selective_ack_or_another_connection_does_not_skip_a_retransmittable_gap() {
        let mut kcp = KcpStreams::new();
        kcp.receive(&push(0, 0, b"login"), Direction::Incoming);
        kcp.receive(&push(2, 0, b"second"), Direction::Incoming);
        let mut acknowledgement = ack(2);
        acknowledgement[4..8].copy_from_slice(&2u32.to_le_bytes());
        acknowledgement[20..24].copy_from_slice(&1u32.to_le_bytes());
        // ACKing sn=2 alone does not acknowledge the gap at sn=1.
        assert!(
            kcp.receive(&acknowledgement, Direction::Outgoing)
                .is_empty()
        );
        acknowledgement[4..8].copy_from_slice(&99u32.to_le_bytes());
        acknowledgement[20..24].copy_from_slice(&3u32.to_le_bytes());
        assert!(
            kcp.receive(&acknowledgement, Direction::Outgoing)
                .is_empty()
        );
        assert!(kcp.drain(Instant::now() + REORDER_WINDOW).is_empty());
        assert_eq!(
            kcp.receive_payloads(&push(1, 0, b"first"), Direction::Incoming),
            vec![b"first".to_vec(), b"second".to_vec()]
        );
        assert_eq!(kcp.diagnostics().recovered_gaps, 0);
    }

    #[test]
    fn capture_gap_recovery_handles_sequence_wrap_and_early_ack() {
        let mut kcp = KcpStreams::new();
        kcp.receive(&push(u32::MAX - 1, 0, b"login"), Direction::Incoming);
        let mut acknowledgement = ack(0);
        acknowledgement[4..8].copy_from_slice(&2u32.to_le_bytes());
        acknowledgement[20..24].copy_from_slice(&1u32.to_le_bytes());
        assert!(
            kcp.receive(&acknowledgement, Direction::Outgoing)
                .is_empty()
        );
        assert!(
            kcp.receive(&push(0, 0, b"inventory"), Direction::Incoming)
                .is_empty()
        );
        let recovered = kcp.drain(Instant::now() + REORDER_WINDOW);
        assert!(matches!(recovered.as_slice(), [
            KcpEvent::Gap { .. }, KcpEvent::Message { payload, .. }
        ] if payload == b"inventory"));
        assert_eq!(kcp.diagnostics().recovered_gaps, 1);
    }

    #[test]
    fn directions_are_independent() {
        let mut kcp = KcpStreams::new();
        // Fragmented message on incoming; complete one on outgoing.
        let in1 = push(40, 1, b"XX");
        let out1 = push(9, 0, b"done");

        assert!(kcp.receive_payloads(&in1, Direction::Incoming).is_empty());
        let m = kcp.receive_payloads(&out1, Direction::Outgoing);
        assert_eq!(m, vec![b"done".to_vec()]);
        // Incoming still holds its lone fragment, waiting for the partner.
        assert_eq!(
            kcp.incoming[&ConnectionId {
                conversation: 1,
                token: 2
            }]
                .rcv_queue
                .len(),
            1
        );
    }

    #[test]
    fn incomplete_tail_segment_is_held() {
        let mut kcp = KcpStreams::new();
        // Claims 10 bytes, provides 4.
        let mut d = push(50, 0, b"1234");
        d[24..28].copy_from_slice(&10u32.to_le_bytes());

        assert!(kcp.receive_payloads(&d, Direction::Incoming).is_empty());
    }

    #[test]
    fn control_packets_are_ignored() {
        let mut kcp = KcpStreams::new();
        // 20-byte connect/disconnect control datagrams have no push cmd.
        let control = vec![0u8; 20];
        assert!(
            kcp.receive_payloads(&control, Direction::Incoming)
                .is_empty()
        );
    }

    #[test]
    fn desync_resync_after_overflow() {
        let mut kcp = KcpStreams::new();
        // Fill the buffer past MAX_RCV_BUF with non-contiguous segments.
        for i in 0..(u32::try_from(MAX_RCV_BUF).unwrap() + 10) {
            let d = push(1000 + i * 2, 0, &i.to_le_bytes()[..1]);
            kcp.receive_payloads(&d, Direction::Incoming);
        }
        // After resync, rcv_nxt points into a gap. Pushing exactly the next
        // expected sn must be accepted and emitted (the buffer already holds
        // the following segment, which is promoted alongside it).
        let next_sn = kcp.incoming[&ConnectionId {
            conversation: 1,
            token: 2,
        }]
            .rcv_nxt;
        let d = push(next_sn, 0, b"next");
        let m = kcp.receive_payloads(&d, Direction::Incoming);
        assert!(m.iter().any(|x| x == b"next"));
    }

    #[test]
    fn forgetting_a_connection_clears_both_directions_without_touching_others() {
        let mut kcp = KcpStreams::new();
        let conn_a = ConnectionId {
            conversation: 1,
            token: 2,
        };
        let conn_b = ConnectionId {
            conversation: 3,
            token: 4,
        };

        for conn in [conn_a, conn_b] {
            assert!(
                kcp.receive(&testutil::push(conn, 0, 1, b"first "), Direction::Incoming)
                    .is_empty()
            );
            assert!(
                kcp.receive(&testutil::push(conn, 0, 1, b"out "), Direction::Outgoing)
                    .is_empty()
            );
            assert_eq!(kcp.buffered(conn, Direction::Incoming), 1);
            assert_eq!(kcp.buffered(conn, Direction::Outgoing), 1);
        }

        kcp.forget(conn_a);
        assert_eq!(kcp.buffered(conn_a, Direction::Incoming), 0);
        assert_eq!(kcp.buffered(conn_a, Direction::Outgoing), 0);
        assert_eq!(kcp.buffered(conn_b, Direction::Incoming), 1);
        assert_eq!(kcp.buffered(conn_b, Direction::Outgoing), 1);

        let in_b = kcp.receive(&testutil::push(conn_b, 1, 0, b"msg"), Direction::Incoming);
        assert!(
            matches!(in_b.as_slice(), [KcpEvent::Message { connection, payload, .. }] if *connection == conn_b && payload == b"first msg")
        );

        let out_b = kcp.receive(&testutil::push(conn_b, 1, 0, b"done"), Direction::Outgoing);
        assert!(
            matches!(out_b.as_slice(), [KcpEvent::Message { connection, payload, .. }] if *connection == conn_b && payload == b"out done")
        );

        assert_eq!(kcp.buffered(conn_b, Direction::Incoming), 0);
        assert_eq!(kcp.buffered(conn_b, Direction::Outgoing), 0);
    }

    #[test]
    fn recovered_gaps_tracks_each_connection_and_direction_independently() {
        let mut kcp = KcpStreams::new();
        let conn_a = ConnectionId {
            conversation: 1,
            token: 2,
        };
        let conn_b = ConnectionId {
            conversation: 3,
            token: 4,
        };

        assert_eq!(kcp.recovered_gaps(conn_a, Direction::Incoming), 0);
        assert_eq!(kcp.recovered_gaps(conn_a, Direction::Outgoing), 0);

        // Outgoing gap on conn_a does not count as incoming gap on conn_a.
        kcp.receive(&testutil::push(conn_a, 0, 0, b"out0"), Direction::Outgoing);
        kcp.receive(&testutil::push(conn_a, 2, 0, b"out2"), Direction::Outgoing);
        kcp.receive(&testutil::ack(conn_a, 2, 3), Direction::Incoming);
        kcp.drain(Instant::now() + REORDER_WINDOW);
        assert_eq!(kcp.recovered_gaps(conn_a, Direction::Outgoing), 1);
        assert_eq!(kcp.recovered_gaps(conn_a, Direction::Incoming), 0);
        assert_eq!(kcp.recovered_gaps(conn_b, Direction::Incoming), 0);

        // Incoming gap on conn_b does not count on conn_a.
        kcp.receive(&testutil::push(conn_b, 0, 0, b"in0"), Direction::Incoming);
        kcp.receive(&testutil::push(conn_b, 2, 0, b"in2"), Direction::Incoming);
        kcp.receive(&testutil::ack(conn_b, 2, 3), Direction::Outgoing);
        kcp.drain(Instant::now() + REORDER_WINDOW);
        assert_eq!(kcp.recovered_gaps(conn_b, Direction::Incoming), 1);
        assert_eq!(kcp.recovered_gaps(conn_a, Direction::Incoming), 0);

        kcp.forget(conn_b);
        assert_eq!(kcp.recovered_gaps(conn_b, Direction::Incoming), 0);
    }
}
