//! Lets only the game's own traffic through. A capture sees the whole PC, and
//! a login can be made up from public data, so a port number proves nothing:
//!
//! - Every packet must leave or reach an address of this PC, at a port that
//!   only the game holds.
//! - An incoming packet must also come from a server that the game wrote to
//!   from that port.
//!
//! The game may have opened its port, or this PC got its address, after
//! Windows last listed them. The first packets of a login cannot be recovered
//! later, so a packet is only refused by a list that is newer than itself.
//! Until then it waits, and so does everything after it on the same port.
//!
//! This does not stop someone on the local network who also forges the
//! addresses in their packets.
use crate::ports::{Owner, Ports};
use crate::processes::processes;
use crate::servers::{Server, Servers};
use crate::source::Seen;
use crate::{GAME_EXE, Packet, Session};
use fetcher_core::frame::{self, Direction};
use std::collections::{HashMap, HashSet, VecDeque};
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

/// How long a list stands. After that, every packet waits for a newer one.
const REFRESH: Duration = Duration::from_secs(1);
/// Time between two lists. One takes a few milliseconds.
const GAP: Duration = Duration::from_millis(50);
/// How long packets wait at most, such as while Windows gives no answer.
const PATIENCE: Duration = Duration::from_secs(2);
/// What may wait. The last quarter is for packets that are the game's by the
/// current list, and the one before it for ports with only a [`FEW`] waiting,
/// so that busy ones cannot crowd out a login.
const MAX_WAITING: usize = 32 * 1024 * 1024;
const MAX_WAITING_UNKNOWN: usize = MAX_WAITING / 4 * 3;
const MAX_WAITING_BUSY: usize = MAX_WAITING / 2;
const FEW: usize = 8;
/// What a waiting packet takes up besides its bytes, rounded up.
const OVERHEAD: usize = 256;
/// Other programs named in the log.
const MAX_NAMED: usize = 5;

/// A packet from or to the game server's port, with what decides on it.
struct Parsed {
    from: IpAddr,
    to: IpAddr,
    direction: Direction,
    local_port: u16,
    seen: Seen,
}

impl Parsed {
    /// None for other traffic and for packets without an IP header, whose
    /// sender is unknown. A network adapter always reports one.
    fn new(seen: Seen) -> Option<Self> {
        let Packet { kind, bytes, .. } = &seen.packet;
        let datagram = frame::from_captured(*kind, bytes)?;
        let (from, to) = frame::captured_addresses(*kind, bytes)?;
        Some(Self {
            from,
            to,
            direction: datagram.direction,
            local_port: datagram.local_port,
            seen,
        })
    }

    /// The address on this PC's side, if the packet is this PC's at all.
    fn own(&self) -> IpAddr {
        match self.direction {
            Direction::Outgoing => self.from,
            Direction::Incoming => self.to,
        }
    }

    fn server(&self) -> Server {
        let server = match self.direction {
            Direction::Outgoing => self.to,
            Direction::Incoming => self.from,
        };
        (self.local_port, server)
    }

    fn size(&self) -> usize {
        self.seen.packet.bytes.len() + OVERHEAD
    }
}

/// What belongs to this PC and the game right now.
#[derive(Default)]
struct Player {
    ports: Ports,
    /// This PC's own addresses.
    addresses: HashSet<IpAddr>,
}

type List = Box<dyn FnMut() -> io::Result<Player>>;

/// Decides which packets are the game's.
pub struct GameFilter {
    list: List,
    /// Packets can arrive a second or two after they were sent, so the last ones of a
    /// port count even if the game has closed it since.
    late: bool,
    player: Player,
    /// When Windows last answered, and when it was last asked.
    listed: Option<Instant>,
    asked: Option<Instant>,
    /// With when each arrived.
    waiting: VecDeque<(Instant, Parsed)>,
    waiting_bytes: usize,
    waiting_ports: HashMap<u16, usize>,
    /// Those that the game wrote to in packets that wait.
    waiting_servers: HashSet<Server>,
    /// The game's packets that found no room, in total.
    lost: u64,
    servers: Servers,
    named: HashSet<String>,
    lookup_failed: bool,
}

impl GameFilter {
    /// `late` if the capture can deliver packets a second or two after they were sent.
    pub(crate) fn new(session: Session, late: bool) -> io::Result<Self> {
        let session = resolve(session)?;
        Ok(Self::with(
            late,
            Box::new(move || {
                Ok(Player {
                    ports: Ports::list(GAME_EXE, session)?,
                    addresses: local_addresses()?,
                })
            }),
        ))
    }

    /// For a PC with these addresses, on which the game holds these ports.
    #[cfg(any(test, feature = "testutil"))]
    pub fn with_ports(
        ports: impl IntoIterator<Item = u16>,
        addresses: impl IntoIterator<Item = IpAddr>,
    ) -> Self {
        let ports: Vec<_> = ports.into_iter().map(|port| (port, Owner::Game)).collect();
        let addresses: HashSet<_> = addresses.into_iter().collect();
        Self::with(
            false,
            Box::new(move || {
                Ok(Player {
                    ports: Ports::of(ports.clone()),
                    addresses: addresses.clone(),
                })
            }),
        )
    }

    fn with(late: bool, list: List) -> Self {
        Self {
            list,
            late,
            player: Player::default(),
            listed: None,
            asked: None,
            waiting: VecDeque::new(),
            waiting_bytes: 0,
            waiting_ports: HashMap::new(),
            waiting_servers: HashSet::new(),
            lost: 0,
            servers: Servers::default(),
            named: HashSet::new(),
            lookup_failed: false,
        }
    }

    /// Takes a packet of PktMon and returns those that may be decoded now.
    /// Packets of the same port stay in order.
    pub fn admit(&mut self, packet: Packet, now: Instant) -> Vec<Packet> {
        let supplement = false;
        self.judge(Seen { packet, supplement }, now)
    }

    pub(crate) fn judge(&mut self, seen: Seen, now: Instant) -> Vec<Packet> {
        let Some(packet) = Parsed::new(seen) else {
            return self.settled(now);
        };
        let mut admitted = Vec::new();
        let vouched = since(self.listed, now) < REFRESH && self.is_the_games(&packet, now);
        // Where a closed port still counts, an old list must not make another
        // program's server known: the next one may name nobody any more.
        let known = self.servers.knows(packet.server(), now);
        let certain = vouched && (known || !self.late || packet.direction == Direction::Incoming);
        if certain && !self.waiting_ports.contains_key(&packet.local_port) {
            self.pass(packet, now, &mut admitted);
        } else {
            // Anyone can send to the game's port, so a stranger's packets
            // neither get the room kept for the game nor count as lost.
            let server = packet.server();
            if vouched && packet.direction == Direction::Outgoing {
                self.waiting_servers.insert(server);
            }
            let sure = vouched && (known || self.waiting_servers.contains(&server));
            self.wait(packet, sure, now);
        }
        admitted.extend(self.settled(now));
        admitted
    }

    /// Whether packets wait for [`Self::settled`].
    pub(crate) fn is_waiting(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// Decides on what waits, unless Windows was asked just before.
    pub fn settled(&mut self, now: Instant) -> Vec<Packet> {
        if self.waiting.is_empty() || since(self.asked, now) < GAP {
            return Vec::new();
        }
        self.asked = Some(now);
        let asking = Instant::now();
        let list = (self.list)();
        self.give_up(now + asking.elapsed());
        match list {
            Ok(player) => self.player = player,
            Err(error) => {
                if !self.lookup_failed {
                    self.lookup_failed = true;
                    tracing::warn!("cannot tell which traffic belongs to the game: {error}");
                }
                return Vec::new();
            }
        }
        self.listed = Some(now);
        let ports = &self.player.ports;
        self.servers
            .retain(|(port, server)| match ports.owner(server, port) {
                Owner::Game => true,
                Owner::Nobody => self.late,
                Owner::Other(_) => false,
            });
        self.waiting_bytes = 0;
        self.waiting_ports.clear();
        self.waiting_servers.clear();
        let mut admitted = Vec::new();
        for (at, packet) in std::mem::take(&mut self.waiting) {
            if self.is_the_games(&packet, at) {
                self.pass(packet, at, &mut admitted);
            } else {
                self.name_sender(&packet);
            }
        }
        admitted
    }

    /// How many of the game's packets found no room so far.
    pub(crate) fn lost(&self) -> u64 {
        self.lost
    }

    /// What the current list says. `at` is when the packet arrived.
    fn is_the_games(&self, packet: &Parsed, at: Instant) -> bool {
        let own = packet.own();
        self.player.addresses.contains(&own)
            && match self.player.ports.owner(own, packet.local_port) {
                Owner::Game => true,
                Owner::Nobody => self.late && self.servers.knows(packet.server(), at),
                Owner::Other(_) => false,
            }
    }

    /// `at` is when the packet arrived, even if it waited since.
    fn pass(&mut self, packet: Parsed, at: Instant, admitted: &mut Vec<Packet>) {
        let server = packet.server();
        if packet.direction == Direction::Incoming {
            admitted.extend(self.servers.reply(server, packet.seen.packet, at));
            return;
        }
        if !packet.seen.supplement {
            admitted.push(packet.seen.packet);
        }
        // On a port that the game has closed, nothing shows who sent this.
        let owner = self.player.ports.owner(packet.from, packet.local_port);
        if matches!(owner, Owner::Game) {
            admitted.extend(self.servers.written(server, at));
        }
    }

    fn wait(&mut self, packet: Parsed, sure: bool, now: Instant) {
        let port = packet.local_port;
        let count = self.waiting_ports.get(&port).copied().unwrap_or(0);
        let limit = if sure {
            MAX_WAITING
        } else if count < FEW {
            MAX_WAITING_UNKNOWN
        } else {
            MAX_WAITING_BUSY
        };
        if self.waiting_bytes + packet.size() <= limit {
            self.waiting_ports.insert(port, count + 1);
            self.waiting_bytes += packet.size();
            self.waiting.push_back((now, packet));
        } else if sure {
            self.lost += 1;
        }
    }

    /// Drops what has waited too long. Its port may have changed hands since.
    fn give_up(&mut self, now: Instant) {
        while let Some((_, packet)) = self
            .waiting
            .pop_front_if(|(at, _)| since(Some(*at), now) >= PATIENCE)
        {
            self.waiting_bytes -= packet.size();
            if let Some(count) = self.waiting_ports.get_mut(&packet.local_port) {
                *count -= 1;
                if *count == 0 {
                    self.waiting_ports.remove(&packet.local_port);
                }
            }
        }
    }

    /// Logs which other program on this PC a refused packet came from.
    fn name_sender(&mut self, packet: &Parsed) {
        if self.named.len() == MAX_NAMED
            || packet.direction == Direction::Incoming
            || !self.player.addresses.contains(&packet.from)
        {
            return;
        }
        let owner = self.player.ports.owner(packet.from, packet.local_port);
        if let Owner::Other(program) = owner
            && !self.named.contains(program)
        {
            self.named.insert(program.clone());
            let program = if program.is_empty() {
                "an unnamed program"
            } else {
                program
            };
            tracing::info!(
                "ignoring traffic of {program} to UDP port {}; only the game's is read",
                frame::GAME_PORT
            );
        }
    }
}

/// The Windows session in which the game counts, or None for any. An
/// administrator prompt keeps the session, also if another account approves it.
fn resolve(session: Session) -> io::Result<Option<u32>> {
    let (id, any) = match session {
        Session::Own => (std::process::id(), true),
        Session::Of(process) => (process, false),
    };
    let process = processes()?.into_iter().find(|process| process.id == id);
    match process.ok_or(io::ErrorKind::NotFound)?.session {
        0 if any => Ok(None),
        0 => Err(io::ErrorKind::PermissionDenied.into()),
        session => Ok(Some(session)),
    }
}

fn since(at: Option<Instant>, now: Instant) -> Duration {
    at.map_or(Duration::MAX, |at| now.saturating_duration_since(at))
}

/// Every IPv4 and IPv6 address assigned to this PC.
pub(crate) fn local_addresses() -> io::Result<HashSet<IpAddr>> {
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

/// Made-up packets between a PC and others.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use fetcher_core::frame::{FrameKind, GAME_PORT};

    pub(crate) const PC: [u8; 4] = [192, 168, 1, 2];
    pub(crate) const SERVER: [u8; 4] = [203, 0, 113, 5];
    pub(crate) const NEIGHBOR: [u8; 4] = [192, 168, 1, 66];
    pub(crate) const GAME: u16 = 50_000;

    pub(crate) fn packet(from: ([u8; 4], u16), to: ([u8; 4], u16), payload: &[u8]) -> Seen {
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
        Seen {
            packet: Packet {
                kind: FrameKind::Ip,
                bytes,
                timestamp: 0,
            },
            supplement: false,
        }
    }

    pub(crate) fn sent(port: u16, payload: &[u8]) -> Seen {
        packet((PC, port), (SERVER, GAME_PORT), payload)
    }

    pub(crate) fn reply(from: [u8; 4], port: u16, payload: &[u8]) -> Seen {
        packet((from, GAME_PORT), (PC, port), payload)
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;
    use crate::servers::{MAX_HELD, MAX_SERVERS};
    use fetcher_core::frame::{FrameKind, GAME_PORT};
    use fetcher_core::kcp::ConnectionId;
    use fetcher_core::pipeline::{CaptureSessionConfig, Pipeline};
    use fetcher_core::testutil::LiveSessionBuilder;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::net::UdpSocket;
    use std::rc::Rc;

    const NEXT_SERVER: [u8; 4] = [203, 0, 113, 6];
    const WEB_SERVER: [u8; 4] = [198, 51, 100, 9];
    const NEXT_GAME: u16 = 50_001;
    const BROWSER: u16 = 60_000;
    const ANCHOR: i64 = 1_766_000_000;

    /// What Windows would list. The test changes it.
    #[derive(Clone)]
    struct Windows(Rc<RefCell<Listed>>);

    struct Listed {
        ports: HashMap<u16, Owner>,
        addresses: Vec<[u8; 4]>,
        fails: bool,
        asked: usize,
    }

    impl Windows {
        fn new(games: &[u16]) -> Self {
            Self(Rc::new(RefCell::new(Listed {
                ports: games.iter().map(|port| (*port, Owner::Game)).collect(),
                addresses: vec![PC],
                fails: false,
                asked: 0,
            })))
        }

        fn open(&self, port: u16, owner: Owner) {
            self.0.borrow_mut().ports.insert(port, owner);
        }

        fn close(&self, port: u16) {
            self.0.borrow_mut().ports.remove(&port);
        }

        fn fail(&self, fails: bool) {
            self.0.borrow_mut().fails = fails;
        }

        fn filter(&self, late: bool) -> GameFilter {
            let windows = self.clone();
            let list = move || {
                let mut listed = windows.0.borrow_mut();
                listed.asked += 1;
                if listed.fails {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                Ok(Player {
                    ports: Ports::of(listed.ports.clone()),
                    addresses: listed.addresses.iter().map(|&it| it.into()).collect(),
                })
            };
            GameFilter::with(late, Box::new(list))
        }
    }

    fn browser() -> Owner {
        Owner::Other("browser.exe".into())
    }

    /// A PC whose capture feeds the decoder, with a clock the test moves.
    struct Pc {
        filter: GameFilter,
        windows: Windows,
        pipeline: Pipeline,
        now: Instant,
    }

    impl Pc {
        fn new() -> Self {
            let windows = Windows::new(&[GAME, NEXT_GAME]);
            windows.open(BROWSER, browser());
            Self {
                filter: windows.filter(true),
                windows,
                pipeline: Pipeline::new(CaptureSessionConfig::default(), true),
                now: Instant::now(),
            }
        }

        /// How many packets reached the decoder.
        fn see(&mut self, mut seen: Seen, supplement: bool) -> usize {
            seen.supplement = supplement;
            let admitted = self.filter.judge(seen, self.now);
            // So that Windows can be asked about the next one.
            self.now += GAP;
            for packet in &admitted {
                let datagram = frame::from_captured(packet.kind, &packet.bytes).unwrap();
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
        // PktMon on Windows 10 delivers that much later than raw sockets.
        pc.now += Duration::from_millis(2500);
        assert_eq!(pc.send(GAME, SERVER, b"hello"), 1 + packets.len());
        assert_eq!(pc.session(), (1, true, 1));
        // But a reply is not kept for long.
        pc.receive(NEXT_SERVER, GAME, b"old");
        pc.now += Duration::from_secs(5);
        assert_eq!(pc.send(GAME, NEXT_SERVER, b"hello"), 1);
    }

    #[test]
    fn other_copies_of_what_the_game_sends_are_evidence_and_not_decoded() {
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
        pc.now += REFRESH;
        pc.windows.close(GAME);
        assert_eq!(pc.send(GAME, SERVER, b"last"), 1);
        assert_eq!(pc.receive(SERVER, GAME, b"last"), 1);
        // Nothing new starts on it though.
        assert_eq!(pc.send(GAME, WEB_SERVER, b"hello"), 0);
        pc.windows.open(GAME, browser());
        assert_eq!(pc.send(GAME, WEB_SERVER, b"hello"), 0);
        assert_eq!(pc.receive(SERVER, GAME, b"late"), 0);
    }

    #[test]
    fn floods_stay_bounded_and_leave_the_game_connected() {
        let mut pc = Pc::new();
        play(&mut pc, SERVER, GAME, &mut login(1));
        for id in 0..10_000_u16 {
            // All at once, so that none of them expires.
            for port in [id, GAME] {
                let forged = reply(NEIGHBOR, port, b"forged");
                assert!(pc.filter.judge(forged, pc.now).is_empty());
            }
        }
        assert_eq!(pc.filter.servers.counts().1, MAX_HELD);
        for id in 0..=200 {
            pc.send(GAME, [203, 0, 114, id], b"hello");
            pc.send(GAME, SERVER, b"hello");
        }
        assert_eq!(pc.filter.servers.counts().0, MAX_SERVERS);
        assert_eq!(pc.receive(SERVER, GAME, b"still here"), 1);
        assert_eq!(pc.session(), (1, true, 1));
    }

    #[test]
    fn nothing_passes_when_windows_does_not_name_the_owner() {
        let mut pc = Pc::new();
        pc.windows.fail(true);
        assert_eq!(pc.send(GAME, SERVER, b"hello"), 0);
        assert_eq!(pc.receive(SERVER, GAME, b"reply"), 0);
    }

    /// A filter with a clock in milliseconds, for payloads in and out.
    struct Clock {
        filter: GameFilter,
        start: Instant,
    }

    impl Clock {
        fn new(windows: &Windows) -> Self {
            Self {
                filter: windows.filter(false),
                start: Instant::now(),
            }
        }

        fn admit(&mut self, packet: Seen, at: u64) -> Vec<Vec<u8>> {
            payloads(
                self.filter
                    .judge(packet, self.start + Duration::from_millis(at)),
            )
        }

        fn settled(&mut self, at: u64) -> Vec<Vec<u8>> {
            payloads(self.filter.settled(self.start + Duration::from_millis(at)))
        }
    }

    fn payloads(packets: Vec<Packet>) -> Vec<Vec<u8>> {
        let payload = |packet: Packet| packet.bytes[28..].to_vec();
        packets.into_iter().map(payload).collect()
    }

    #[test]
    fn replies_to_another_machine_are_dropped() {
        let mut clock = Clock::new(&Windows::new(&[GAME]));
        assert_eq!(clock.admit(sent(GAME, b"hello"), 0), [b"hello"]);
        // Such as one that shares this PC's connection.
        let other = packet((SERVER, GAME_PORT), (NEIGHBOR, GAME), b"other");
        assert!(clock.admit(other, 60).is_empty());
        assert!(clock.settled(120).is_empty());
    }

    /// Everything that other traffic can do right before the game opens a
    /// port or this PC gets an address, at any moment of several seconds.
    #[test]
    fn no_packet_of_a_login_is_lost_while_others_use_the_port() {
        const VPN: [u8; 4] = [10, 5, 0, 2];
        for opened in (0..8000_u64).step_by(373) {
            let windows = Windows::new(&[]);
            // The game takes over the port of another program.
            windows.open(GAME, browser());
            let mut clock = Clock::new(&windows);
            let mut passed = Vec::new();
            for at in opened.saturating_sub(200)..opened + 200 {
                for port in 0..70 {
                    for other in [
                        sent(port, b"other"),
                        reply(SERVER, 1000 + port, b"web"),
                        reply(NEIGHBOR, GAME, b"forged"),
                        packet((SERVER, GAME_PORT), (NEIGHBOR, GAME), b"other"),
                    ] {
                        passed.extend(clock.admit(other, at));
                    }
                }
                if at == opened {
                    windows.open(GAME, Owner::Game);
                    windows.0.borrow_mut().addresses = vec![VPN];
                }
                let login = match at.checked_sub(opened) {
                    Some(0) => packet((VPN, GAME), (SERVER, GAME_PORT), &[0]),
                    Some(number @ 1..100) => {
                        let number = u8::try_from(number).unwrap();
                        packet((SERVER, GAME_PORT), (VPN, GAME), &[number])
                    }
                    _ => continue,
                };
                passed.extend(clock.admit(login, at));
            }
            passed.extend(clock.settled(opened + 300));
            let login: Vec<_> = (0..100_u8).map(|number| vec![number]).collect();
            assert!(passed == login, "{opened}: {} passed", passed.len());
        }
    }

    #[test]
    fn a_flood_costs_few_lists_and_little_memory() {
        let windows = Windows::new(&[]);
        let mut clock = Clock::new(&windows);
        let mut most = 0;
        for number in 0..400_000_u32 {
            // A million large packets per second, half from one port.
            let port = if number % 2 == 0 {
                BROWSER
            } else {
                u16::try_from(number % 50_000).unwrap()
            };
            let other = sent(port, &[7; 1200]);
            assert!(clock.admit(other, (number / 1000).into()).is_empty());
            most = most.max(clock.filter.waiting_bytes);
        }
        let asked = windows.0.borrow().asked;
        assert!(asked <= 9, "{asked}");
        assert!((MAX_WAITING_BUSY..=MAX_WAITING).contains(&most), "{most}");
    }

    #[test]
    fn busy_ports_leave_room_for_the_game() {
        let windows = Windows::new(&[]);
        let mut clock = Clock::new(&windows);
        for number in 0..50_000 {
            let other = sent(number % 80, &[7; 1200]);
            assert!(clock.admit(other, 1).is_empty());
        }
        windows.open(GAME, Owner::Game);
        assert!(clock.admit(sent(GAME, b"hello"), 2).is_empty());
        assert!(clock.admit(reply(SERVER, GAME, b"early"), 3).is_empty());
        assert_eq!(clock.settled(52), [b"hello", b"early"]);
    }

    #[test]
    fn a_full_queue_keeps_room_for_what_is_vouched_for() {
        let mut clock = Clock::new(&Windows::new(&[GAME]));
        assert_eq!(clock.admit(sent(GAME, b"hello"), 0), [b"hello"]);
        for number in 0..50_000_u16 {
            // Also on the game's port, which makes the game's packets wait.
            let to = if number % 2 == 0 { GAME } else { number };
            let other = packet((SERVER, GAME_PORT), (NEIGHBOR, to), &[7; 1200]);
            assert!(clock.admit(other, 1).is_empty());
        }
        let replies: Vec<_> = (0..1000_u16)
            .map(|number| number.to_le_bytes().to_vec())
            .collect();
        for payload in &replies {
            assert!(clock.admit(reply(SERVER, GAME, payload), 2).is_empty());
        }
        assert_eq!(clock.filter.lost(), 0);
        // Only the game's own traffic can fill the rest, and that is reported.
        for _ in 0..10_000 {
            clock.admit(reply(SERVER, GAME, &[7; 1200]), 3);
        }
        assert!(clock.filter.lost() > 0);
        assert!(clock.settled(50).starts_with(&replies));
    }

    #[test]
    fn a_strangers_replies_are_not_reported_as_lost() {
        let mut clock = Clock::new(&Windows::new(&[GAME]));
        assert_eq!(clock.admit(sent(GAME, b"hello"), 0), [b"hello"]);
        // For another device, so that everything after it waits.
        let other = packet((SERVER, GAME_PORT), (NEIGHBOR, GAME), b"other");
        assert!(clock.admit(other, 1).is_empty());
        for _ in 0..50_000 {
            let forged = reply(NEIGHBOR, GAME, &[7; 1200]);
            assert!(clock.admit(forged, 2).is_empty());
        }
        assert!(clock.admit(reply(SERVER, GAME, b"real"), 3).is_empty());
        assert_eq!(clock.settled(50), [b"real"]);
        assert_eq!(clock.filter.lost(), 0);
    }

    #[test]
    fn a_new_servers_first_reply_finds_room_in_a_full_queue() {
        let mut clock = Clock::new(&Windows::new(&[GAME]));
        assert_eq!(clock.admit(sent(GAME, b"hello"), 0), [b"hello"]);
        for _ in 0..50_000 {
            let other = packet((SERVER, GAME_PORT), (NEIGHBOR, GAME), &[7; 1200]);
            assert!(clock.admit(other, 1).is_empty());
        }
        while clock.filter.waiting_bytes + OVERHEAD + 28 <= MAX_WAITING_BUSY {
            let small = packet((SERVER, GAME_PORT), (NEIGHBOR, GAME), b"");
            assert!(clock.admit(small, 1).is_empty());
        }
        let hello = packet((PC, GAME), (NEXT_SERVER, GAME_PORT), b"next");
        assert!(clock.admit(hello, 2).is_empty());
        let first = reply(NEXT_SERVER, GAME, b"first");
        assert!(clock.admit(first, 3).is_empty());
        assert_eq!(clock.settled(50), [&b"next"[..], b"first"]);
    }

    #[test]
    fn a_port_taken_over_for_a_moment_makes_no_server_known() {
        let windows = Windows::new(&[GAME]);
        let mut clock = Clock::new(&windows);
        clock.filter.late = true;
        // The first one makes Windows list the ports.
        assert!(clock.admit(sent(GAME, b"1"), 0).len() == 1);
        let other = Seen {
            supplement: true,
            ..packet((PC, GAME), (WEB_SERVER, GAME_PORT), b"other")
        };
        // Another program uses the port between two lists.
        assert!(clock.admit(other, 10).is_empty());
        windows.close(GAME);
        assert!(clock.settled(60).is_empty());
        let forged = reply(WEB_SERVER, GAME, b"forged");
        assert!(clock.admit(forged, 70).is_empty());
        assert!(
            !clock
                .filter
                .servers
                .knows((GAME, WEB_SERVER.into()), clock.start)
        );
        // The game's own server still counts there.
        assert!(clock.admit(reply(SERVER, GAME, b"2"), 80).is_empty());
        assert_eq!(clock.settled(120), [b"2"]);
    }

    #[test]
    fn a_slow_answer_does_not_save_what_waited_too_long() {
        let windows = Windows::new(&[GAME]);
        windows.fail(true);
        let mut clock = Clock::new(&windows);
        assert!(clock.admit(sent(GAME, b"1"), 0).is_empty());
        windows.fail(false);
        let mut list = std::mem::replace(&mut clock.filter.list, Box::new(|| unreachable!()));
        clock.filter.list = Box::new(move || {
            std::thread::sleep(Duration::from_millis(20));
            list()
        });
        assert!(clock.settled(1990).is_empty() && !clock.filter.is_waiting());
    }

    #[test]
    fn a_closed_port_does_not_keep_its_server_known() {
        let windows = Windows::new(&[GAME]);
        let mut clock = Clock::new(&windows);
        clock.filter.late = true;
        assert_eq!(clock.admit(sent(GAME, b"1"), 0), [b"1"]);
        windows.close(GAME);
        assert_eq!(clock.admit(sent(GAME, b"2"), 20_000), [b"2"]);
        assert_eq!(clock.admit(reply(SERVER, GAME, b"3"), 29_000), [b"3"]);
        assert!(clock.admit(reply(SERVER, GAME, b"4"), 31_000).is_empty());
        assert!(clock.admit(sent(GAME, b"5"), 32_000).is_empty());
    }

    #[test]
    fn what_was_the_games_stops_passing() {
        let windows = Windows::new(&[GAME]);
        let mut clock = Clock::new(&windows);
        assert_eq!(clock.admit(sent(GAME, b"1"), 0), [b"1"]);
        windows.0.borrow_mut().addresses = vec![NEIGHBOR];
        assert!(clock.admit(sent(GAME, b"2"), 1000).is_empty());
        windows.0.borrow_mut().addresses = vec![PC];
        assert_eq!(clock.admit(sent(GAME, b"3"), 2000), [b"3"]);
        windows.open(GAME, browser());
        assert!(clock.admit(sent(GAME, b"4"), 3000).is_empty());
        // The game has the port again, but has not written to the server yet.
        windows.open(GAME, Owner::Game);
        assert!(clock.admit(reply(SERVER, GAME, b"5"), 4000).is_empty());
        assert_eq!(clock.admit(sent(GAME, b"6"), 4001), [b"6", b"5"]);
    }

    #[test]
    fn packets_wait_for_windows_but_not_for_long() {
        let windows = Windows::new(&[GAME]);
        windows.fail(true);
        let mut clock = Clock::new(&windows);
        for (at, payload) in [(0, b"1"), (60, b"2"), (120, b"3")] {
            assert!(clock.admit(sent(GAME, payload), at).is_empty());
        }
        // The first has waited too long, and the others have not.
        assert!(clock.settled(2000).is_empty());
        windows.fail(false);
        assert_eq!(clock.settled(2050), [b"2", b"3"]);
        // A late answer does not save what waited too long either.
        windows.fail(true);
        assert!(clock.admit(sent(GAME, b"4"), 4000).is_empty());
        windows.fail(false);
        assert!(clock.settled(6000).is_empty());
        assert!(!clock.filter.is_waiting() && clock.filter.waiting_ports.is_empty());
        assert_eq!(clock.filter.waiting_bytes, 0);
    }

    #[test]
    fn packets_keep_their_arrival_time_while_they_wait() {
        let windows = Windows::new(&[GAME]);
        windows.fail(true);
        let mut clock = Clock::new(&windows);
        assert!(clock.admit(reply(SERVER, GAME, b"early"), 0).is_empty());
        assert!(clock.admit(sent(GAME, b"hello"), 1000).is_empty());
        windows.fail(false);
        assert_eq!(clock.settled(1900), [b"hello", b"early"]);
        // The server was last written to when that packet arrived.
        assert_eq!(clock.admit(reply(SERVER, GAME, b"a"), 30_999), [b"a"]);
        assert!(clock.admit(reply(SERVER, GAME, b"b"), 31_000).is_empty());
    }

    #[test]
    fn a_closed_port_counts_only_where_packets_arrive_late() {
        for late in [false, true] {
            let windows = Windows::new(&[GAME]);
            let mut clock = Clock::new(&windows);
            clock.filter.late = late;
            assert_eq!(clock.admit(sent(GAME, b"1"), 0), [b"1"]);
            windows.close(GAME);
            let last = clock.admit(reply(SERVER, GAME, b"2"), 1000);
            assert_eq!(last.len(), usize::from(late));
        }
    }

    #[test]
    fn packets_without_an_ip_header_belong_to_nobody() {
        let mut clock = Clock::new(&Windows::new(&[GAME]));
        let mut udp = sent(GAME, b"hello");
        udp.packet.kind = FrameKind::Udp;
        udp.packet.bytes.drain(..20);
        assert!(clock.admit(udp, 0).is_empty() && !clock.filter.is_waiting());
    }

    #[test]
    fn the_services_session_has_no_player() {
        let own = std::process::id();
        let session = processes()
            .unwrap()
            .into_iter()
            .find(|process| process.id == own)
            .unwrap()
            .session;
        // Hosted CI runs in session 0.
        let player = (session != 0).then_some(session);
        assert_eq!(resolve(Session::Own).unwrap(), player);
        assert_eq!(resolve(Session::Of(own)).ok().flatten(), player);
        // Windows' own process.
        let refused = resolve(Session::Of(4)).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn a_port_stays_in_order_across_addresses() {
        const VPN: [u8; 4] = [10, 5, 0, 2];
        let windows = Windows::new(&[GAME]);
        let mut clock = Clock::new(&windows);
        assert_eq!(clock.admit(sent(GAME, b"0"), 0), [b"0"]);
        windows.0.borrow_mut().addresses = vec![PC, VPN];
        let to_vpn = packet((SERVER, GAME_PORT), (VPN, GAME), b"1");
        assert!(clock.admit(to_vpn, 1).is_empty());
        assert!(clock.admit(reply(SERVER, GAME, b"2"), 2).is_empty());
        assert_eq!(clock.admit(sent(GAME, b"3"), 50), [b"1", b"2", b"3"]);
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
