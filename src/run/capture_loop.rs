//! The capture loop of a run: feed datagrams to the pipeline until the run ends.
use super::CaptureEnd;
use crate::capture::{DatagramSource, Poll};
use crate::inventory::LiveEvent;
use crate::live_server::LiveServer;
use crate::pipeline::{CaptureSnapshot, LiveSnapshot, Pipeline};
use crate::pull_history::Collector;
use crate::update_notice;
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

/// Items change with every reward, so gather them for a moment before sending.
const ACCOUNT_DATA_DELAY: Duration = Duration::from_secs(3);

#[derive(Default)]
struct AccountDataFeed {
    sent: (u64, u64),
    changed_at: Option<Duration>,
}

impl AccountDataFeed {
    fn step(&mut self, elapsed: Duration, pipeline: &Pipeline, live_server: Option<&LiveServer>) {
        if pipeline.account_data_version() == self.sent {
            return;
        }
        let changed_at = *self.changed_at.get_or_insert(elapsed);
        if elapsed.saturating_sub(changed_at) >= ACCOUNT_DATA_DELAY {
            self.send(pipeline, live_server);
        }
    }

    fn send(&mut self, pipeline: &Pipeline, live_server: Option<&LiveServer>) {
        let version = pipeline.account_data_version();
        // Nothing has arrived since login while the revision is 0.
        let Some(server) = live_server.filter(|_| version != self.sent && version.1 > 0) else {
            return;
        };
        self.sent = version;
        self.changed_at = None;
        if let Some(data) = pipeline.export_account_data() {
            server.publish(LiveEvent::AccountData {
                capture_session: version.0,
                data: Box::new(data),
            });
        }
    }
}

fn forward_live_events(pipeline: &mut Pipeline, live_server: Option<&LiveServer>) -> bool {
    let Some(server) = live_server else {
        return false;
    };
    let events = pipeline.drain_live_events();
    let had_events = !events.is_empty();
    for event in events {
        if let LiveEvent::StatusChanged { health, .. } = &event
            && let Some(items) = health.unknown_items()
        {
            tracing::warn!("{}", update_notice::warning(items));
        }
        server.publish(event);
    }
    had_events
}

fn snapshot(
    pipeline: &Pipeline,
    live_server: Option<&LiveServer>,
    history: Option<&Collector>,
) -> CaptureSnapshot {
    let mut snap = pipeline.snapshot();
    snap.pull_history = history.map(Collector::status);
    snap.breakdown.pulls = history.and_then(Collector::ranks);
    if let (Some(server), Some(tracker)) = (live_server, pipeline.live_tracker()) {
        let status = server.status();
        snap.live = Some(LiveSnapshot {
            endpoint: status.endpoint,
            health: tracker.health().clone(),
            active_origin: status.active_origin,
            standby_clients: status.standby_clients,
            published_seq: status.published_seq,
            has_backup_candidate: tracker.backup_candidate().is_some(),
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
    mut history: Option<&mut Collector>,
    stop: &AtomicBool,
    mut progress: impl FnMut(CaptureSnapshot),
) -> CaptureEnd {
    let started = Instant::now();
    let mut policy = StopPolicy::default();
    let mut account_data = AccountDataFeed::default();
    let mut progress_at = Duration::ZERO;
    let mut snapshot_at = Duration::ZERO;
    progress(snapshot(pipeline, live_server, history.as_deref()));
    let mut end = loop {
        let elapsed = started.elapsed();
        if elapsed.saturating_sub(snapshot_at) >= Duration::from_millis(250) {
            progress(snapshot(pipeline, live_server, history.as_deref()));
            snapshot_at = elapsed;
        }
        if stop.load(Ordering::Relaxed) {
            break CaptureEnd::Cancelled;
        }
        if let Some(reason) = policy.check(
            elapsed,
            pipeline.capture_session_number(),
            pipeline.complete()
                && history
                    .as_ref()
                    .is_none_or(|history| history.status().settled()),
            limits,
        ) {
            break reason;
        }
        if elapsed.saturating_sub(progress_at) >= Duration::from_secs(5) {
            pipeline.log_diagnostics();
            progress_at = elapsed;
        }
        let finished = match source.poll() {
            Ok(Poll::Datagram(record)) => {
                pipeline.feed_datagram(record.direction, &record.payload, record.timestamp);
                None
            }
            Ok(Poll::Idle) => {
                pipeline.poll_pending(Instant::now());
                None
            }
            Ok(Poll::Ended) => Some(CaptureEnd::SourceEnded),
            Err(error) => Some(CaptureEnd::Failed(error)),
        };
        if let Some(loss) = source.take_capture_loss() {
            pipeline.note_capture_loss(loss);
        }
        if let Some(end) = finished {
            break end;
        }
        if let Some(history) = &mut history {
            history.step(pipeline);
        }
        account_data.step(elapsed, pipeline, live_server);
        if forward_live_events(pipeline, live_server) {
            progress(snapshot(pipeline, live_server, history.as_deref()));
        }
    };
    pipeline.finish_pending();
    forward_live_events(pipeline, live_server);
    account_data.send(pipeline, live_server);
    progress(snapshot(pipeline, live_server, history.as_deref()));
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
    fn a_file_capture_ends_once_the_requested_history_is_in() {
        use crate::pipeline::CaptureSessionConfig;
        use crate::pull_history::testutil::{HistoryServer, key_message};
        use crate::testutil::{ChannelSource, LiveSessionBuilder};

        let server = HistoryServer::start(|query| {
            let pulls = if query["real_gacha_type"] == "2" {
                3
            } else {
                0
            };
            HistoryServer::page(query, pulls)
        });
        let connection = crate::kcp::ConnectionId {
            conversation: 7,
            token: 9,
        };
        let mut game = LiveSessionBuilder::new(connection, "Europe", 0x1234, 1_766_000_000);
        let anchor = game.anchor;
        let datagram = |payload| crate::capture::TimedDatagram {
            direction: crate::frame::Direction::Incoming,
            timestamp: anchor,
            payload,
        };
        let (input, mut source) = ChannelSource::pair();
        for packet in game.complete_packets(Some(100), 10, 20) {
            input.send(datagram(packet)).unwrap();
        }
        let mut key = Some(datagram(key_message(&mut game, "webview_gacha", "a+b/c==")));

        let mut pipeline = Pipeline::new(CaptureSessionConfig::default(), false);
        pipeline.want_pull_history();
        let mut history = server.collector();
        let limits = Limits {
            timeout: Duration::from_secs(20),
            grace: Duration::ZERO,
            auto_stop: true,
        };
        let mut statuses = Vec::new();
        let mut ranks = None;
        let mut complete_snapshots = 0;
        let end = capture(
            &mut pipeline,
            &mut source,
            &limits,
            None,
            Some(&mut history),
            &AtomicBool::new(false),
            |snapshot| {
                // The gear alone must not end the capture: let it wait for a
                // while before the player opens Search History.
                complete_snapshots +=
                    usize::from(snapshot.stage == crate::pipeline::CaptureStage::Complete);
                if complete_snapshots == 2
                    && let Some(key) = key.take()
                {
                    input.send(key).unwrap();
                }
                statuses.push(snapshot.pull_history.unwrap());
                ranks = snapshot.breakdown.pulls;
            },
        );
        use crate::pull_history::Status;
        assert!(matches!(end, CaptureEnd::Completed), "{end:?}");
        assert_eq!(statuses[0], Status::Waiting);
        assert_eq!(statuses.last(), Some(&Status::Done { pulls: 3, new: 3 }));
        assert_eq!(ranks.map(|ranks| (ranks.a, ranks.total())), Some((3, 3)));
        let export = pipeline.export_account_data().unwrap();
        assert_eq!(export.pull_history.unwrap().pulls.len(), 3);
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
