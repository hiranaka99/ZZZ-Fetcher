//! A second copy of what the game server sends, from raw sockets. Windows has
//! them built in, and like PktMon only administrators can read all traffic
//! with them.
//!
//! PktMon skips a packet now and then, even while its loss counters stay at
//! zero, and one missed update makes the inventory stale. Raw sockets see
//! IPv4 only, and a firewall can hide packets from them, so PktMon stays. They
//! need no installation, unlike Npcap.
//!
//! What the game sends is only needed where PktMon is late, as on Windows 10:
//! it shows at once whom the game writes to, so that replies need not wait for
//! PktMon. It is not decoded, because it could acknowledge a packet that
//! PktMon has yet to deliver.
use crate::filter::local_addresses;
use crate::source::Seen;
use fetcher_core::frame::{Direction, FrameKind, GAME_PORT};
use std::collections::{HashMap, HashSet};
use std::io;
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::os::windows::io::{AsRawSocket, FromRawSocket};
use std::ptr::null_mut;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, channel, sync_channel};
use std::thread;
use std::time::Duration;
use windows_sys::Win32::Networking::WinSock::{
    AF_INET, INVALID_SOCKET, IPPROTO_IP, IPPROTO_UDP, RCVALL_IPLEVEL, SIO_RCVALL, SO_RCVBUF,
    SOCK_RAW, SOCKADDR, SOCKADDR_IN, SOCKET_ERROR, SOL_SOCKET, WSA_FLAG_NO_HANDLE_INHERIT,
    WSA_FLAG_OVERLAPPED, WSADATA, WSAIoctl, WSASocketW, WSAStartup, bind, setsockopt,
};

/// Room for a burst while a download keeps the same socket busy.
const SOCKET_BUFFER: i32 = 8 * 1024 * 1024;
/// Far above what the game's server sends.
const MAX_PACKET: usize = 16 * 1024;
/// Packets waiting for the filter, 4 MiB at most. Any beyond it wait in their
/// socket's buffer.
const WAITING: usize = 256;
/// The same for what is sent. Any beyond it are dropped: the game writes to its
/// server all the time, and others must not hold up the replies.
const WAITING_SENT: usize = 64;
/// How often to look for addresses that came or went, as with a VPN.
const REFRESH: Duration = Duration::from_secs(2);
const STOP_CHECK: Duration = Duration::from_millis(100);

pub(super) struct Raw {
    replies: Receiver<Vec<u8>>,
    sent: Receiver<Vec<u8>>,
    /// Dropping it ends every thread.
    _running: Sender<()>,
}

impl Raw {
    /// Reads what the game's server sends to any address of this PC, and with
    /// `outgoing` also what is sent to it. Addresses that cannot be read are
    /// left to PktMon.
    pub(super) fn open(outgoing: bool) -> io::Result<Self> {
        start_winsock()?;
        let (replies_to, replies) = sync_channel(WAITING);
        let (sent_to, sent) = sync_channel(WAITING_SENT);
        let (running, stopped) = channel();
        let mut readers = Readers {
            server_port: GAME_PORT,
            replies: replies_to,
            sent: outgoing.then_some(sent_to),
            open: open_socket,
            active: HashMap::new(),
        };
        // Before the player is told to log in.
        readers.refresh(local_addresses());
        tracing::info!(
            "raw sockets supplement the game capture at {} address(es)",
            readers.active.len()
        );
        thread::Builder::new()
            .name("raw-addresses".into())
            .spawn(move || {
                while stopped.recv_timeout(REFRESH) == Err(RecvTimeoutError::Timeout) {
                    readers.refresh(local_addresses());
                }
            })?;
        Ok(Self {
            replies,
            sent,
            _running: running,
        })
    }

    /// The next waiting packet. Never blocks.
    pub(super) fn poll(&mut self) -> Option<Seen> {
        let packet = self.replies.try_recv().or_else(|_| self.sent.try_recv());
        let packet = packet.ok()?;
        Some(Seen::supplement(FrameKind::Ip, packet))
    }
}

/// One thread with the socket of one address.
struct Reader(Arc<AtomicBool>);

impl Drop for Reader {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Reader {
    /// The thread holds the only other reference.
    fn ended(&self) -> bool {
        Arc::strong_count(&self.0) == 1
    }
}

struct Readers<Open> {
    server_port: u16,
    replies: SyncSender<Vec<u8>>,
    /// For what this PC sends, if that is wanted.
    sent: Option<SyncSender<Vec<u8>>>,
    open: Open,
    active: HashMap<Ipv4Addr, Reader>,
}

impl<Open: FnMut(Ipv4Addr) -> io::Result<UdpSocket>> Readers<Open> {
    /// Opens a socket for every address without one, and closes those of
    /// addresses that are gone. Windows leaves them open without an error.
    fn refresh(&mut self, addresses: io::Result<HashSet<IpAddr>>) {
        let Ok(addresses) = addresses else {
            return;
        };
        self.active
            .retain(|address, reader| addresses.contains(&(*address).into()) && !reader.ended());
        for address in addresses {
            let IpAddr::V4(address) = address else {
                continue;
            };
            if address.is_loopback() || self.active.contains_key(&address) {
                continue;
            }
            let Ok(socket) = (self.open)(address) else {
                continue;
            };
            let stop = Arc::new(AtomicBool::new(false));
            let reader = Reader(Arc::clone(&stop));
            let port = self.server_port;
            let (replies, sent) = (self.replies.clone(), self.sent.clone());
            let thread = thread::Builder::new()
                .name("raw-socket".into())
                .spawn(move || read(&socket, (address, port), (&replies, sent.as_ref()), &stop));
            if thread.is_ok() {
                self.active.insert(address, reader);
            }
        }
    }
}

fn read(
    socket: &UdpSocket,
    (address, port): (Ipv4Addr, u16),
    (replies, sent): (&SyncSender<Vec<u8>>, Option<&SyncSender<Vec<u8>>>),
    stop: &AtomicBool,
) {
    let mut buffer = vec![0; 64 * 1024];
    while !stop.load(Ordering::Relaxed) {
        match socket.recv(&mut buffer) {
            Ok(length) => match wanted(&buffer[..length], address, port) {
                // Waits while the queue is full, and fails once Raw is gone.
                Some((Direction::Incoming, packet)) => {
                    if replies.send(packet.to_vec()).is_err() {
                        return;
                    }
                }
                Some((Direction::Outgoing, packet)) => {
                    if let Some(sent) = sent {
                        let _ = sent.try_send(packet.to_vec());
                    }
                }
                None => {}
            },
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) => {}
            Err(_) => return,
        }
    }
}

/// The packet, if it is one whole IPv4 UDP datagram from this port to this
/// address or the other way. Everything else on the PC is dropped here.
fn wanted(packet: &[u8], address: Ipv4Addr, port: u16) -> Option<(Direction, &[u8])> {
    let word = |bytes: &[u8], at: usize| {
        let bytes = bytes.get(at..at + 2)?;
        Some(u16::from_be_bytes([bytes[0], bytes[1]]))
    };
    let ip = packet.first_chunk::<20>()?;
    let header = usize::from(ip[0] & 0x0f) * 4;
    let packet = packet.get(..usize::from(word(ip, 2)?))?;
    let udp = packet.get(header..)?;
    let length = usize::from(word(udp, 4)?);
    let whole = ip[0] >> 4 == 4
        && header >= 20
        && word(ip, 6)? & 0x3fff == 0
        && (8..=udp.len()).contains(&length)
        && packet.len() <= MAX_PACKET;
    let (from, to) = (&ip[12..16], &ip[16..]);
    let direction = if to == address.octets() && word(udp, 0)? == port {
        Direction::Incoming
    } else if from == address.octets() && word(udp, 2)? == port {
        Direction::Outgoing
    } else {
        return None;
    };
    (whole && i32::from(ip[9]) == IPPROTO_UDP).then_some((direction, packet))
}

fn start_winsock() -> io::Result<()> {
    let mut data = WSADATA::default();
    // SAFETY: data is writable. The process keeps Winsock until it exits.
    match unsafe { WSAStartup(0x0202, &mut data) } {
        0 => Ok(()),
        error => Err(io::Error::from_raw_os_error(error)),
    }
}

/// A raw socket for one address, wrapped for its `recv` and its cleanup.
fn open_socket(address: Ipv4Addr) -> io::Result<UdpSocket> {
    let check = |result: i32| match result {
        SOCKET_ERROR => Err(io::Error::last_os_error()),
        _ => Ok(()),
    };
    // SAFETY: no protocol information is passed. Winsock has been started.
    let socket = unsafe {
        WSASocketW(
            i32::from(AF_INET),
            SOCK_RAW,
            IPPROTO_IP,
            null_mut(),
            0,
            WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT,
        )
    };
    if socket == INVALID_SOCKET {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call above gave us sole ownership of this socket.
    let socket = unsafe { UdpSocket::from_raw_socket(socket as u64) };
    let handle = usize::try_from(socket.as_raw_socket()).map_err(io::Error::other)?;
    let mut local = SOCKADDR_IN {
        sin_family: AF_INET,
        ..Default::default()
    };
    local.sin_addr.S_un.S_addr = u32::from_ne_bytes(address.octets());
    let (length, size) = (size_of::<SOCKADDR_IN>(), size_of::<i32>());
    let (buffer, mode, mut returned) = (SOCKET_BUFFER, RCVALL_IPLEVEL, 0);
    // SAFETY: the socket is open and every pointer refers to a live local
    // variable of the stated size. SIO_RCVALL takes one DWORD and returns
    // nothing. RCVALL_IPLEVEL leaves the adapter out of promiscuous mode.
    unsafe {
        check(setsockopt(
            handle,
            SOL_SOCKET,
            SO_RCVBUF,
            (&raw const buffer).cast(),
            i32::try_from(size).map_err(io::Error::other)?,
        ))?;
        check(bind(
            handle,
            (&raw const local).cast::<SOCKADDR>(),
            i32::try_from(length).map_err(io::Error::other)?,
        ))?;
        check(WSAIoctl(
            handle,
            SIO_RCVALL,
            (&raw const mode).cast(),
            u32::try_from(size).map_err(io::Error::other)?,
            null_mut(),
            0,
            &mut returned,
            null_mut(),
            None,
        ))?;
    }
    socket.set_read_timeout(Some(STOP_CHECK))?;
    Ok(socket)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Weak;
    use std::time::Instant;

    const PC: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 2);
    const SERVER: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 5);
    const PORT: u16 = GAME_PORT;

    fn packet(
        (from, source): (Ipv4Addr, u16),
        (to, target): (Ipv4Addr, u16),
        options: usize,
        payload: usize,
    ) -> Vec<u8> {
        let header = 20 + options;
        let word = |value: usize| u16::try_from(value).unwrap().to_be_bytes();
        let mut packet = vec![0; header + 8 + payload];
        packet[0] = 0x40 | u8::try_from(header / 4).unwrap();
        packet[2..4].copy_from_slice(&word(header + 8 + payload));
        packet[9] = 17;
        packet[12..16].copy_from_slice(&from.octets());
        packet[16..20].copy_from_slice(&to.octets());
        packet[header..header + 2].copy_from_slice(&source.to_be_bytes());
        packet[header + 2..header + 4].copy_from_slice(&target.to_be_bytes());
        packet[header + 4..header + 6].copy_from_slice(&word(8 + payload));
        packet
    }

    fn good() -> Vec<u8> {
        packet((SERVER, PORT), (PC, 50000), 0, 4)
    }

    #[test]
    fn only_packets_from_and_to_the_server_port_are_kept() {
        let kept = |packet: &[u8]| wanted(packet, PC, PORT).map(|(direction, _)| direction);
        let (from_server, to_server) = (Some(Direction::Incoming), Some(Direction::Outgoing));
        assert_eq!(wanted(&good(), PC, PORT).unwrap().1, good());
        assert_eq!(kept(&good()), from_server);
        assert_eq!(
            kept(&packet((SERVER, PORT), (PC, 50000), 8, 4)),
            from_server
        );
        assert_eq!(kept(&packet((PC, 50000), (SERVER, PORT), 0, 4)), to_server);
        assert_eq!(kept(&packet((SERVER, 443), (PC, 50000), 0, 4)), None);
        // From a server on this PC, or to one.
        assert_eq!(kept(&packet((PC, PORT), (SERVER, 50000), 0, 4)), None);
        assert_eq!(kept(&packet((SERVER, 50000), (PC, PORT), 0, 4)), None);
        let mut tcp = good();
        tcp[9] = 6;
        assert_eq!(kept(&tcp), None);
    }

    #[test]
    fn malformed_packets_are_refused() {
        let refused = |at: usize, bytes: &[u8]| {
            let mut bad = good();
            bad[at..at + bytes.len()].copy_from_slice(bytes);
            assert_eq!(wanted(&bad, PC, PORT), None, "{at}: {bytes:x?}");
        };
        for length in 0..good().len() {
            assert_eq!(wanted(&good()[..length], PC, PORT), None, "{length}");
        }
        for first in [0x00, 0x44, 0x65, 0x4f] {
            refused(0, &[first]);
        }
        // IP length, fragments, UDP length.
        for length in [0, 19, 20, 27, 33, 0xffff_u16] {
            refused(2, &length.to_be_bytes());
        }
        for fragment in [0x2000, 0x0001_u16] {
            refused(6, &fragment.to_be_bytes());
        }
        for length in [0, 7, 13, 0xffff_u16] {
            refused(24, &length.to_be_bytes());
        }
    }

    #[test]
    fn large_packets_are_refused_and_padding_is_cut() {
        let sized = |size: usize| packet((SERVER, PORT), (PC, 50000), 0, size - 28);
        assert!(wanted(&sized(MAX_PACKET), PC, PORT).is_some());
        assert!(wanted(&sized(MAX_PACKET + 1), PC, PORT).is_none());
        let mut padded = good();
        padded.extend([0; 14]);
        assert_eq!(wanted(&padded, PC, PORT).unwrap().1, good());
    }

    /// A socket that stays silent, as one of a removed address does.
    fn silent(_: Ipv4Addr) -> io::Result<UdpSocket> {
        let socket = UdpSocket::bind("127.0.0.1:0")?;
        socket.set_read_timeout(Some(Duration::from_millis(10)))?;
        Ok(socket)
    }

    fn wait_for_end(thread: &Weak<AtomicBool>) {
        let started = Instant::now();
        while thread.strong_count() > 0 {
            assert!(started.elapsed() < Duration::from_secs(10), "still running");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_removed_address_ends_its_reader() {
        let (sender, _packets) = sync_channel(1);
        let mut readers = Readers {
            server_port: PORT,
            replies: sender,
            sent: None,
            open: silent,
            active: HashMap::new(),
        };
        let vpn = Ipv4Addr::new(10, 8, 0, 2);
        let thread = |readers: &Readers<_>, address| Arc::downgrade(&readers.active[address].0);
        readers.refresh(Ok([PC.into(), Ipv4Addr::LOCALHOST.into()].into()));
        assert_eq!(readers.active.len(), 1);
        let kept = thread(&readers, &PC);
        for _ in 0..3 {
            readers.refresh(Ok([PC.into(), vpn.into()].into()));
            let removed = thread(&readers, &vpn);
            // Not knowing the addresses is no reason to stop reading.
            readers.refresh(Err(io::ErrorKind::Other.into()));
            assert_eq!(readers.active.len(), 2);
            readers.refresh(Ok([PC.into()].into()));
            assert_eq!(readers.active.len(), 1);
            wait_for_end(&removed);
        }
        assert!(Weak::ptr_eq(&kept, &thread(&readers, &PC)));
        drop(readers);
        wait_for_end(&kept);
    }

    #[test]
    fn a_reader_waiting_for_the_filter_ends_with_it() {
        let (replies_to, replies) = sync_channel(1);
        let (sent_to, sent) = sync_channel(1);
        let socket = silent(PC).unwrap();
        let to = socket.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let thread = Arc::downgrade(&stop);
        thread::spawn(move || read(&socket, (PC, PORT), (&replies_to, Some(&sent_to)), &stop));
        let source = UdpSocket::bind("127.0.0.1:0").unwrap();
        // What other programs send holds up no reply.
        let other = packet((PC, 50000), (SERVER, PORT), 0, 4);
        for _ in 0..3 {
            source.send_to(&other, to).unwrap();
        }
        for _ in 0..3 {
            source.send_to(&good(), to).unwrap();
        }
        assert_eq!(replies.recv().unwrap(), good());
        assert_eq!(sent.try_recv().unwrap(), other);
        assert!(sent.try_recv().is_err());
        drop(replies);
        wait_for_end(&thread);
    }

    // Without administrator rights, as in most test runs, no address can be
    // read. That must not stop the capture.
    #[test]
    fn opening_without_rights_leaves_pktmon_alone() {
        let mut raw = Raw::open(false).unwrap();
        while raw.poll().is_some() {}
    }
}
