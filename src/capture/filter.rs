//! Lets only the game's own traffic through. A capture sees the whole PC, and
//! a login can be made up from public data, so a port number proves nothing:
//!
//! - An outgoing packet counts if it leaves an address of this PC from a port
//!   that only the game holds.
//! - An incoming packet counts if such a packet went to its sender before.
//!
//! This does not stop someone on the local network who also forges the
//! addresses in their packets.
use super::TimedDatagram;
use super::ports::{GamePorts, Owner};
use crate::frame::{self, Direction, FrameKind};
use std::collections::{HashSet, VecDeque};
use std::io;
use std::net::IpAddr;
use std::ptr::null_mut;
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::NO_ERROR,
    NetworkManagement::IpHelper::{
        FreeMibTable, GetUnicastIpAddressTable, MIB_UNICASTIPADDRESS_ROW,
        MIB_UNICASTIPADDRESS_TABLE,
    },
    Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC},
};

/// A reply can be seen before the packet it answers: raw sockets and Npcap
/// deliver at once, while PktMon on Windows 10 delivers about once a second.
const HOLD: Duration = Duration::from_secs(2);
const MAX_HELD: usize = 512;
/// The game writes to its server all the time, so one dropped here returns.
const MAX_SERVERS: usize = 64;
/// How often an unfamiliar sender makes us ask Windows for our addresses.
const REFRESH: Duration = Duration::from_secs(1);
/// Other programs named in the log.
const MAX_NAMED: usize = 5;

/// A packet from or to the game server's port, not yet known to be the game's.
#[derive(Debug)]
pub(super) struct Packet {
    pub from: IpAddr,
    pub to: IpAddr,
    pub local_port: u16,
    pub datagram: TimedDatagram,
    /// Shows whom the game writes to, but another copy of it gets decoded.
    pub evidence_only: bool,
}

impl Packet {
    /// None for other traffic and for packets without an IP header, whose
    /// sender is unknown. A network adapter always reports one.
    pub(super) fn parse(kind: FrameKind, bytes: &[u8]) -> Option<Self> {
        let datagram = frame::from_captured(kind, bytes)?;
        let (from, to) = frame::captured_addresses(kind, bytes)?;
        Some(Self {
            from,
            to,
            local_port: datagram.local_port,
            datagram: TimedDatagram {
                direction: datagram.direction,
                timestamp: chrono::Utc::now().timestamp(),
                payload: datagram.payload,
            },
            evidence_only: false,
        })
    }
}

type FindOwner = Box<dyn FnMut(IpAddr, u16) -> io::Result<Owner>>;
type ListAddresses = Box<dyn FnMut() -> io::Result<HashSet<IpAddr>>>;
/// The game's port and the server it wrote to.
type Server = (u16, IpAddr);

pub(super) struct GameFilter {
    owner: FindOwner,
    addresses: ListAddresses,
    local: HashSet<IpAddr>,
    listed: Option<Instant>,
    servers: VecDeque<Server>,
    held: VecDeque<(Instant, Server, TimedDatagram)>,
    named: HashSet<String>,
    lookup_failed: bool,
}

impl GameFilter {
    pub(super) fn new(program: &str) -> Self {
        let mut ports = GamePorts::new(program);
        Self::with(
            Box::new(move |local, port| ports.owner(local, port)),
            Box::new(local_addresses),
        )
    }

    fn with(owner: FindOwner, addresses: ListAddresses) -> Self {
        Self {
            owner,
            addresses,
            local: HashSet::new(),
            listed: None,
            servers: VecDeque::new(),
            held: VecDeque::new(),
            named: HashSet::new(),
            lookup_failed: false,
        }
    }

    /// The datagrams that may be decoded now, in order.
    pub(super) fn admit(&mut self, packet: Packet, now: Instant) -> Vec<TimedDatagram> {
        while let Some((at, ..)) = self.held.front()
            && now.duration_since(*at) >= HOLD
        {
            self.held.pop_front();
        }
        if packet.datagram.direction == Direction::Incoming {
            let server = (packet.local_port, packet.from);
            if self.servers.contains(&server) {
                return vec![packet.datagram];
            }
            if self.held.len() == MAX_HELD {
                self.held.pop_front();
            }
            self.held.push_back((now, server, packet.datagram));
            return Vec::new();
        }
        let server = (packet.local_port, packet.to);
        if !self.is_local(packet.from, now) || !self.is_the_games(packet.from, server) {
            return Vec::new();
        }
        // Keep the servers in use at the back.
        self.servers.retain(|known| *known != server);
        if self.servers.len() == MAX_SERVERS {
            self.servers.pop_front();
        }
        self.servers.push_back(server);

        let mut admitted = Vec::new();
        if !packet.evidence_only {
            admitted.push(packet.datagram);
        }
        for held in std::mem::take(&mut self.held) {
            if held.1 == server {
                admitted.push(held.2);
            } else {
                self.held.push_back(held);
            }
        }
        admitted
    }

    fn is_the_games(&mut self, local: IpAddr, server: Server) -> bool {
        let (port, address) = server;
        match (self.owner)(local, port) {
            Ok(Owner::Game) => true,
            // The game has closed the port since. Its last packets still count.
            Ok(Owner::Nobody) => self.servers.contains(&server),
            Ok(Owner::Other(program)) => {
                self.servers.retain(|&(known, server)| {
                    known != port || server.is_ipv4() != address.is_ipv4()
                });
                if self.named.len() < MAX_NAMED && self.named.insert(program.clone()) {
                    let program = if program.is_empty() {
                        "an unnamed program"
                    } else {
                        &program
                    };
                    tracing::info!(
                        "ignoring traffic of {program} to UDP port {}; only the game's is read",
                        frame::GAME_PORT
                    );
                }
                false
            }
            Err(error) => {
                if !self.lookup_failed {
                    self.lookup_failed = true;
                    tracing::warn!(
                        "cannot tell which program the game traffic belongs to: {error}"
                    );
                }
                false
            }
        }
    }

    fn is_local(&mut self, address: IpAddr, now: Instant) -> bool {
        if !self.local.contains(&address)
            && self
                .listed
                .is_none_or(|at| now.duration_since(at) >= REFRESH)
        {
            // Without an answer, the addresses known so far still hold.
            match (self.addresses)() {
                Ok(addresses) => self.local = addresses,
                Err(error) => tracing::debug!("cannot list this PC's addresses: {error}"),
            }
            self.listed = Some(now);
        }
        self.local.contains(&address)
    }
}

/// Every IPv4 and IPv6 address assigned to this PC.
pub(super) fn local_addresses() -> io::Result<HashSet<IpAddr>> {
    let mut table: *mut MIB_UNICASTIPADDRESS_TABLE = null_mut();
    // SAFETY: table is writable and receives a buffer that is freed below.
    let status = unsafe { GetUnicastIpAddressTable(AF_UNSPEC, &mut table) };
    if status != NO_ERROR {
        return Err(io::Error::from_raw_os_error(status.cast_signed()));
    }
    // SAFETY: on success the table holds NumEntries consecutive rows, each
    // with the address its family names. It is freed exactly once, after use.
    unsafe {
        let count = (*table).NumEntries as usize;
        let rows: &[MIB_UNICASTIPADDRESS_ROW] =
            std::slice::from_raw_parts((&raw const (*table).Table).cast(), count);
        let addresses = rows
            .iter()
            .filter_map(|row| match row.Address.si_family {
                AF_INET => Some(IpAddr::from(
                    row.Address.Ipv4.sin_addr.S_un.S_addr.to_ne_bytes(),
                )),
                AF_INET6 => Some(IpAddr::from(row.Address.Ipv6.sin6_addr.u.Byte)),
                _ => None,
            })
            .collect();
        FreeMibTable(table.cast());
        Ok(addresses)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::GAME_PORT;
    use crate::kcp::ConnectionId;
    use crate::pipeline::{CaptureSessionConfig, Pipeline};
    use crate::testutil::LiveSessionBuilder;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::net::UdpSocket;
    use std::rc::Rc;

    const PC: [u8; 4] = [192, 168, 1, 2];
    const SERVER: [u8; 4] = [203, 0, 113, 5];
    const NEXT_SERVER: [u8; 4] = [203, 0, 113, 6];
    const WEB_SERVER: [u8; 4] = [198, 51, 100, 9];
    const NEIGHBOR: [u8; 4] = [192, 168, 1, 66];
    const GAME: u16 = 50_000;
    const NEXT_GAME: u16 = 50_001;
    const BROWSER: u16 = 60_000;
    const ANCHOR: i64 = 1_766_000_000;

    /// A PC whose capture feeds the decoder, with a clock the test moves.
    struct Pc {
        filter: GameFilter,
        ports: Rc<RefCell<HashMap<u16, Owner>>>,
        pipeline: Pipeline,
        now: Instant,
    }

    impl Pc {
        fn new() -> Self {
            let ports = Rc::new(RefCell::new(HashMap::from([
                (GAME, Owner::Game),
                (NEXT_GAME, Owner::Game),
                (BROWSER, Owner::Other("browser.exe".into())),
            ])));
            let table = Rc::clone(&ports);
            Self {
                filter: GameFilter::with(
                    Box::new(move |_, port| {
                        Ok(table.borrow().get(&port).cloned().unwrap_or(Owner::Nobody))
                    }),
                    Box::new(|| Ok([PC.into()].into())),
                ),
                ports,
                pipeline: Pipeline::new(CaptureSessionConfig::default(), true),
                now: Instant::now(),
            }
        }

        /// How many datagrams reached the decoder.
        fn see(&mut self, mut packet: Packet, evidence_only: bool) -> usize {
            packet.evidence_only = evidence_only;
            let admitted = self.filter.admit(packet, self.now);
            for datagram in &admitted {
                self.pipeline
                    .feed_datagram(datagram.direction, &datagram.payload, ANCHOR);
            }
            admitted.len()
        }

        fn send(&mut self, port: u16, server: [u8; 4], payload: &[u8]) -> usize {
            self.see(packet((PC, port), (server, GAME_PORT), payload), false)
        }

        fn receive(&mut self, server: [u8; 4], port: u16, payload: &[u8]) -> usize {
            self.see(packet((server, GAME_PORT), (PC, port), payload), false)
        }

        fn session(&self) -> (u64, bool, usize) {
            let snapshot = self.pipeline.inventory().counts();
            (
                self.pipeline.capture_session_number(),
                self.pipeline.complete(),
                snapshot.discs,
            )
        }
    }

    fn packet(from: ([u8; 4], u16), to: ([u8; 4], u16), payload: &[u8]) -> Packet {
        let length = |header: usize| u16::try_from(payload.len() + header).unwrap();
        let mut bytes = vec![0x45, 0];
        bytes.extend(length(28).to_be_bytes());
        bytes.extend([0, 0, 0, 0, 64, 17, 0, 0]);
        bytes.extend(from.0);
        bytes.extend(to.0);
        for word in [from.1, to.1, length(8), 0] {
            bytes.extend(word.to_be_bytes());
        }
        bytes.extend(payload);
        Packet::parse(FrameKind::Ip, &bytes).unwrap()
    }

    fn login(conversation: u32) -> LiveSessionBuilder {
        let conn = ConnectionId {
            conversation,
            token: 1,
        };
        LiveSessionBuilder::new(conn, "Europe", conversation.into(), ANCHOR)
    }

    fn play(pc: &mut Pc, server: [u8; 4], port: u16, game: &mut LiveSessionBuilder) {
        pc.send(port, server, b"hello");
        for payload in game.complete_packets(Some(42), 1, 2) {
            assert_eq!(pc.receive(server, port, &payload), 1);
        }
    }

    #[test]
    fn a_login_forged_through_another_program_is_ignored() {
        let mut pc = Pc::new();
        // The page makes the browser write first, so its server is no stranger.
        assert_eq!(pc.send(BROWSER, WEB_SERVER, b"hello"), 0);
        for payload in login(9).complete_packets(Some(42), 7, 8) {
            assert_eq!(pc.receive(WEB_SERVER, BROWSER, &payload), 0);
        }
        assert_eq!(pc.session(), (0, false, 0));
        play(&mut pc, SERVER, GAME, &mut login(1));
        assert_eq!(pc.session(), (1, true, 1));
    }

    #[test]
    fn a_login_forged_by_a_server_the_game_never_wrote_to_is_ignored() {
        let mut pc = Pc::new();
        let mut game = login(1);
        play(&mut pc, SERVER, GAME, &mut game);
        for payload in login(9).complete_packets(Some(42), 7, 8) {
            // Sent to the game's own port, or dressed up as the game's packet
            // so that the sender would vouch for itself.
            assert_eq!(pc.receive(NEIGHBOR, GAME, &payload), 0);
            let fake = packet((NEIGHBOR, GAME), (NEIGHBOR, GAME_PORT), &payload);
            assert_eq!(pc.see(fake, false), 0);
        }
        pc.send(GAME, SERVER, b"more");
        assert_eq!(pc.session(), (1, true, 1));
        // The real connection still counts.
        let update = game.player_sync(&[(3, 31041, 0)], &[], &[]);
        assert_eq!(pc.receive(SERVER, GAME, &update), 1);
        assert_eq!(pc.session(), (1, true, 2));
    }

    #[test]
    fn reconnects_and_server_changes_still_work() {
        let mut pc = Pc::new();
        for (conversation, server, port) in [
            (1, SERVER, GAME),
            (2, SERVER, GAME),
            (3, NEXT_SERVER, GAME),
            (4, NEXT_SERVER, NEXT_GAME),
            (5, SERVER, NEXT_GAME),
        ] {
            play(&mut pc, server, port, &mut login(conversation));
            assert_eq!(pc.session(), (conversation.into(), true, 1));
        }
    }

    #[test]
    fn a_reply_seen_first_waits_for_the_packet_it_answers() {
        let mut pc = Pc::new();
        let packets = login(1).complete_packets(Some(42), 1, 2);
        for payload in &packets {
            assert_eq!(pc.receive(SERVER, GAME, payload), 0);
        }
        // PktMon on Windows 10 delivers up to a second later than Npcap.
        pc.now += Duration::from_millis(1200);
        assert_eq!(pc.send(GAME, SERVER, b"hello"), 1 + packets.len());
        assert_eq!(pc.session(), (1, true, 1));
        // But a reply is not kept for long.
        pc.receive(NEXT_SERVER, GAME, b"old");
        pc.now += HOLD;
        assert_eq!(pc.send(GAME, NEXT_SERVER, b"hello"), 1);
    }

    #[test]
    fn a_port_found_late_costs_no_reply() {
        let mut pc = Pc::new();
        pc.ports.borrow_mut().remove(&GAME);
        assert_eq!(pc.send(GAME, SERVER, b"hello"), 0);
        let [first, rest @ ..] = login(1).complete_packets(Some(42), 1, 2);
        assert_eq!(pc.receive(SERVER, GAME, &first), 0);
        pc.ports.borrow_mut().insert(GAME, Owner::Game);
        assert_eq!(pc.send(GAME, SERVER, b"ack"), 2);
        for payload in rest {
            pc.receive(SERVER, GAME, &payload);
        }
        assert_eq!(pc.session(), (1, true, 1));
    }

    #[test]
    fn npcap_copies_of_outgoing_packets_are_evidence_and_not_decoded() {
        let mut pc = Pc::new();
        assert_eq!(pc.receive(SERVER, GAME, b"reply"), 0);
        let hello = packet((PC, GAME), (SERVER, GAME_PORT), b"hello");
        assert_eq!(pc.see(hello, true), 1);
        assert_eq!(pc.pipeline.stats.datagrams, 1);
        let browser = packet((PC, BROWSER), (WEB_SERVER, GAME_PORT), b"hello");
        assert_eq!(pc.see(browser, true), 0);
        assert_eq!(pc.receive(WEB_SERVER, BROWSER, b"reply"), 0);
    }

    #[test]
    fn a_port_the_game_closed_counts_until_another_program_opens_it() {
        let mut pc = Pc::new();
        pc.send(GAME, SERVER, b"hello");
        pc.ports.borrow_mut().remove(&GAME);
        assert_eq!(pc.send(GAME, SERVER, b"last"), 1);
        assert_eq!(pc.receive(SERVER, GAME, b"last"), 1);
        // Nothing new starts on it though.
        assert_eq!(pc.send(GAME, WEB_SERVER, b"hello"), 0);
        let browser = Owner::Other("browser.exe".into());
        pc.ports.borrow_mut().insert(GAME, browser);
        assert_eq!(pc.send(GAME, WEB_SERVER, b"hello"), 0);
        assert_eq!(pc.receive(SERVER, GAME, b"late"), 0);
    }

    #[test]
    fn floods_stay_bounded_and_leave_the_game_connected() {
        let mut pc = Pc::new();
        play(&mut pc, SERVER, GAME, &mut login(1));
        for id in 0..10_000_u16 {
            let forged = login(1000 + u32::from(id)).login(Some(42), Some(0));
            assert_eq!(pc.receive(NEIGHBOR, id, &forged), 0);
        }
        assert_eq!(pc.filter.held.len(), MAX_HELD);
        for id in 0..=200 {
            pc.send(GAME, [203, 0, 114, id], b"hello");
            pc.send(GAME, SERVER, b"hello");
        }
        assert_eq!(pc.filter.servers.len(), MAX_SERVERS);
        assert_eq!(pc.receive(SERVER, GAME, b"still here"), 1);
        assert_eq!(pc.session(), (1, true, 1));
    }

    #[test]
    fn nothing_passes_when_windows_does_not_name_the_owner() {
        let mut pc = Pc::new();
        pc.filter.owner = Box::new(|_, _| Err(io::ErrorKind::PermissionDenied.into()));
        assert_eq!(pc.send(GAME, SERVER, b"hello"), 0);
        assert_eq!(pc.receive(SERVER, GAME, b"reply"), 0);
    }

    #[test]
    fn windows_lists_the_addresses_of_this_pc() {
        let addresses = local_addresses().unwrap();
        assert!(addresses.contains(&"127.0.0.1".parse().unwrap()));
        // Whichever address this PC would use to reach another one. Sends
        // nothing.
        let socket = UdpSocket::bind("0.0.0.0:0").unwrap();
        if socket.connect(("203.0.113.5", 9)).is_ok() {
            assert!(addresses.contains(&socket.local_addr().unwrap().ip()));
        }
    }
}
