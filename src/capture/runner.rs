//! Live capture policy shared with deterministic test-only datagram sources.
use super::{CaptureError, DatagramSource, Poll};
use crate::pipeline::Pipeline;
use std::io::Write;
use std::time::{Duration, Instant};

#[derive(Debug)]
pub enum CaptureEnd {
    Completed,
    Cancelled,
    TimedOut,
    #[cfg(test)]
    EndOfInput,
    Failed(CaptureError),
}
pub struct LiveLimits {
    pub timeout: Duration,
    pub grace: Duration,
}
#[derive(Default)]
pub struct RunOptions {
    pub limits: Option<LiveLimits>,
}

#[derive(Default)]
struct StopPolicy {
    complete_since: Option<Duration>,
    capture_session: u64,
}
impl StopPolicy {
    fn check(
        &mut self,
        elapsed: Duration,
        capture_session: u64,
        complete: bool,
        limits: &LiveLimits,
    ) -> Option<CaptureEnd> {
        if self.capture_session != capture_session || !complete {
            self.complete_since = None;
            self.capture_session = capture_session;
        }
        if !limits.timeout.is_zero() && elapsed >= limits.timeout {
            return Some(CaptureEnd::TimedOut);
        }
        if complete {
            let since = *self.complete_since.get_or_insert(elapsed);
            if elapsed.saturating_sub(since) >= limits.grace {
                return Some(CaptureEnd::Completed);
            }
        }
        None
    }
}

/// Feed `source` into `pipeline` until a limit, cancellation or failure ends
/// the capture. `progress` receives a snapshot about four times a second.
pub fn run(
    pipeline: &mut Pipeline,
    source: &mut dyn DatagramSource,
    options: RunOptions,
    mut recording: Option<&mut dyn Write>,
    cancelled: impl Fn() -> bool,
    mut progress: impl FnMut(crate::pipeline::CaptureSnapshot),
) -> CaptureEnd {
    let started = Instant::now();
    let mut policy = StopPolicy::default();
    let mut progress_at = Duration::ZERO;
    let mut snapshot_at = Duration::ZERO;
    progress(pipeline.snapshot());
    let mut end = loop {
        let elapsed = started.elapsed();
        if elapsed.saturating_sub(snapshot_at) >= Duration::from_millis(250) {
            progress(pipeline.snapshot());
            snapshot_at = elapsed;
        }
        if cancelled() {
            break CaptureEnd::Cancelled;
        }
        if let Some(limits) = &options.limits
            && let Some(reason) = policy.check(
                elapsed,
                pipeline.capture_session_number(),
                pipeline.complete(),
                limits,
            )
        {
            break reason;
        }
        if elapsed.saturating_sub(progress_at) >= Duration::from_secs(5) {
            pipeline.log_diagnostics();
            progress_at = elapsed;
        }
        match source.poll() {
            Ok(Poll::Datagram(record)) => {
                if let Some(writer) = &mut recording {
                    let result = serde_json::to_writer(&mut **writer, &record)
                        .map_err(std::io::Error::other)
                        .and_then(|()| writeln!(writer));
                    if let Err(e) = result {
                        break CaptureEnd::Failed(CaptureError::io("write recording", e));
                    }
                }
                pipeline.feed_datagram(record.direction, &record.payload, record.timestamp);
            }
            Ok(Poll::Idle) => {}
            #[cfg(test)]
            Ok(Poll::End) => break CaptureEnd::EndOfInput,
            Err(error) => break CaptureEnd::Failed(error),
        }
    };
    progress(pipeline.snapshot());
    // Always finish the source, including recording failures and cancellation.
    let finished = source.finish();
    let flushed = recording.map_or(Ok(()), |writer| {
        writer
            .flush()
            .map_err(|e| CaptureError::io("flush recording", e))
    });
    for result in [finished, flushed] {
        if let Err(error) = result {
            if matches!(end, CaptureEnd::Failed(_)) {
                tracing::warn!("capture cleanup also failed: {error}");
            } else {
                end = CaptureEnd::Failed(error);
            }
        }
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::TimedDatagram;
    use crate::pipeline::CaptureSessionConfig;

    #[test]
    fn grace_restarts_after_a_new_login_or_lost_completion() {
        let mut policy = StopPolicy::default();
        let limits = LiveLimits {
            timeout: Duration::ZERO,
            grace: Duration::from_secs(5),
        };
        let sec = Duration::from_secs;
        assert!(policy.check(sec(0), 1, true, &limits).is_none());
        assert!(policy.check(sec(4), 2, true, &limits).is_none());
        assert!(policy.check(sec(6), 2, true, &limits).is_none());
        assert!(matches!(
            policy.check(sec(9), 2, true, &limits),
            Some(CaptureEnd::Completed)
        ));
        assert!(policy.check(sec(10), 2, false, &limits).is_none());
        assert!(policy.check(sec(12), 2, true, &limits).is_none());
    }

    #[test]
    fn timestamped_live_datagrams_preserve_fixture_login_time_and_full_export() {
        struct FixtureSource {
            packets: std::vec::IntoIter<TimedDatagram>,
        }
        impl DatagramSource for FixtureSource {
            fn poll(&mut self) -> Result<Poll, CaptureError> {
                Ok(self.packets.next().map_or(Poll::End, Poll::Datagram))
            }
        }
        let fixture = crate::testutil::fixture();
        let packets: Vec<_> = fixture
            .datagrams
            .into_iter()
            .map(|datagram| TimedDatagram {
                direction: datagram.direction,
                timestamp: fixture.anchor,
                payload: datagram.payload,
            })
            .collect();
        let mut source = FixtureSource {
            packets: packets.into_iter(),
        };
        let mut pipeline = Pipeline::new(CaptureSessionConfig::default());
        let mut snapshots = Vec::new();
        assert!(matches!(
            run(
                &mut pipeline,
                &mut source,
                RunOptions::default(),
                None,
                || false,
                |snapshot| snapshots.push(snapshot),
            ),
            CaptureEnd::EndOfInput
        ));
        assert!(pipeline.complete());
        assert_eq!(
            snapshots.first().unwrap().stage,
            crate::pipeline::CaptureStage::WaitingForTraffic
        );
        let final_snapshot = snapshots.last().unwrap();
        assert_eq!(
            final_snapshot.stage,
            crate::pipeline::CaptureStage::Complete
        );
        assert!(
            final_snapshot
                .sections
                .iter()
                .all(|(_, count)| *count == Some(1))
        );
        let (export, report) = crate::export::build_zood(
            pipeline.inventory(),
            crate::assets::IdMaps::get(),
            "fixture",
        );
        assert!(report.messages.is_empty());
        assert_eq!(serde_json::to_value(export).unwrap(), fixture.expected);
    }

    struct BrokenSource {
        finished: bool,
    }
    impl DatagramSource for BrokenSource {
        fn poll(&mut self) -> Result<Poll, CaptureError> {
            Err(CaptureError::Backend("disconnected".into()))
        }
        fn finish(&mut self) -> Result<(), CaptureError> {
            self.finished = true;
            Ok(())
        }
    }
    #[test]
    fn disconnect_is_a_failure_and_cancellation_still_finishes() {
        let mut source = BrokenSource { finished: false };
        let mut pipeline = Pipeline::new(CaptureSessionConfig::default());
        assert!(matches!(
            run(
                &mut pipeline,
                &mut source,
                RunOptions::default(),
                None,
                || false,
                |_| {},
            ),
            CaptureEnd::Failed(_)
        ));
        assert!(source.finished);
        source.finished = false;
        assert!(matches!(
            run(
                &mut pipeline,
                &mut source,
                RunOptions::default(),
                None,
                || true,
                |_| {},
            ),
            CaptureEnd::Cancelled
        ));
        assert!(source.finished);
    }

    #[test]
    fn timeout_and_zero_grace_have_explicit_end_reasons() {
        let mut policy = StopPolicy::default();
        let limits = LiveLimits {
            timeout: Duration::from_secs(3),
            grace: Duration::ZERO,
        };
        assert!(matches!(
            policy.check(Duration::from_secs(3), 1, false, &limits),
            Some(CaptureEnd::TimedOut)
        ));
        assert!(matches!(
            policy.check(Duration::ZERO, 1, true, &limits),
            Some(CaptureEnd::Completed)
        ));
    }

    #[test]
    fn recording_failure_finishes_source_and_flushes_without_masking_original_error() {
        struct Source {
            finished: bool,
        }
        impl DatagramSource for Source {
            fn poll(&mut self) -> Result<Poll, CaptureError> {
                Ok(Poll::Datagram(TimedDatagram {
                    direction: crate::frame::Direction::Incoming,
                    timestamp: 0,
                    payload: vec![],
                }))
            }
            fn finish(&mut self) -> Result<(), CaptureError> {
                self.finished = true;
                Err(CaptureError::Backend("cleanup failure".into()))
            }
        }
        struct Writer {
            flushed: bool,
        }
        impl Write for Writer {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("disk failure"))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                self.flushed = true;
                Ok(())
            }
        }
        let mut source = Source { finished: false };
        let mut writer = Writer { flushed: false };
        let end = run(
            &mut Pipeline::new(CaptureSessionConfig::default()),
            &mut source,
            RunOptions::default(),
            Some(&mut writer),
            || false,
            |_| {},
        );
        assert!(
            matches!(end, CaptureEnd::Failed(error) if error.to_string().contains("write recording"))
        );
        assert!(source.finished && writer.flushed);
    }
}
