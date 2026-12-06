//! Live capture yields timestamped datagrams; deterministic fake sources exercise runner policy.
mod runner;
use crate::frame;
pub use runner::{CaptureEnd, LiveLimits, RunOptions, run};
use std::io::Write;
use std::time::{Duration, Instant};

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
    fn finish(&mut self) -> Result<(), CaptureError> {
        Ok(())
    }
}

pub struct LiveSource {
    capture: pktmon::Capture,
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
        capture
            .start()
            .map_err(|e| CaptureError::Backend(e.to_string()))?;
        tracing::info!(
            "capturing UDP port {} -- log into the game and open your inventory",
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
            reported_loss: pktmon::CaptureLoss::default(),
            loss_warning_at: None,
        })
    }
}
impl DatagramSource for LiveSource {
    fn poll(&mut self) -> Result<Poll, CaptureError> {
        if let Some(loss) = self.capture.loss()
            && loss != self.reported_loss
            && self
                .loss_warning_at
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(1))
        {
            tracing::warn!(
                "PktMon capture buffer loss: {} missed reads / {} missed writes; a fresh login may be needed",
                loss.missed_reads,
                loss.missed_writes
            );
            self.reported_loss = loss;
            self.loss_warning_at = Some(Instant::now());
        }
        match self.capture.next_packet_timeout(Duration::from_millis(250)) {
            Ok(packet) => Ok(match frame::from_pktmon(&packet.payload) {
                Some(datagram) => Poll::Datagram(TimedDatagram {
                    direction: datagram.direction,
                    timestamp: chrono::Utc::now().timestamp(),
                    payload: datagram.payload,
                }),
                None => Poll::Idle,
            }),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Ok(Poll::Idle),
            Err(e) => Err(CaptureError::Backend(e.to_string())),
        }
    }
    fn finish(&mut self) -> Result<(), CaptureError> {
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

/// Parse a user-supplied anchor: unix seconds or RFC3339 / `YYYY-MM-DD HH:MM:SS` (local).
pub fn parse_anchor(s: &str) -> Result<i64, String> {
    if let Ok(unix) = s.parse::<i64>() {
        return Ok(unix);
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
        return Ok(dt.timestamp());
    }
    for fmt in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S"] {
        if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(s, fmt) {
            return match naive.and_local_timezone(chrono::Local) {
                chrono::LocalResult::Single(dt) => Ok(dt.timestamp()),
                _ => Err(format!("ambiguous local time: {s}")),
            };
        }
    }
    Err(format!(
        "cannot parse anchor time: {s} (use unix seconds, RFC3339, or YYYY-MM-DD HH:MM:SS)"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{ScriptedSource, datagrams, fixture};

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
        let source = ScriptedSource::new(datagrams(&fixture()).into_iter().map(Ok))
            .failing_finish("cleanup failure");
        let finished = source.finished();
        let mut recording = Recording::new(source, FullDisk { flushed: false });
        let error = recording.poll().err().expect("the write must fail");
        assert!(error.to_string().contains("write recording"), "{error}");
        let cleanup = recording.finish().unwrap_err();
        assert!(cleanup.to_string().contains("cleanup failure"), "{cleanup}");
        assert!(finished.get() && recording.writer.flushed);
    }

    #[test]
    fn parses_unix_anchor() {
        assert_eq!(parse_anchor("1700000000").unwrap(), 1_700_000_000);
    }

    #[test]
    fn parses_rfc3339_anchor() {
        let a = parse_anchor("2023-11-14T22:13:20Z").unwrap();
        assert_eq!(a, 1_700_000_000);
    }

    #[test]
    fn rejects_garbage_anchor() {
        assert!(parse_anchor("not-a-time").is_err());
    }
}
