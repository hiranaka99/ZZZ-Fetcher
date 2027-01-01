//! Datagram sources: live capture yields timestamped datagrams, and a
//! recording saves them as they pass.
use crate::frame;
use std::collections::VecDeque;
use std::io::Write;
use std::time::{Duration, Instant};

mod filter;
mod npcap;
mod ports;
mod processes;
mod raw;
mod servers;

use filter::{GameFilter, Packet};

/// The game client's executable, the same in every region.
pub const GAME_EXE: &str = "ZenlessZoneZero.exe";

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("{context}: {source}")]
    Io {
        context: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("capture backend: {0}")]
    Backend(String),
}
impl CaptureError {
    fn io(context: &'static str, source: std::io::Error) -> Self {
        Self::Io { context, source }
    }
}
#[derive(Debug, serde::Serialize)]
pub struct TimedDatagram {
    pub direction: frame::Direction,
    pub timestamp: i64,
    pub payload: Vec<u8>,
}
pub enum Poll {
    Datagram(TimedDatagram),
    Idle,
    /// A finite source has nothing more to deliver. Live capture never ends this way.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "only finite sources end; the live source never does"
        )
    )]
    Ended,
}
pub trait DatagramSource {
    fn poll(&mut self) -> Result<Poll, CaptureError>;
    /// Return any newly observed capture-buffer loss since the previous check.
    fn take_capture_loss(&mut self) -> Option<String> {
        None
    }
    fn finish(&mut self) -> Result<(), CaptureError>;
}

fn from_pktmon(payload: &pktmon::PacketPayload) -> Option<Packet> {
    use frame::FrameKind;
    use pktmon::PacketPayload;
    let (kind, bytes) = match payload {
        PacketPayload::Ethernet(bytes) => (FrameKind::Ethernet, bytes),
        PacketPayload::IP(bytes) => (FrameKind::Ip, bytes),
        PacketPayload::UDP(bytes) | PacketPayload::L4Payload(bytes) => (FrameKind::Udp, bytes),
        PacketPayload::Unknown(bytes) => (FrameKind::Unknown, bytes),
        _ => return None,
    };
    Packet::parse(kind, bytes)
}

/// Other copies of what the server sends, for the packets PktMon misses.
struct Supplements {
    raw: Option<raw::Raw>,
    npcap: Option<npcap::Supplement>,
}
impl Supplements {
    fn open() -> Self {
        let raw = raw::Raw::open()
            .inspect_err(|error| tracing::warn!("raw sockets are unavailable: {error}"));
        Self {
            raw: raw.ok(),
            npcap: npcap::Supplement::open(),
        }
    }

    fn any(&self) -> bool {
        self.raw.is_some() || self.npcap.is_some()
    }

    fn poll(&mut self) -> Option<Packet> {
        let npcap = self.npcap.as_mut().and_then(npcap::Supplement::poll);
        npcap.or_else(|| self.raw.as_mut()?.poll())
    }

    fn close(&mut self) {
        self.raw = None;
        self.npcap = None;
    }
}

pub struct LiveSource {
    capture: pktmon::Capture,
    supplements: Supplements,
    pending: Option<Packet>,
    filter: GameFilter,
    ready: VecDeque<TimedDatagram>,
    logged_loss: pktmon::CaptureLoss,
    reported_loss: pktmon::CaptureLoss,
    loss_warning_at: Option<Instant>,
}
impl LiveSource {
    pub fn open() -> Result<Self, CaptureError> {
        use pktmon::filter::{PktMonFilter, TransportProtocol};
        let mut capture = pktmon::Capture::new_network_interfaces().map_err(|e| {
            CaptureError::Backend(format!("PktMon init failed; run as administrator: {e}"))
        })?;
        capture
            .add_filter(PktMonFilter {
                name: "ZZZ game UDP".into(),
                transport_protocol: Some(TransportProtocol::UDP),
                port: pktmon::filter::OptionPair::Some(frame::GAME_PORT),
                ..Default::default()
            })
            .map_err(|e| CaptureError::Backend(e.to_string()))?;
        let supplements = Supplements::open();
        capture
            .start()
            .map_err(|e| CaptureError::Backend(e.to_string()))?;
        tracing::info!(
            "capturing the traffic of {GAME_EXE} on UDP port {} -- log into the game (inventory arrives during login without opening screens)",
            frame::GAME_PORT
        );
        tracing::info!(
            "PktMon sources: {}",
            if capture.network_interfaces_only() {
                "network interfaces only"
            } else {
                "all components (compatibility fallback)"
            }
        );
        Ok(Self {
            capture,
            supplements,
            pending: None,
            filter: GameFilter::new(GAME_EXE),
            ready: VecDeque::new(),
            logged_loss: pktmon::CaptureLoss::default(),
            reported_loss: pktmon::CaptureLoss::default(),
            loss_warning_at: None,
        })
    }
}
impl DatagramSource for LiveSource {
    fn poll(&mut self) -> Result<Poll, CaptureError> {
        if let Some(loss) = self.capture.loss()
            && loss != self.logged_loss
            && self
                .loss_warning_at
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(1))
        {
            tracing::warn!(
                "PktMon capture buffer loss: {} missed reads / {} missed writes; a fresh login may be needed",
                loss.missed_reads,
                loss.missed_writes
            );
            self.logged_loss = loss;
            self.loss_warning_at = Some(Instant::now());
        }
        if let Some(datagram) = self.ready.pop_front() {
            return Ok(Poll::Datagram(datagram));
        }
        // Alternate during bursts so neither source can starve the other.
        // KCP suppresses duplicate segments using the connection and sequence.
        let packet = if let Some(pending) = self.pending.take() {
            Some(pending)
        } else {
            self.pending = self.supplements.poll();
            let timeout = if self.pending.is_some() {
                Duration::ZERO
            } else if self.filter.is_waiting() {
                Duration::from_millis(10)
            } else if self.supplements.any() {
                Duration::from_millis(25)
            } else {
                Duration::from_millis(250)
            };
            match self.capture.next_packet_timeout(timeout) {
                Ok(packet) => from_pktmon(&packet.payload),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => self.pending.take(),
                Err(e) => return Err(CaptureError::Backend(e.to_string())),
            }
        };
        let now = Instant::now();
        self.ready.extend(match packet {
            Some(packet) => self.filter.admit(packet, now),
            None => self.filter.settled(now),
        });
        Ok(self.ready.pop_front().map_or(Poll::Idle, Poll::Datagram))
    }
    fn take_capture_loss(&mut self) -> Option<String> {
        let lost = self.filter.take_lost();
        if lost > 0 {
            tracing::warn!("too much traffic on the game's port: {lost} of its packets lost");
            return Some(format!("too much other traffic: {lost} missed packets"));
        }
        let loss = self.capture.loss()?;
        if loss == self.reported_loss {
            return None;
        }
        self.reported_loss = loss;
        Some(format!(
            "PktMon capture buffer loss: {} missed reads / {} missed writes",
            loss.missed_reads, loss.missed_writes
        ))
    }
    fn finish(&mut self) -> Result<(), CaptureError> {
        self.supplements.close();
        let stopped = self
            .capture
            .stop()
            .map_err(|e| CaptureError::Backend(e.to_string()));
        if let Some(loss) = self.capture.loss() {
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

/// Saves every datagram it passes on as one JSON line of a recording.
///
/// A datagram that cannot be saved is not passed on: the poll fails instead.
/// Finishing always finishes the inner source and flushes the recording.
pub struct Recording<S, W> {
    source: S,
    writer: W,
}
impl<S, W> Recording<S, W> {
    pub fn new(source: S, writer: W) -> Self {
        Self { source, writer }
    }
}
impl<S: DatagramSource, W: Write> DatagramSource for Recording<S, W> {
    fn poll(&mut self) -> Result<Poll, CaptureError> {
        let polled = self.source.poll()?;
        if let Poll::Datagram(datagram) = &polled {
            serde_json::to_writer(&mut self.writer, datagram)
                .map_err(std::io::Error::other)
                .and_then(|()| writeln!(self.writer))
                .map_err(|e| CaptureError::io("write recording", e))?;
        }
        Ok(polled)
    }
    fn take_capture_loss(&mut self) -> Option<String> {
        self.source.take_capture_loss()
    }
    fn finish(&mut self) -> Result<(), CaptureError> {
        let finished = self.source.finish();
        let flushed = self
            .writer
            .flush()
            .map_err(|e| CaptureError::io("flush recording", e));
        match (finished, flushed) {
            (Err(error), Err(also)) => {
                tracing::warn!("capture cleanup also failed: {also}");
                Err(error)
            }
            (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
            (Ok(()), Ok(())) => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{ScriptedSource, fixture};

    #[test]
    fn pktmon_payload_types_preserve_direction_and_data() {
        use pktmon::PacketPayload;
        let mut udp = [50000u16, frame::GAME_PORT, 15, 0]
            .map(u16::to_be_bytes)
            .concat();
        udp.extend_from_slice(b"payload");
        let mut ip = vec![0x45, 0, 0, 35, 0, 0, 0, 0, 64, 17, 0, 0];
        ip.extend_from_slice(&[1, 1, 1, 1, 2, 2, 2, 2]);
        ip.extend_from_slice(&udp);
        let mut ethernet = vec![0; 12];
        ethernet.extend_from_slice(&[0x08, 0x00]);
        ethernet.extend_from_slice(&ip);
        for payload in [
            PacketPayload::Ethernet(ethernet),
            PacketPayload::IP(ip.clone()),
            PacketPayload::Unknown(ip),
        ] {
            let packet = from_pktmon(&payload).unwrap();
            assert_eq!(packet.datagram.direction, frame::Direction::Outgoing);
            assert_eq!(packet.datagram.payload, b"payload");
        }
        // Copies without an IP header do not say who sent them.
        for payload in [
            PacketPayload::UDP(udp.clone()),
            PacketPayload::L4Payload(udp.clone()),
            PacketPayload::TCP(udp),
        ] {
            assert!(from_pktmon(&payload).is_none());
        }
    }

    /// A disk that refuses every write and remembers being flushed.
    struct FullDisk {
        flushed: bool,
    }
    impl Write for FullDisk {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("disk failure"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.flushed = true;
            Ok(())
        }
    }

    #[test]
    fn recording_saves_each_datagram_as_one_line_and_passes_it_on() {
        let fixture = fixture();
        let mut recording = Recording::new(ScriptedSource::fixture(), Vec::new());
        let mut passed_on = 0;
        while let Poll::Datagram(_) = recording.poll().unwrap() {
            passed_on += 1;
        }
        recording.finish().unwrap();
        let lines: Vec<serde_json::Value> = recording
            .writer
            .split(|&byte| byte == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_slice(line).unwrap())
            .collect();
        assert_eq!(passed_on, fixture.datagrams.len());
        assert_eq!(lines.len(), fixture.datagrams.len());
        assert_eq!(lines[0]["timestamp"], fixture.anchor);
        assert_eq!(
            lines[0]["payload"],
            serde_json::json!(fixture.datagrams[0].payload)
        );
    }

    #[test]
    fn a_failed_write_withholds_the_datagram_and_cleanup_still_runs() {
        let source = ScriptedSource::fixture().failing_finish("cleanup failure");
        let finished = source.finished();
        let mut recording = Recording::new(source, FullDisk { flushed: false });
        let error = recording.poll().err().expect("the write must fail");
        assert!(error.to_string().contains("write recording"), "{error}");
        let cleanup = recording.finish().unwrap_err();
        assert!(cleanup.to_string().contains("cleanup failure"), "{cleanup}");
        assert!(finished.get() && recording.writer.flushed);
    }

    #[test]
    fn recording_forwards_capture_loss_from_source() {
        let source = ScriptedSource::new([Ok(Poll::Idle), Ok(Poll::Idle)])
            .with_loss_after(2, "PktMon buffer loss: 1 missed read");
        let mut recording = Recording::new(source, Vec::new());

        assert!(matches!(recording.poll().unwrap(), Poll::Idle));
        assert_eq!(recording.take_capture_loss(), None);

        assert!(matches!(recording.poll().unwrap(), Poll::Idle));
        assert_eq!(
            recording.take_capture_loss().as_deref(),
            Some("PktMon buffer loss: 1 missed read")
        );
        assert_eq!(recording.take_capture_loss(), None);
    }
}
