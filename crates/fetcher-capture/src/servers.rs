//! The servers that the game writes to. Anyone on the same network can send
//! packets that look like the game server's, so a reply counts only if the
//! game wrote to its sender.
use crate::Packet;
use std::collections::VecDeque;
use std::net::IpAddr;
use std::time::{Duration, Instant};

/// A reply can be seen before the packet it answers: raw sockets and Npcap
/// deliver at once, while PktMon on Windows 10 can take over two seconds. A
/// login whose first replies expire before the others is lost.
const HOLD: Duration = Duration::from_secs(5);
pub(super) const MAX_HELD: usize = 512;
/// The game writes to its server all the time, so one dropped here returns.
pub(super) const MAX_SERVERS: usize = 64;
/// How long a server is heard without being written to. The game answers
/// within [`HOLD`], so one that is still in use returns without a loss.
const SILENCE: Duration = Duration::from_secs(30);

/// The game's port and the server it wrote to.
pub(super) type Server = (u16, IpAddr);

/// Every time here is when a packet arrived, even if it was decided on later.
/// Packets of different ports can therefore come out of order, so a packet's
/// time only says what has expired on its own port.
#[derive(Default)]
pub(super) struct Servers {
    /// With when it was last written to, the latest at the end.
    known: VecDeque<(Instant, Server)>,
    held: VecDeque<(Instant, Server, Packet)>,
}

impl Servers {
    pub(super) fn knows(&self, server: Server, at: Instant) -> bool {
        self.known
            .iter()
            .any(|(written, known)| *known == server && recent(*written, at, SILENCE))
    }

    /// Forgets the servers and replies of ports that changed hands.
    pub(super) fn retain(&mut self, mut keep: impl FnMut(Server) -> bool) {
        self.known.retain(|(_, server)| keep(*server));
        self.held.retain(|(_, server, _)| keep(*server));
    }

    /// The reply, if the game wrote to its sender. Otherwise it waits for that.
    pub(super) fn reply(&mut self, server: Server, packet: Packet, at: Instant) -> Option<Packet> {
        self.expire(server.0, at);
        if self.knows(server, at) {
            return Some(packet);
        }
        if self.held.len() == MAX_HELD {
            self.held.pop_front();
        }
        self.held.push_back((at, server, packet));
        None
    }

    /// The game wrote to this server. Returns the replies that waited for it.
    pub(super) fn written(&mut self, server: Server, at: Instant) -> Vec<Packet> {
        self.expire(server.0, at);
        self.known.retain(|(_, known)| *known != server);
        if self.known.len() == MAX_SERVERS {
            self.known.pop_front();
        }
        self.known.push_back((at, server));
        let (answers, held) = std::mem::take(&mut self.held)
            .into_iter()
            .partition::<VecDeque<_>, _>(|(_, from, _)| *from == server);
        self.held = held;
        answers.into_iter().map(|(.., packet)| packet).collect()
    }

    fn expire(&mut self, port: u16, at: Instant) {
        self.known
            .retain(|(written, known)| known.0 != port || recent(*written, at, SILENCE));
        self.held
            .retain(|(held, server, _)| server.0 != port || recent(*held, at, HOLD));
    }

    #[cfg(test)]
    pub(super) fn counts(&self) -> (usize, usize) {
        (self.known.len(), self.held.len())
    }
}

fn recent(earlier: Instant, at: Instant, limit: Duration) -> bool {
    at.saturating_duration_since(earlier) < limit
}

#[cfg(test)]
mod tests {
    use super::*;
    use fetcher_core::frame::FrameKind;

    const SERVER: Server = (5000, IpAddr::V4(std::net::Ipv4Addr::new(203, 0, 113, 5)));

    fn packet(number: u8) -> Packet {
        Packet {
            kind: FrameKind::Ip,
            bytes: vec![number],
            timestamp: 0,
        }
    }

    fn numbers(packets: impl IntoIterator<Item = Packet>) -> Vec<u8> {
        packets.into_iter().map(|it| it.bytes[0]).collect()
    }

    #[test]
    fn a_server_the_game_stopped_writing_to_waits_for_an_answer() {
        let (mut servers, start) = (Servers::default(), Instant::now());
        let at = |ms| start + Duration::from_millis(ms);
        assert!(servers.written(SERVER, at(0)).is_empty());
        assert!(servers.written(SERVER, at(20_000)).is_empty());
        assert_eq!(numbers(servers.reply(SERVER, packet(1), at(49_999))), [1]);
        assert!(servers.reply(SERVER, packet(2), at(50_000)).is_none());
        assert_eq!(numbers(servers.written(SERVER, at(50_100))), [2]);
    }

    #[test]
    fn another_ports_packet_does_not_expire_an_early_reply() {
        let (mut servers, start) = (Servers::default(), Instant::now());
        let at = |ms| start + Duration::from_millis(ms);
        assert!(servers.reply(SERVER, packet(1), at(0)).is_none());
        assert!(servers.written((5001, SERVER.1), at(5500)).is_empty());
        // Sent right after the reply, but decided on later.
        assert_eq!(numbers(servers.written(SERVER, at(10))), [1]);
    }
}
