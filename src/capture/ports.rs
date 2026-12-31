//! Which program holds a local UDP port. Any web page can make a browser
//! exchange packets with a server it picks, so the port number of the game's
//! server alone does not make traffic the game's.
use super::processes::{Process, processes};
use std::collections::HashMap;
use std::io;
use std::net::IpAddr;
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR},
    NetworkManagement::IpHelper::{
        GetExtendedUdpTable, MIB_UDP6ROW_OWNER_PID, MIB_UDPROW_OWNER_PID, UDP_TABLE_OWNER_PID,
    },
    Networking::WinSock::{AF_INET, AF_INET6},
};

/// How long an answer stands before Windows is asked again.
const REVALIDATE: Duration = Duration::from_secs(1);
/// How soon Windows is asked again about a port that nobody held. The game may
/// have just opened it, but a flood of ports must not cost a lookup each.
const RETRY: Duration = Duration::from_millis(20);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Owner {
    /// Every socket on the port belongs to the game.
    Game,
    /// At least one belongs to this other program.
    Other(String),
    Nobody,
}

pub(super) struct GamePorts {
    /// File name of the game's executable.
    program: String,
    v4: HashMap<u16, Owner>,
    v6: HashMap<u16, Owner>,
    read_at: Option<Instant>,
}

impl GamePorts {
    pub(super) fn new(program: &str) -> Self {
        Self {
            program: program.into(),
            v4: HashMap::new(),
            v6: HashMap::new(),
            read_at: None,
        }
    }

    /// Who holds `port` on this PC's address `local`.
    pub(super) fn owner(&mut self, local: IpAddr, port: u16) -> io::Result<Owner> {
        let age = self.read_at.map(|at| at.elapsed());
        let known = self.find(local, port);
        if age.is_none_or(|age| age >= REVALIDATE || (known.is_none() && age >= RETRY)) {
            self.refresh()?;
            return Ok(self.find(local, port).cloned().unwrap_or(Owner::Nobody));
        }
        Ok(known.cloned().unwrap_or(Owner::Nobody))
    }

    fn find(&self, local: IpAddr, port: u16) -> Option<&Owner> {
        // An IPv6 socket can carry IPv4 too. If the port also has an IPv4
        // socket, that one is used, and the IPv6 socket is another program's
        // that happens to have the same number.
        let v4 = local.is_ipv4().then(|| self.v4.get(&port)).flatten();
        v4.or_else(|| self.v6.get(&port))
    }

    fn refresh(&mut self) -> io::Result<()> {
        self.read_at = None;
        self.v4.clear();
        self.v6.clear();
        let v4 = udp_owners(AF_INET, |row: MIB_UDPROW_OWNER_PID| {
            (row.dwLocalPort, row.dwOwningPid)
        })?;
        let v6 = udp_owners(AF_INET6, |row: MIB_UDP6ROW_OWNER_PID| {
            (row.dwLocalPort, row.dwOwningPid)
        })?;
        let processes: HashMap<u32, Process> = processes()?
            .into_iter()
            .map(|process| (process.id, process))
            .collect();
        // The player's session. An administrator prompt keeps it, also when
        // another account approves it. Session 0 has no player: Fetcher was
        // started by a service or a scheduled task there, so any session's
        // game counts.
        let session = processes
            .get(&std::process::id())
            .map(|own| own.session)
            .ok_or(io::ErrorKind::NotFound)?;
        self.v4 = self.holders(v4, &processes, session);
        self.v6 = self.holders(v6, &processes, session);
        self.read_at = Some(Instant::now());
        Ok(())
    }

    fn holders(
        &self,
        sockets: Vec<(u16, u32)>,
        processes: &HashMap<u32, Process>,
        session: u32,
    ) -> HashMap<u16, Owner> {
        let mut holders = HashMap::new();
        for (port, id) in sockets {
            let owner = match processes.get(&id) {
                Some(process)
                    if process.name.eq_ignore_ascii_case(&self.program)
                        && (session == 0 || process.session == session) =>
                {
                    Owner::Game
                }
                Some(process) => Owner::Other(process.name.clone()),
                None => Owner::Other(String::new()),
            };
            let holder = holders.entry(port).or_insert(Owner::Game);
            if owner != Owner::Game {
                *holder = owner;
            }
        }
        holders
    }
}

/// Local port and process of every UDP socket of one address family.
fn udp_owners<Row: Copy>(
    family: u16,
    owner: impl Fn(Row) -> (u32, u32),
) -> io::Result<Vec<(u16, u32)>> {
    let mut size = 64 * 1024_u32;
    for _ in 0..5 {
        let mut buffer = vec![0_u32; (size as usize).div_ceil(4)];
        size = u32::try_from(buffer.len() * 4).map_err(io::Error::other)?;
        // SAFETY: buffer is aligned for the table and holds `size` bytes.
        let status = unsafe {
            GetExtendedUdpTable(
                buffer.as_mut_ptr().cast(),
                &mut size,
                0,
                family.into(),
                UDP_TABLE_OWNER_PID,
                0,
            )
        };
        if status == ERROR_INSUFFICIENT_BUFFER && size <= 16 * 1024 * 1024 {
            size += 4096; // more sockets may open before the next call
            continue;
        }
        if status != NO_ERROR {
            return Err(io::Error::from_raw_os_error(status.cast_signed()));
        }
        // Both tables are a DWORD count followed by rows of DWORDs.
        let count = buffer[0] as usize;
        let rows = &buffer[1..];
        if count > rows.len() * 4 / size_of::<Row>() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        return Ok((0..count)
            .map(|index| {
                // SAFETY: index is below the checked row count. Both row
                // types consist of DWORDs and bytes, valid for any contents.
                let (port, process) =
                    owner(unsafe { rows.as_ptr().cast::<Row>().add(index).read_unaligned() });
                // The low word holds the port in network byte order.
                let [high, low, ..] = port.to_le_bytes();
                (u16::from_be_bytes([high, low]), process)
            })
            .collect());
    }
    Err(io::ErrorKind::OutOfMemory.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr, UdpSocket};

    const V4: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
    const V6: IpAddr = IpAddr::V6(Ipv6Addr::LOCALHOST);

    fn me() -> String {
        let executable = std::env::current_exe().unwrap();
        executable.file_name().unwrap().to_str().unwrap().into()
    }

    fn open(address: IpAddr) -> (UdpSocket, u16) {
        let socket = UdpSocket::bind((address, 0)).unwrap();
        let port = socket.local_addr().unwrap().port();
        (socket, port)
    }

    #[test]
    fn the_programs_port_is_recognized_soon_after_it_opens() {
        let mut ports = GamePorts::new(&me().to_uppercase());
        let (_v4, port) = open(V4);
        assert_eq!(ports.owner(V4, port).unwrap(), Owner::Game);
        // Opened after the table was read.
        let (_v6, port) = open(V6);
        std::thread::sleep(RETRY);
        assert_eq!(ports.owner(V6, port).unwrap(), Owner::Game);
    }

    // Such as a browser, which contacts any server a web page names.
    #[test]
    fn another_programs_port_is_not_the_games() {
        let (_socket, port) = open(V4);
        let mut ports = GamePorts::new("ZenlessZoneZero.exe");
        assert_eq!(ports.owner(V4, port).unwrap(), Owner::Other(me()));
    }

    #[test]
    fn a_closed_port_is_given_up_once_the_answer_is_checked_again() {
        let mut ports = GamePorts::new(&me());
        let (socket, port) = open(V4);
        assert_eq!(ports.owner(V4, port).unwrap(), Owner::Game);
        drop(socket);
        std::thread::sleep(REVALIDATE);
        assert_ne!(ports.owner(V4, port).unwrap(), Owner::Game);
    }

    #[test]
    fn only_the_game_in_the_players_session_counts_and_shared_ports_do_not() {
        let process = |id, session, name: &str| {
            let name = name.into();
            (id, Process { id, session, name })
        };
        let processes = HashMap::from([
            process(1, 1, "Game.exe"),
            process(2, 2, "Game.exe"),
            process(3, 1, "browser.exe"),
        ]);
        let sockets = || {
            vec![
                (10, 1),
                (20, 2),
                (30, 1),
                (30, 3),
                (40, 3),
                (40, 1),
                (50, 9),
            ]
        };
        let ports = GamePorts::new("game.exe");
        let browser = Owner::Other("browser.exe".into());
        let holders = ports.holders(sockets(), &processes, 1);
        assert_eq!(holders[&10], Owner::Game);
        assert_eq!(holders[&20], Owner::Other("Game.exe".into()));
        assert_eq!(holders[&30], browser);
        assert_eq!(holders[&40], browser);
        assert_eq!(holders[&50], Owner::Other(String::new()));
        // Fetcher runs as a scheduled task without a desktop.
        let holders = ports.holders(sockets(), &processes, 0);
        assert_eq!(holders[&20], Owner::Game);
        assert_eq!(holders[&40], browser);
    }

    #[test]
    fn an_unrelated_ipv6_socket_does_not_hide_the_games_ipv4_one() {
        let other = Owner::Other("browser.exe".into());
        let ports = GamePorts {
            program: String::new(),
            v4: [(10, Owner::Game)].into(),
            v6: [(10, other.clone()), (20, Owner::Game)].into(),
            read_at: None,
        };
        assert_eq!(ports.find(V4, 10), Some(&Owner::Game));
        assert_eq!(ports.find(V6, 10), Some(&other));
        // An IPv6 socket that also carries IPv4.
        assert_eq!(ports.find(V4, 20), Some(&Owner::Game));
        assert_eq!(ports.find(V4, 30), None);
    }
}
