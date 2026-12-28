//! A job on its own thread, observed by the UI without ever blocking a frame.
use super::log_sink::{FileLog, LogEvent, UiLog};
use super::transcript;
use crate::pipeline::CaptureSnapshot;
use crate::run::{self, Options, RunError, RunReport};
use eframe::egui;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tracing_subscriber::fmt::writer::MakeWriterExt;

const LOG_CHANNEL_SIZE: usize = 512;
/// Longest a single frame spends moving log events into the transcript.
const DRAIN_BUDGET: Duration = Duration::from_millis(8);

/// How a job ended. `result` carries the message for the status line.
pub struct Completion {
    pub result: Result<RunReport, String>,
    pub log_error: Option<String>,
}

/// A job's side of the connection to the UI.
pub struct Job {
    pub stop: Arc<AtomicBool>,
    pub log: UiLog,
    pub progress: Arc<Mutex<CaptureSnapshot>>,
}

pub struct Worker {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<Completion>,
    logs: mpsc::Receiver<LogEvent>,
    dropped: Arc<AtomicUsize>,
    progress: Arc<Mutex<CaptureSnapshot>>,
    started: Instant,
    ctx: egui::Context,
}

impl Worker {
    pub fn spawn(
        ctx: &egui::Context,
        job: impl FnOnce(Job) -> Completion + Send + 'static,
    ) -> io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicUsize::new(0));
        let progress = Arc::new(Mutex::new(CaptureSnapshot::default()));
        let (sender, logs) = mpsc::sync_channel(LOG_CHANNEL_SIZE);
        let connection = Job {
            stop: stop.clone(),
            log: UiLog {
                sender,
                dropped: dropped.clone(),
                ctx: ctx.clone(),
            },
            progress: progress.clone(),
        };
        let repaint = ctx.clone();
        let thread = thread::Builder::new()
            .name("zzz-fetcher-session".into())
            .spawn(move || {
                let completion = job(connection);
                repaint.request_repaint();
                completion
            })?;
        Ok(Self {
            stop,
            thread,
            logs,
            dropped,
            progress,
            started: Instant::now(),
            ctx: ctx.clone(),
        })
    }

    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
    pub fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }
    /// Sample progress after checking for completion so the last frame
    /// includes any update the job made just before returning.
    pub fn poll(&mut self, deliver: impl FnMut(LogEvent)) -> (bool, CaptureSnapshot) {
        let ended = self.drain(deliver);
        let progress = self
            .progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        (ended, progress)
    }

    /// Deliver a bounded batch of log events, so a busy job cannot stall a
    /// frame. Returns `true` once the job has ended and its last event has
    /// been delivered: the worker can then be joined without waiting.
    fn drain(&mut self, mut deliver: impl FnMut(LogEvent)) -> bool {
        // Read this first. A job sends every event before it ends, so a queue
        // found empty after this point has nothing more to come.
        let ended = self.thread.is_finished();
        let started = Instant::now();
        for _ in 0..LOG_CHANNEL_SIZE {
            match self.logs.try_recv() {
                Ok(event) => deliver(event),
                Err(_) => return ended,
            }
            if started.elapsed() >= DRAIN_BUDGET {
                break;
            }
        }
        self.ctx.request_repaint();
        false
    }

    /// Events lost to a full queue since the last call.
    pub fn take_dropped(&self) -> usize {
        self.dropped.swap(0, Ordering::Relaxed)
    }

    /// Wait for the job and take its result. Immediate once `poll` reported completion.
    pub fn join(self) -> Completion {
        self.thread.join().unwrap_or_else(|panic| Completion {
            result: Err(panic_message(panic)),
            log_error: None,
        })
    }
}

/// The job behind "Start capture": one run with its own log file and
/// tracing subscriber.
pub fn capture(options: Options, run_number: usize) -> impl FnOnce(Job) -> Completion + Send {
    move |job| {
        let Job {
            stop,
            log,
            progress,
        } = job;
        let file = match crate::logging::open_log(&options.log) {
            Ok(file) => FileLog::new(file),
            Err(e) => {
                return Completion {
                    result: Err(format!(
                        "Couldn’t open the log file. Choose a writable folder in More settings. {e}"
                    )),
                    log_error: None,
                };
            }
        };
        // The file keeps full UTC timestamps; the window shows the local
        // time the board's clock and arrival times use.
        let subscriber = crate::logging::timed(
            file.clone(),
            crate::logging::Clock::Utc,
            log.with_filter(transcript::visible),
            crate::logging::Clock::LocalTime,
        );
        let result = tracing::subscriber::with_default(subscriber, || {
            tracing::info!(
                "Capture {run_number} started · {} {} · {}",
                crate::APP_NAME,
                env!("CARGO_PKG_VERSION"),
                chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
            );
            tracing::info!(
                "Log: {}; export: {}",
                options.log.display(),
                options.out.display()
            );
            let mut last = CaptureSnapshot::default();
            // Caught here, while the subscriber is installed, so that a panic
            // reaches the log file and not only the window.
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run::run(
                    &options,
                    crate::capture::LiveSource::open,
                    &stop,
                    |snapshot| {
                        if snapshot != last {
                            transcript::progress(&last, &snapshot);
                            *progress.lock().unwrap_or_else(|e| e.into_inner()) = snapshot.clone();
                            last = snapshot;
                        }
                    },
                )
            }));
            match outcome {
                Ok(Ok(report)) => {
                    tracing::info!(
                        "Capture {run_number} finished: {}; live_import={}, complete={}, cancelled={}; saved {}",
                        report.exported,
                        report.live_import,
                        report.complete,
                        report.cancelled(),
                        report.out.display()
                    );
                    Ok(report)
                }
                Ok(Err(error)) => {
                    tracing::error!(name: crate::logging::CAPTURE_RESULT, "Capture {run_number} failed: {error}");
                    Err(summary(&error, &last))
                }
                Err(panic) => {
                    let message = panic_message(panic);
                    tracing::error!(name: crate::logging::CAPTURE_RESULT, "Capture {run_number} failed: {message}");
                    Err(message)
                }
            }
        });
        Completion {
            result,
            log_error: file.finish(),
        }
    }
}

/// The board and transcript share one explanation. The file keeps the full error.
pub fn summary(error: &RunError, last: &CaptureSnapshot) -> String {
    match error {
        RunError::NothingCaptured if last.capture_session == 0 => {
            "Couldn’t read the login. Start capture at the login screen, then log in.".into()
        }
        RunError::NothingCaptured if last.stage == crate::pipeline::CaptureStage::RecoveringKey => {
            "No session key. Return to the login screen, start a new capture, then log in again."
                .into()
        }
        RunError::NothingCaptured => "No items to export. No JSON file was saved.".into(),
        RunError::NoValidBackup(_) if last.capture_session == 0 => {
            "No login received. Start capture before logging in to save a backup.".into()
        }
        RunError::Save { source, .. } => {
            format!("Couldn’t save the JSON file. Choose a writable folder and try again. {source}")
        }
        RunError::Recording { source, .. } => {
            format!("Couldn’t start recording. Choose a new file or turn off recording. {source}")
        }
        RunError::Start(error) => format!("Couldn’t start capture. {error}"),
        RunError::Interrupted(error) => {
            format!("Capture stopped before any inventory arrived. {error}")
        }
        other => other.to_string(),
    }
}

fn panic_message(panic: Box<dyn std::any::Any + Send>) -> String {
    let text = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or("unknown panic payload");
    format!("Worker panicked: {text}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::tests::{TIMEOUT, wait_until};
    use std::io::Write;
    use tracing_subscriber::fmt::MakeWriter;

    fn finished(message: &str) -> Completion {
        Completion {
            result: Err(message.into()),
            log_error: None,
        }
    }

    /// Drive the worker the way the UI does, one frame at a time.
    fn drain_to_end(worker: &mut Worker) -> Vec<String> {
        let mut seen = Vec::new();
        wait_until("worker completion", || {
            worker.poll(|event| seen.push(event.text)).0
        });
        seen
    }

    #[test]
    fn failed_export_advice_depends_on_how_far_login_got() {
        let mut progress = CaptureSnapshot::default();
        assert!(summary(&RunError::NothingCaptured, &progress).contains("login screen"));
        progress.capture_session = 1;
        progress.stage = crate::pipeline::CaptureStage::RecoveringKey;
        assert!(summary(&RunError::NothingCaptured, &progress).contains("No session key"));
        progress.stage = crate::pipeline::CaptureStage::Complete;
        assert!(summary(&RunError::NothingCaptured, &progress).contains("No items"));
    }

    #[test]
    fn progress_includes_the_last_update_during_log_delivery() {
        let (logged, ready) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let (published, updated) = mpsc::channel();
        let mut worker = Worker::spawn(&egui::Context::default(), move |job| {
            write!(job.log.make_writer(), "last event").unwrap();
            logged.send(()).unwrap();
            resume.recv_timeout(TIMEOUT).unwrap();
            job.progress.lock().unwrap().capture_session = 2;
            published.send(()).unwrap();
            finished("done")
        })
        .unwrap();
        ready.recv_timeout(TIMEOUT).unwrap();
        let (_, progress) = worker.poll(|_| {
            release.send(()).unwrap();
            updated.recv_timeout(TIMEOUT).unwrap();
        });
        assert_eq!(progress.capture_session, 2);
        assert!(drain_to_end(&mut worker).is_empty());
        assert_eq!(worker.join().result.unwrap_err(), "done");
    }

    #[test]
    fn every_event_is_delivered_in_order_before_the_result() {
        let events = LOG_CHANNEL_SIZE / 2;
        let mut worker = Worker::spawn(&egui::Context::default(), move |job| {
            for n in 0..events {
                write!(job.log.make_writer(), "event {n}").unwrap();
            }
            finished("done")
        })
        .unwrap();
        let seen = drain_to_end(&mut worker);
        let expected: Vec<_> = (0..events).map(|n| format!("event {n}")).collect();
        assert_eq!(seen, expected);
        assert_eq!(worker.take_dropped(), 0);
        assert_eq!(worker.join().result.unwrap_err(), "done");
    }

    #[test]
    fn a_full_queue_counts_what_the_view_missed() {
        let (full, ready) = mpsc::channel();
        let mut worker = Worker::spawn(&egui::Context::default(), move |job| {
            for n in 0..LOG_CHANNEL_SIZE + 3 {
                write!(job.log.make_writer(), "event {n}").unwrap();
            }
            // Hold the queue full until the UI has seen it that way.
            full.send(()).unwrap();
            wait_until("Stop", || job.stop.load(Ordering::Relaxed));
            finished("done")
        })
        .unwrap();
        ready.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(worker.take_dropped(), 3);
        assert!(!worker.stopping());
        worker.request_stop();
        assert_eq!(drain_to_end(&mut worker).len(), LOG_CHANNEL_SIZE);
    }

    #[test]
    fn a_panicking_job_ends_with_a_message_instead_of_hanging() {
        let mut worker =
            Worker::spawn(&egui::Context::default(), |_| panic!("synthetic failure")).unwrap();
        assert!(drain_to_end(&mut worker).is_empty());
        assert_eq!(
            worker.join().result.unwrap_err(),
            "Worker panicked: synthetic failure"
        );
    }
}
