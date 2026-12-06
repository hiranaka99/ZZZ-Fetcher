//! The capture loop of a run: feed datagrams to the pipeline until the run ends.
use super::CaptureEnd;
use crate::capture::{DatagramSource, Poll};
use crate::pipeline::{CaptureSnapshot, Pipeline};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// When a capture stops on its own.
pub(super) struct Limits {
    /// Zero means no timeout.
    pub timeout: Duration,
    /// How long to keep capturing once every inventory section has arrived.
    pub grace: Duration,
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
        limits: &Limits,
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

/// Feed `source` into `pipeline` until a limit, `stop` or a failure ends the
/// capture, then finish the source. `progress` receives a snapshot about four
/// times a second.
pub(super) fn capture(
    pipeline: &mut Pipeline,
    source: &mut dyn DatagramSource,
    limits: &Limits,
    stop: &AtomicBool,
    mut progress: impl FnMut(CaptureSnapshot),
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
        if stop.load(Ordering::Relaxed) {
            break CaptureEnd::Cancelled;
        }
        if let Some(reason) = policy.check(
            elapsed,
            pipeline.capture_session_number(),
            pipeline.complete(),
            limits,
        ) {
            break reason;
        }
        if elapsed.saturating_sub(progress_at) >= Duration::from_secs(5) {
            pipeline.log_diagnostics();
            progress_at = elapsed;
        }
        match source.poll() {
            Ok(Poll::Datagram(record)) => {
                pipeline.feed_datagram(record.direction, &record.payload, record.timestamp);
            }
            Ok(Poll::Idle) => {}
            Ok(Poll::Ended) => break CaptureEnd::SourceEnded,
            Err(error) => break CaptureEnd::Failed(error),
        }
    };
    progress(pipeline.snapshot());
    // Always finish the source, including after failures and cancellation.
    if let Err(error) = source.finish() {
        if matches!(end, CaptureEnd::Failed(_)) {
            tracing::warn!("capture cleanup also failed: {error}");
        } else {
            end = CaptureEnd::Failed(error);
        }
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grace_restarts_after_a_new_login_or_lost_completion() {
        let mut policy = StopPolicy::default();
        let limits = Limits {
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
    fn timeout_and_zero_grace_have_explicit_end_reasons() {
        let mut policy = StopPolicy::default();
        let limits = Limits {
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
}
