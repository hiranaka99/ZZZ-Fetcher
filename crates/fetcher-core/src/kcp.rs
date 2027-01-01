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
/// Bytes one stream may hold while it waits for a missing segment. A full
/// buffer of the game's segments, which fit in an ordinary network packet,
/// stays below 2 MiB.
const MAX_RCV_BYTES: usize = 4 * 1024 * 1024;
/// The game uses one connection at a time, and a login replaces it.
const MAX_CONNECTIONS: usize = 64;
/// Bytes held for all connections other than the protected one. Whenever this
/// is exceeded, the largest holds over 512 KiB, more than any message the game
/// can split into 256 segments. A login being received is never the largest.
const MAX_UNPROTECTED_BYTES: usize = 32 * 1024 * 1024;
// PktMon can deliver the game's ACK before the incoming packet it acknowledges.
// Only wait on holes, never on a contiguous message.
const REORDER_WINDOW: Duration = Duration::from_millis(500);
/// How long a connection that seems to start after segment 0 waits for earlier
/// ones. On Windows 10, `PktMon` delivers over two seconds later than the other
/// sources. KCP starts at 0, so a login without a loss does not wait.
pub(crate) const START_WINDOW: Duration = Duration::from_secs(3);

#[derive(Debug, Clone)]
struct Segment {
    sn: u32,
    frg: u8,
    data: Vec<u8>,
    received_at: Instant,
    /// The same in Unix seconds.
    arrival: i64,
}

#[derive(Debug, Default)]
struct Stream {
    rcv_buf: BTreeMap<u32, Segment>,
    rcv_queue: VecDeque<Segment>,
    /// Data held in both of the above.
    bytes: usize,
    rcv_nxt: u32,
    rcv_nxt_known: bool,
    last_delivered: Option<u32>,
    /// When the first segment arrived, while earlier ones may still follow.
    starting: Option<Instant>,
    peer_una: Option<u32>,
    recovered_gaps: u64,
    discarded_fragments: u64,
}

impl Stream {
    fn buffered(&self) -> usize {
        self.rcv_buf.len() + self.rcv_queue.len()
    }

    fn overflows(&self) -> bool {
        self.rcv_buf.len() > MAX_RCV_BUF || self.bytes > MAX_RCV_BYTES
    }

    /// Whether to wait for segments before the first one seen. The capture has
    /// several sources, and the one that delivers first may have missed the
    /// beginning of the login. Nothing comes before segment 0.
    fn may_start_earlier(&self, now: Instant) -> bool {
        self.starting
            .is_some_and(|at| now.saturating_duration_since(at) < START_WINDOW)
            && self.rcv_queue.front().is_some_and(|first| first.sn != 0)
            && self.rcv_queue.len() <= MAX_RCV_BUF
            && !self.overflows()
    }

    fn has_started(&self, now: Instant) -> bool {
        self.rcv_nxt_known && !self.may_start_earlier(now)
    }
}

/// Both directions of one connection.
#[derive(Debug, Default)]
struct Connection {
    incoming: Stream,
    outgoing: Stream,
    heard_incoming: bool,
    heard_outgoing: bool,
    /// Position in the order of arrival of its first segment.
    first_heard: u64,
    /// Position in the order of arrival of its latest segment.
    last_heard: u64,
}

impl Connection {
    fn stream(&self, direction: Direction) -> &Stream {
        match direction {
            Direction::Incoming => &self.incoming,
            Direction::Outgoing => &self.outgoing,
        }
    }

    fn heard_both_ways(&self) -> bool {
        self.heard_incoming && self.heard_outgoing
    }

    fn buffered_bytes(&self) -> usize {
        self.incoming.bytes + self.outgoing.bytes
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
        /// When its last segment arrived, in Unix seconds.
        arrival: i64,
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

/// Independent reassembly state per connection and direction. Connection IDs
/// come from the network, so both their number and their data are limited.
#[derive(Debug, Default)]
pub struct KcpStreams {
    connections: BTreeMap<ConnectionId, Connection>,
    protected: Option<ConnectionId>,
    heard: u64,
    dropped: u64,
}

impl KcpStreams {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed one UDP datagram (raw bytes after the UDP header) and return all
    /// fully reassembled messages and capture gaps in stream order.
    pub fn receive(&mut self, data: &[u8], direction: Direction, arrival: i64) -> Vec<KcpEvent> {
        let now = Instant::now();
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
                let (stream, peer) = self.heard_from(connection, direction);
                if peer
                    .peer_una
                    .is_none_or(|old| una.wrapping_sub(old).cast_signed() > 0)
                {
                    peer.peer_una = Some(una);
                }
                if cmd == CMD_PUSH && len > 0 {
                    let payload = data[offset + HEADER_SIZE..offset + HEADER_SIZE + len].to_vec();
                    push_segment(
                        stream,
                        Segment {
                            sn,
                            frg,
                            data: payload,
                            received_at: now,
                            arrival,
                        },
                    );
                }
            }

            offset += HEADER_SIZE + len;
        }

        let events = self.drain(now);
        self.limit_bytes();
        events
    }

    /// Never drop this connection to make room for others. Pass the one whose
    /// login is active. It replaces the connection protected before.
    pub fn protect(&mut self, connection: ConnectionId) {
        self.protected = Some(connection);
    }

    /// The stream a segment belongs to, then the opposite one.
    fn heard_from(
        &mut self,
        connection: ConnectionId,
        direction: Direction,
    ) -> (&mut Stream, &mut Stream) {
        if !self.connections.contains_key(&connection) && self.connections.len() >= MAX_CONNECTIONS
        {
            // Made-up IDs are not answered, so drop those first.
            let oldest = self
                .unprotected()
                .min_by_key(|(_, known)| (known.heard_both_ways(), known.last_heard))
                .map(|(id, _)| id);
            self.drop_for_room(oldest);
        }
        self.heard += 1;
        let known = self
            .connections
            .entry(connection)
            .or_insert_with(|| Connection {
                first_heard: self.heard,
                ..Connection::default()
            });
        known.last_heard = self.heard;
        match direction {
            Direction::Incoming => {
                known.heard_incoming = true;
                (&mut known.incoming, &mut known.outgoing)
            }
            Direction::Outgoing => {
                known.heard_outgoing = true;
                (&mut known.outgoing, &mut known.incoming)
            }
        }
    }

    fn unprotected(&self) -> impl Iterator<Item = (ConnectionId, &Connection)> {
        self.connections
            .iter()
            .map(|(&id, known)| (id, known))
            .filter(|(id, _)| self.protected != Some(*id))
    }

    fn limit_bytes(&mut self) {
        loop {
            let sizes = self
                .unprotected()
                .map(|(id, known)| (known.buffered_bytes(), id));
            let (total, largest) = sizes.fold((0, None), |(total, largest), size| {
                (total + size.0, largest.max(Some(size)))
            });
            if total <= MAX_UNPROTECTED_BYTES {
                return;
            }
            self.drop_for_room(largest.map(|(_, id)| id));
        }
    }

    fn drop_for_room(&mut self, connection: Option<ConnectionId>) {
        let Some(connection) = connection else {
            return;
        };
        self.forget(connection);
        // Once is enough: whoever makes up connections could fill the log too.
        if self.dropped == 0 {
            tracing::warn!("too many game connections at once; dropping the least likely ones");
        }
        self.dropped += 1;
    }

    /// Also called on idle polls so an acknowledged hole cannot stall a quiet stream.
    pub fn drain(&mut self, now: Instant) -> Vec<KcpEvent> {
        let mut events = Vec::new();
        // A new login replaces the one before it, so that one must not come out
        // later because it still waits for its start.
        let started = self.connections.values();
        let started = started.filter(|known| known.incoming.has_started(now));
        let latest = started.map(|known| known.first_heard).max();
        let mut connections: Vec<_> = self.connections.iter_mut().collect();
        connections.sort_unstable_by_key(|(_, known)| known.first_heard);
        for (&connection, known) in connections {
            if latest.is_some_and(|latest| known.first_heard < latest) {
                known.incoming.starting = None;
                known.outgoing.starting = None;
            }
            for (direction, stream) in [
                (Direction::Incoming, &mut known.incoming),
                (Direction::Outgoing, &mut known.outgoing),
            ] {
                drain_available(stream, connection, direction, now, &mut events);
            }
        }
        events
    }

    /// Whether what the server sent on some connection still waits for its start.
    pub fn is_starting(&self) -> bool {
        let mut connections = self.connections.values();
        connections.any(|known| known.incoming.starting.is_some())
    }

    /// Drop any reassembly streams held for `connection` in both directions.
    pub fn forget(&mut self, connection: ConnectionId) {
        self.connections.remove(&connection);
    }

    fn stream(&self, connection: ConnectionId, direction: Direction) -> Option<&Stream> {
        self.connections
            .get(&connection)
            .map(|known| known.stream(direction))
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
        let mut all = Diagnostics::default();
        for known in self.connections.values() {
            all.buffered_incoming += known.incoming.buffered();
            all.buffered_outgoing += known.outgoing.buffered();
            for stream in [&known.incoming, &known.outgoing] {
                all.recovered_gaps += stream.recovered_gaps;
                all.discarded_fragments += stream.discarded_fragments;
            }
        }
        all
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
        stream.starting = Some(segment.received_at);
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
    stream.bytes += segment.data.len();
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
    if stream.may_start_earlier(now) {
        return;
    }
    stream.starting = None;
    loop {
        while let Some((payload, arrival)) = pop_message(stream) {
            events.push(KcpEvent::Message {
                connection,
                direction,
                payload,
                arrival,
            });
        }
        let Some(oldest) = stream
            .rcv_buf
            .values()
            .min_by_key(|seg| seg.sn.wrapping_sub(stream.rcv_nxt))
        else {
            break;
        };
        let overflow = stream.overflows();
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
        stream.bytes = stream.rcv_buf.values().map(|seg| seg.data.len()).sum();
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

/// Pop the next complete message and its arrival, leaving incomplete fragments
/// in the queue.
fn pop_message(stream: &mut Stream) -> Option<(Vec<u8>, i64)> {
    while let Some(first) = stream.rcv_queue.front() {
        let expected_count = usize::from(first.frg) + 1;
        if stream.rcv_queue.len() < expected_count {
            return None;
        }

        // Verify the fragment sequence: frg must run N-1, N-2, ..., 0.
        let complete = (0..expected_count)
            .all(|i| usize::from(stream.rcv_queue[i].frg) == expected_count - 1 - i);

        if !complete {
            // Corrupted sequence — drop the head and resync.
            if let Some(head) = stream.rcv_queue.pop_front() {
                stream.last_delivered = Some(head.sn);
                stream.bytes -= head.data.len();
            }
            continue;
        }

        let last = &stream.rcv_queue[expected_count - 1];
        let arrival = last.arrival;
        stream.last_delivered = Some(last.sn);
        let mut segments = stream.rcv_queue.drain(..expected_count);
        let mut payload = segments.next().unwrap().data;
        for segment in segments {
            payload.extend_from_slice(&segment.data);
        }
        stream.bytes -= payload.len();
        return Some((payload, arrival));
    }
    None
}

#[cfg(any(test, feature = "testutil"))]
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
    use super::testutil::{ack, push};
    use super::*;

    const CONN_A: ConnectionId = ConnectionId {
        conversation: 1,
        token: 2,
    };
    const CONN_B: ConnectionId = ConnectionId {
        conversation: 3,
        token: 4,
    };

    impl KcpStreams {
        fn hear(&mut self, data: &[u8], direction: Direction) -> Vec<KcpEvent> {
            self.receive(data, direction, 0)
        }

        fn receive_payloads(&mut self, data: &[u8], direction: Direction) -> Vec<Vec<u8>> {
            let mut events = self.hear(data, direction);
            // Most tests start at a segment other than 0.
            for known in self.connections.values_mut() {
                known.incoming.starting = None;
                known.outgoing.starting = None;
            }
            events.extend(self.drain(Instant::now()));
            events
                .into_iter()
                .filter_map(|event| match event {
                    KcpEvent::Message { payload, .. } => Some(payload),
                    KcpEvent::Gap { .. } => None,
                })
                .collect()
        }
    }

    #[test]
    fn single_segment_message() {
        let mut kcp = KcpStreams::new();
        let datagram = push(CONN_A, 7, 0, b"hello world");
        let msgs = kcp.receive_payloads(&datagram, Direction::Incoming);
        assert_eq!(msgs, vec![b"hello world".to_vec()]);
    }

    #[test]
    fn retransmissions_do_not_emit_duplicate_messages() {
        let mut kcp = KcpStreams::new();
        let first = push(CONN_A, 10, 1, b"hello ");
        let last = push(CONN_A, 11, 0, b"world");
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
            kcp.receive_payloads(
                &push(CONN_A, 100, 0, b"old connection"),
                Direction::Incoming
            ),
            vec![b"old connection".to_vec()]
        );
        let new_connection = ConnectionId {
            conversation: 3,
            ..CONN_A
        };
        let login = push(new_connection, 0, 0, b"new login");
        assert_eq!(
            kcp.receive_payloads(&login, Direction::Incoming),
            vec![b"new login".to_vec()]
        );
    }

    #[test]
    fn connections_with_different_tokens_do_not_share_fragments() {
        let mut kcp = KcpStreams::new();
        let first_a = push(CONN_A, 0, 1, b"first ");
        let last_a = push(CONN_A, 1, 0, b"connection");
        let other_token = ConnectionId { token: 3, ..CONN_A };
        let first_b = push(other_token, 0, 1, b"second ");
        let last_b = push(other_token, 1, 0, b"connection");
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
            kcp.receive_payloads(&push(CONN_A, u32::MAX, 1, b"A"), Direction::Incoming)
                .is_empty()
        );
        assert_eq!(
            kcp.receive_payloads(&push(CONN_A, 0, 0, b"B"), Direction::Incoming),
            vec![b"AB".to_vec()]
        );
        assert_eq!(
            kcp.receive_payloads(&push(CONN_A, 1, 0, b"next"), Direction::Incoming),
            vec![b"next".to_vec()]
        );
    }

    #[test]
    fn multi_segment_in_order() {
        let mut kcp = KcpStreams::new();
        // 3 fragments: frg=2 first, then 1, then 0.
        let d1 = push(CONN_A, 10, 2, b"AAA");
        let d2 = push(CONN_A, 11, 1, b"BBB");
        let d3 = push(CONN_A, 12, 0, b"CCC");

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
        let d1 = push(CONN_A, 20, 2, b"AAA");
        let d2 = push(CONN_A, 21, 1, b"BBB");
        let d3 = push(CONN_A, 22, 0, b"CCC");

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
        let other = ConnectionId { token: 0, ..CONN_A };
        let mut d = ack(other, 5, 0);
        d.extend_from_slice(&push(CONN_A, 30, 0, b"payload"));

        let m = kcp.receive_payloads(&d, Direction::Incoming);
        assert_eq!(m, vec![b"payload".to_vec()]);
    }

    #[test]
    fn a_login_waits_for_the_segments_before_the_first_one_seen() {
        for start in [0, 1, 700] {
            let segment = |number: u8| push(CONN_A, start + u32::from(number), 0, &[number]);
            let mut kcp = KcpStreams::new();
            let mut events = Vec::new();
            for number in [2, 1, 2, 0, 1, 3] {
                events.extend(kcp.hear(&segment(number), Direction::Incoming));
            }
            // Nothing can come before segment 0, so that one ends the wait.
            assert_eq!(events.len(), if start == 0 { 4 } else { 0 });
            // PktMon may deliver this much later than the other sources.
            let late = kcp.drain(Instant::now() + Duration::from_millis(2500));
            assert!(late.is_empty() && kcp.is_starting() == (start != 0));
            events.extend(kcp.drain(Instant::now() + START_WINDOW));
            assert!(!kcp.is_starting());
            let payloads: Vec<_> = events
                .iter()
                .map(|event| match event {
                    KcpEvent::Message { payload, .. } => payload[0],
                    KcpEvent::Gap { .. } => panic!("there is no gap"),
                })
                .collect();
            assert_eq!(payloads, [0, 1, 2, 3], "{start}");
            // From then on, messages are not held up.
            assert_eq!(kcp.hear(&segment(4), Direction::Incoming).len(), 1);
        }
    }

    #[test]
    fn a_waiting_login_comes_out_before_a_newer_one() {
        // IDs say nothing about the order.
        for (old, new) in [(CONN_A, CONN_B), (CONN_B, CONN_A)] {
            let mut kcp = KcpStreams::new();
            let first = kcp.receive(&push(old, 1, 0, b"old"), Direction::Incoming, 5);
            assert!(first.is_empty());
            let events = kcp.receive(&push(new, 0, 0, b"new"), Direction::Incoming, 7);
            let order: Vec<_> = events
                .iter()
                .map(|event| match event {
                    KcpEvent::Message {
                        connection,
                        arrival,
                        ..
                    } => (*connection, *arrival),
                    KcpEvent::Gap { .. } => panic!("there is no gap"),
                })
                .collect();
            assert_eq!(order, [(old, 5), (new, 7)]);
        }
    }

    #[test]
    fn invalid_fragment_countdown_drops_only_the_head() {
        let mut kcp = KcpStreams::new();
        let mut datagram = push(CONN_A, 7, 2, b"damaged");
        datagram.extend_from_slice(&push(CONN_A, 8, 0, b"first"));
        datagram.extend_from_slice(&push(CONN_A, 9, 0, b"second"));
        assert_eq!(
            kcp.receive_payloads(&datagram, Direction::Incoming),
            vec![b"first".to_vec(), b"second".to_vec()]
        );
        assert!(kcp.hear(&datagram, Direction::Incoming).is_empty());
    }

    #[test]
    fn peer_ack_recovers_messages_after_a_capture_gap() {
        let mut kcp = KcpStreams::new();
        assert_eq!(
            kcp.receive_payloads(&push(CONN_A, 0, 0, b"login"), Direction::Incoming),
            vec![b"login".to_vec()]
        );
        // Segment 1 reached the game but was missed by the capture.
        assert!(
            kcp.receive_payloads(&push(CONN_A, 2, 0, b"inventory"), Direction::Incoming)
                .is_empty()
        );
        assert!(kcp.hear(&ack(CONN_A, 2, 3), Direction::Outgoing).is_empty());
        let recovered = kcp.drain(Instant::now() + REORDER_WINDOW);
        assert!(matches!(recovered.as_slice(), [
            KcpEvent::Gap { interrupted: None, .. },
            KcpEvent::Message { connection: CONN_A, direction: Direction::Incoming, payload, .. }
        ] if payload == b"inventory"));
        assert_eq!(
            kcp.receive_payloads(&push(CONN_A, 3, 0, b"next"), Direction::Incoming),
            vec![b"next".to_vec()]
        );
        assert!(
            kcp.receive_payloads(&push(CONN_A, 1, 0, b"late duplicate"), Direction::Incoming)
                .is_empty()
        );
        assert_eq!(kcp.diagnostics().recovered_gaps, 1);
        assert_eq!(kcp.diagnostics().buffered_incoming, 0);
    }

    #[test]
    fn capture_gap_discards_the_damaged_message_without_joining_its_tail() {
        let mut kcp = KcpStreams::new();
        kcp.hear(&push(CONN_A, 0, 0, b"login"), Direction::Incoming);
        kcp.hear(&push(CONN_A, 1, 2, b"damaged first"), Direction::Incoming);
        // Missing sn=2, frg=1. The final fragment cannot form a message alone.
        kcp.hear(&push(CONN_A, 3, 0, b"damaged tail"), Direction::Incoming);
        kcp.hear(&push(CONN_A, 4, 1, b"whole "), Direction::Incoming);
        kcp.hear(&push(CONN_A, 5, 0, b"inventory"), Direction::Incoming);
        assert!(kcp.hear(&ack(CONN_A, 5, 6), Direction::Outgoing).is_empty());
        let recovered = kcp.drain(Instant::now() + REORDER_WINDOW);
        assert!(matches!(recovered.as_slice(), [
            KcpEvent::Gap { interrupted: Some((first, 2)), .. },
            KcpEvent::Message { payload, .. }
        ] if first == b"damaged first" && payload == b"whole inventory"));
        assert_eq!(kcp.diagnostics().discarded_fragments, 2);
        assert_eq!(kcp.connections[&CONN_A].buffered_bytes(), 0);
    }

    #[test]
    fn gap_extending_past_a_fragmented_message_is_not_attributed_to_it() {
        let mut kcp = KcpStreams::new();
        kcp.hear(&push(CONN_A, 0, 1, b"first"), Direction::Incoming);
        // Missing both the tail at 1 and an unidentified message at 2.
        kcp.hear(&push(CONN_A, 3, 0, b"next"), Direction::Incoming);
        kcp.hear(&ack(CONN_A, 3, 4), Direction::Outgoing);
        let recovered = kcp.drain(Instant::now() + REORDER_WINDOW);
        assert!(matches!(recovered.as_slice(), [
            KcpEvent::Gap { interrupted: None, .. },
            KcpEvent::Message { payload, .. }
        ] if payload == b"next"));
    }

    #[test]
    fn selective_ack_or_another_connection_does_not_skip_a_retransmittable_gap() {
        let mut kcp = KcpStreams::new();
        kcp.hear(&push(CONN_A, 0, 0, b"login"), Direction::Incoming);
        kcp.hear(&push(CONN_A, 2, 0, b"second"), Direction::Incoming);
        // ACKing sn=2 alone does not acknowledge the gap at sn=1.
        assert!(kcp.hear(&ack(CONN_A, 2, 1), Direction::Outgoing).is_empty());
        let other = ConnectionId {
            token: 99,
            ..CONN_A
        };
        assert!(kcp.hear(&ack(other, 2, 3), Direction::Outgoing).is_empty());
        assert!(kcp.drain(Instant::now() + REORDER_WINDOW).is_empty());
        assert_eq!(
            kcp.receive_payloads(&push(CONN_A, 1, 0, b"first"), Direction::Incoming),
            vec![b"first".to_vec(), b"second".to_vec()]
        );
        assert_eq!(kcp.diagnostics().recovered_gaps, 0);
    }

    #[test]
    fn capture_gap_recovery_handles_sequence_wrap_and_early_ack() {
        let mut kcp = KcpStreams::new();
        kcp.hear(
            &push(CONN_A, u32::MAX - 1, 0, b"login"),
            Direction::Incoming,
        );
        assert_eq!(kcp.drain(Instant::now() + START_WINDOW).len(), 1);
        assert!(kcp.hear(&ack(CONN_A, 0, 1), Direction::Outgoing).is_empty());
        assert!(
            kcp.hear(&push(CONN_A, 0, 0, b"inventory"), Direction::Incoming)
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
        let in1 = push(CONN_A, 40, 1, b"XX");
        let out1 = push(CONN_A, 9, 0, b"done");

        assert!(kcp.receive_payloads(&in1, Direction::Incoming).is_empty());
        let m = kcp.receive_payloads(&out1, Direction::Outgoing);
        assert_eq!(m, vec![b"done".to_vec()]);
        // Incoming still holds its lone fragment, waiting for the partner.
        assert_eq!(kcp.connections[&CONN_A].incoming.rcv_queue.len(), 1);
    }

    #[test]
    fn incomplete_tail_segment_is_discarded() {
        let mut kcp = KcpStreams::new();
        // Claims 10 bytes, provides 4.
        let mut d = push(CONN_A, 50, 0, b"1234");
        d[24..28].copy_from_slice(&10u32.to_le_bytes());

        assert!(kcp.hear(&d, Direction::Incoming).is_empty());
        assert_eq!(kcp.buffered(CONN_A, Direction::Incoming), 0);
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
            let d = push(CONN_A, 1000 + i * 2, 0, &i.to_le_bytes()[..1]);
            kcp.receive_payloads(&d, Direction::Incoming);
        }
        // After resync, rcv_nxt points into a gap. Pushing exactly the next
        // expected sn must be accepted and emitted (the buffer already holds
        // the following segment, which is promoted alongside it).
        let next_sn = kcp.connections[&CONN_A].incoming.rcv_nxt;
        let d = push(CONN_A, next_sn, 0, b"next");
        let m = kcp.receive_payloads(&d, Direction::Incoming);
        assert!(m.iter().any(|x| x == b"next"));
    }

    #[test]
    fn forgetting_a_connection_clears_both_directions_without_touching_others() {
        let mut kcp = KcpStreams::new();
        for conn in [CONN_A, CONN_B] {
            assert!(
                kcp.hear(&push(conn, 0, 1, b"first "), Direction::Incoming)
                    .is_empty()
            );
            assert!(
                kcp.hear(&push(conn, 0, 1, b"out "), Direction::Outgoing)
                    .is_empty()
            );
            assert_eq!(kcp.buffered(conn, Direction::Incoming), 1);
            assert_eq!(kcp.buffered(conn, Direction::Outgoing), 1);
        }

        kcp.forget(CONN_A);
        assert_eq!(kcp.buffered(CONN_A, Direction::Incoming), 0);
        assert_eq!(kcp.buffered(CONN_A, Direction::Outgoing), 0);
        assert_eq!(kcp.buffered(CONN_B, Direction::Incoming), 1);
        assert_eq!(kcp.buffered(CONN_B, Direction::Outgoing), 1);

        let in_b = kcp.hear(&push(CONN_B, 1, 0, b"msg"), Direction::Incoming);
        assert!(
            matches!(in_b.as_slice(), [KcpEvent::Message { connection, payload, .. }] if *connection == CONN_B && payload == b"first msg")
        );

        let out_b = kcp.hear(&push(CONN_B, 1, 0, b"done"), Direction::Outgoing);
        assert!(
            matches!(out_b.as_slice(), [KcpEvent::Message { connection, payload, .. }] if *connection == CONN_B && payload == b"out done")
        );

        assert_eq!(kcp.buffered(CONN_B, Direction::Incoming), 0);
        assert_eq!(kcp.buffered(CONN_B, Direction::Outgoing), 0);
    }

    #[test]
    fn recovered_gaps_tracks_each_connection_and_direction_independently() {
        let mut kcp = KcpStreams::new();
        assert_eq!(kcp.recovered_gaps(CONN_A, Direction::Incoming), 0);
        assert_eq!(kcp.recovered_gaps(CONN_A, Direction::Outgoing), 0);

        // Outgoing gap on CONN_A does not count as incoming gap on CONN_A.
        kcp.hear(&push(CONN_A, 0, 0, b"out0"), Direction::Outgoing);
        kcp.hear(&push(CONN_A, 2, 0, b"out2"), Direction::Outgoing);
        kcp.hear(&ack(CONN_A, 2, 3), Direction::Incoming);
        kcp.drain(Instant::now() + REORDER_WINDOW);
        assert_eq!(kcp.recovered_gaps(CONN_A, Direction::Outgoing), 1);
        assert_eq!(kcp.recovered_gaps(CONN_A, Direction::Incoming), 0);
        assert_eq!(kcp.recovered_gaps(CONN_B, Direction::Incoming), 0);

        // Incoming gap on CONN_B does not count on CONN_A.
        kcp.hear(&push(CONN_B, 0, 0, b"in0"), Direction::Incoming);
        kcp.hear(&push(CONN_B, 2, 0, b"in2"), Direction::Incoming);
        kcp.hear(&ack(CONN_B, 2, 3), Direction::Outgoing);
        kcp.drain(Instant::now() + REORDER_WINDOW);
        assert_eq!(kcp.recovered_gaps(CONN_B, Direction::Incoming), 1);
        assert_eq!(kcp.recovered_gaps(CONN_A, Direction::Incoming), 0);

        kcp.forget(CONN_B);
        assert_eq!(kcp.recovered_gaps(CONN_B, Direction::Incoming), 0);
    }

    fn numbered(conversation: u32) -> ConnectionId {
        ConnectionId {
            conversation,
            token: 77,
        }
    }

    #[test]
    fn a_flood_of_connections_spares_the_active_one_and_one_being_answered() {
        let mut kcp = KcpStreams::new();
        // The active connection has been quiet since the flood began.
        kcp.hear(&push(CONN_A, 0, 1, b"active "), Direction::Incoming);
        kcp.protect(CONN_A);
        // The game has just asked for a new login and got half of the answer.
        kcp.hear(&push(CONN_B, 0, 0, b"request"), Direction::Outgoing);
        kcp.hear(&push(CONN_B, 0, 1, b"new "), Direction::Incoming);
        for id in 0..10_000 {
            kcp.hear(&push(numbered(id), 0, 1, &[0; 1000]), Direction::Incoming);
            assert!(kcp.connections.len() <= MAX_CONNECTIONS);
        }
        // Many IDs in one datagram are no way around the limit.
        let packed: Vec<u8> = (0..2000).flat_map(|id| ack(numbered(id), 0, 0)).collect();
        kcp.hear(&packed, Direction::Incoming);
        assert_eq!(kcp.connections.len(), MAX_CONNECTIONS);
        for (connection, whole) in [(CONN_A, &b"active login"[..]), (CONN_B, b"new login")] {
            assert_eq!(
                kcp.receive_payloads(&push(connection, 1, 0, b"login"), Direction::Incoming),
                vec![whole.to_vec()]
            );
        }
    }

    #[test]
    fn connections_after_a_flood_are_still_read() {
        let mut kcp = KcpStreams::new();
        // Even if every made-up connection was answered.
        for id in 0..1000 {
            kcp.hear(&push(numbered(id), 0, 1, b"x"), Direction::Incoming);
            kcp.hear(&ack(numbered(id), 0, 1), Direction::Outgoing);
        }
        kcp.hear(&push(CONN_A, 0, 1, b"new "), Direction::Incoming);
        assert_eq!(
            kcp.receive_payloads(&push(CONN_A, 1, 0, b"login"), Direction::Incoming),
            vec![b"new login".to_vec()]
        );
    }

    #[test]
    fn buffered_bytes_are_limited_and_a_login_in_progress_survives() {
        static HUGE: [u8; 60_000] = [0; 60_000];
        let mut kcp = KcpStreams::new();
        kcp.hear(&push(CONN_A, 0, 1, b"new "), Direction::Incoming);
        for sn in 0..200 {
            for id in 0..20 {
                // Never complete: the countdown starts at its highest value.
                let frg = 255 - u8::try_from(sn).unwrap();
                kcp.hear(&push(numbered(id), sn, frg, &HUGE), Direction::Incoming);
                let held: usize = kcp
                    .connections
                    .values()
                    .map(Connection::buffered_bytes)
                    .sum();
                assert!(held <= MAX_UNPROTECTED_BYTES);
            }
        }
        assert_eq!(
            kcp.receive_payloads(&push(CONN_A, 1, 0, b"login"), Direction::Incoming),
            vec![b"new login".to_vec()]
        );
    }

    #[test]
    fn out_of_order_data_of_the_protected_connection_is_limited() {
        static HUGE: [u8; 60_000] = [0; 60_000];
        let mut kcp = KcpStreams::new();
        kcp.protect(CONN_A);
        kcp.hear(&push(CONN_A, 0, 0, b"login"), Direction::Incoming);
        for sn in 1..500 {
            kcp.hear(&push(CONN_A, sn * 2, 0, &HUGE), Direction::Incoming);
            assert!(kcp.connections[&CONN_A].buffered_bytes() <= MAX_RCV_BYTES);
        }
        assert!(kcp.recovered_gaps(CONN_A, Direction::Incoming) > 0);
    }
}
