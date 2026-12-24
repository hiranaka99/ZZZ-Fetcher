//! The capture loop of a run: feed datagrams to the pipeline until the run ends.
use super::CaptureEnd;
use crate::capture::{DatagramSource, Poll};
use crate::inventory::{LiveEvent, LiveHealth, OutOfDateReason, update_advice};
use crate::live_server::LiveServer;
use crate::pipeline::{CaptureSnapshot, LiveSnapshot, Pipeline};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// When a capture stops on its own.
pub(super) struct Limits {
    /// Zero means no timeout.
    pub timeout: Duration,
    /// How long to keep capturing once every inventory section has arrived.
    pub grace: Duration,
    /// Disabled in Live Import mode so capture runs until explicitly stopped.
    pub auto_stop: bool,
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
        if !limits.auto_stop {
            return None;
        }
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

fn forward_live_events(pipeline: &mut Pipeline, live_server: Option<&LiveServer>) -> bool {
    let events = pipeline.drain_live_events();
    let had_events = !events.is_empty();
    if let Some(server) = live_server {
        for event in events {
            if let LiveEvent::StatusChanged {
                health:
                    LiveHealth::OutOfDate {
                        reason: OutOfDateReason::UnknownItems,
                        detail,
                        ..
                    },
                ..
            } = &event
            {
                tracing::warn!(
                    "Live Import needs an app update: {detail}. {}",
                    update_advice()
                );
            }
            server.publish(event);
        }
    }
    had_events
}

fn snapshot(pipeline: &Pipeline, live_server: Option<&LiveServer>) -> CaptureSnapshot {
    let mut snap = pipeline.snapshot();
    if let Some(server) = live_server {
        let status = server.status();
        snap.live = Some(LiveSnapshot {
            endpoint: status.endpoint,
            health: pipeline.live_health().clone(),
            active_origin: status.active_origin,
            standby_clients: status.standby_clients,
            capture_session: pipeline.capture_session_number(),
            published_seq: status.published_seq,
            has_backup_candidate: pipeline.last_good_inventory().is_some(),
        });
    }
    snap
}

/// Feed `source` into `pipeline` until a limit, `stop` or a failure ends the
/// capture, then finish the source. `progress` receives a snapshot about four
/// times a second (and whenever Live Import state changes).
pub(super) fn capture(
    pipeline: &mut Pipeline,
    source: &mut dyn DatagramSource,
    limits: &Limits,
    live_server: Option<&LiveServer>,
    stop: &AtomicBool,
    mut progress: impl FnMut(CaptureSnapshot),
) -> CaptureEnd {
    let started = Instant::now();
    let mut policy = StopPolicy::default();
    let mut progress_at = Duration::ZERO;
    let mut snapshot_at = Duration::ZERO;
    forward_live_events(pipeline, live_server);
    progress(snapshot(pipeline, live_server));
    let mut end = loop {
        let elapsed = started.elapsed();
        if elapsed.saturating_sub(snapshot_at) >= Duration::from_millis(250) {
            forward_live_events(pipeline, live_server);
            progress(snapshot(pipeline, live_server));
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
                if let Some(loss) = source.take_capture_loss() {
                    pipeline.note_capture_loss(loss);
                }
                if forward_live_events(pipeline, live_server) && live_server.is_some() {
                    progress(snapshot(pipeline, live_server));
                }
            }
            Ok(Poll::Idle) => {
                pipeline.poll_pending(Instant::now());
                if let Some(loss) = source.take_capture_loss() {
                    pipeline.note_capture_loss(loss);
                }
                if forward_live_events(pipeline, live_server) && live_server.is_some() {
                    progress(snapshot(pipeline, live_server));
                }
            }
            Ok(Poll::Ended) => {
                if let Some(loss) = source.take_capture_loss() {
                    pipeline.note_capture_loss(loss);
                }
                forward_live_events(pipeline, live_server);
                break CaptureEnd::SourceEnded;
            }
            Err(error) => {
                if let Some(loss) = source.take_capture_loss() {
                    pipeline.note_capture_loss(loss);
                }
                forward_live_events(pipeline, live_server);
                break CaptureEnd::Failed(error);
            }
        }
    };
    forward_live_events(pipeline, live_server);
    progress(snapshot(pipeline, live_server));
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
            auto_stop: true,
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
            auto_stop: true,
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
    fn continuous_mode_ignores_timeout_and_completion_auto_stop() {
        let mut policy = StopPolicy::default();
        let limits = Limits {
            timeout: Duration::from_secs(3),
            grace: Duration::ZERO,
            auto_stop: false,
        };
        assert!(
            policy
                .check(Duration::from_secs(10), 1, true, &limits)
                .is_none()
        );
        assert!(
            policy
                .check(Duration::from_secs(100), 2, false, &limits)
                .is_none()
        );
    }
}
