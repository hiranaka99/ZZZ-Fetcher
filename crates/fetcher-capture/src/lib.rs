//! Reads the traffic of the game on this PC, for ZZZ-Fetcher and for Zenless
//! Companion. Both need administrator rights for it, so this crate does no
//! more than it has to: it looks at packet headers, drops everything that is
//! not the game's, and hands on the rest undecoded.
#![cfg(windows)]

mod filter;
mod npcap;
mod ports;
mod processes;
mod raw;
mod servers;
mod source;

pub use fetcher_core::frame::FrameKind;
pub use filter::GameFilter;
pub use processes::{Process, processes};

use source::{Filtered, Sources};
use std::io;
use std::time::Duration;

/// The game client's executable, the same in every region.
pub const GAME_EXE: &str = "ZenlessZoneZero.exe";

/// A packet of the game or its server, as it was captured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    /// What the bytes start with.
    pub kind: FrameKind,
    pub bytes: Vec<u8>,
    /// When it arrived, in Unix seconds.
    pub timestamp: i64,
}

/// Running totals since the capture opened.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Loss {
    /// Packets that were captured but found no room to wait.
    pub reads: u64,
    /// Packets that Windows could not buffer.
    pub writes: u64,
}

/// Whose game to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Session {
    /// The one in the Windows session of this process. A service or scheduled
    /// task has no player in its session, so any session's game counts there.
    Own,
    /// The one in the Windows session of the process with this ID. Refused if
    /// that is the services' session.
    Of(u32),
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub session: Session,
    /// Also capture where Windows cannot limit it to network adapters, as on
    /// Windows 10. That can end a capture that another program has running.
    pub compatibility: bool,
    /// Read another copy through Npcap if it is installed.
    pub npcap: bool,
}

/// An open capture. Dropping it ends it.
pub struct Capture(Filtered<Sources>);

impl Capture {
    /// Needs administrator rights.
    pub fn open(options: Options) -> io::Result<Self> {
        let sources = Sources::open(options)?;
        let filter = GameFilter::new(options.session, sources.late())?;
        Ok(Self(Filtered::new(sources, filter)))
    }

    /// The game's next packet, in order for each connection. None once
    /// `timeout` has passed without one, or sooner, such as after many packets
    /// of other programs. An error means that the capture has ended.
    pub fn poll(&mut self, timeout: Duration) -> io::Result<Option<Packet>> {
        self.0.poll(timeout)
    }

    /// What was lost before `poll`. PktMon also skips packets that it does not
    /// count, and on Windows 10 it counts none.
    pub fn loss(&self) -> Loss {
        self.0.loss()
    }

    pub fn stop(&mut self) -> io::Result<()> {
        self.0.source.stop()
    }
}
