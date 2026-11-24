//! Where the worker's tracing output goes: a bounded queue to the transcript,
//! and a log file whose write errors are remembered instead of lost.
use eframe::egui;
use std::fs::File;
use std::io::{self, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use tracing::Level;
use tracing_subscriber::fmt::MakeWriter;

const MAX_EVENT_BYTES: usize = 64 * 1024;

pub struct LogEvent {
    pub text: String,
    pub level: Level,
}

/// Sends each event to the UI thread without ever blocking the capture: when
/// the queue is full the event is counted as dropped (the log file keeps it).
#[derive(Clone)]
pub struct UiLog {
    pub sender: mpsc::SyncSender<LogEvent>,
    pub dropped: Arc<AtomicUsize>,
    pub ctx: egui::Context,
}

/// Collects one formatted event and sends it when dropped.
pub struct EventWriter {
    sink: UiLog,
    bytes: Vec<u8>,
    level: Level,
    truncated: bool,
}

impl<'a> MakeWriter<'a> for UiLog {
    type Writer = EventWriter;
    fn make_writer(&'a self) -> Self::Writer {
        self.event(Level::INFO)
    }
    fn make_writer_for(&'a self, metadata: &tracing::Metadata<'_>) -> Self::Writer {
        self.event(*metadata.level())
    }
}

impl UiLog {
    fn event(&self, level: Level) -> EventWriter {
        EventWriter {
            sink: self.clone(),
            bytes: Vec::new(),
            level,
            truncated: false,
        }
    }
}

impl Write for EventWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let take = bytes
            .len()
            .min(MAX_EVENT_BYTES.saturating_sub(self.bytes.len()));
        self.bytes.extend_from_slice(&bytes[..take]);
        self.truncated |= take != bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for EventWriter {
    fn drop(&mut self) {
        if self.bytes.is_empty() {
            return;
        }
        let mut text = String::from_utf8_lossy(&self.bytes).into_owned();
        if self.truncated {
            text.push_str(
                "\nWARN Log event shortened in the view; full text is in the log file.\n",
            );
        }
        match self.sink.sender.try_send(LogEvent {
            text,
            level: self.level,
        }) {
            Ok(()) | Err(mpsc::TrySendError::Disconnected(_)) => {}
            Err(mpsc::TrySendError::Full(_)) => {
                self.sink.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
        self.sink.ctx.request_repaint();
    }
}

/// The session log file. tracing ignores writer errors, so the first one is
/// kept for the run's final report.
#[derive(Clone)]
pub struct FileLog(Arc<CheckedFile>);

struct CheckedFile {
    file: Mutex<File>,
    error: Mutex<Option<String>>,
}

pub struct FileWriter<'a> {
    file: MutexGuard<'a, File>,
    error: &'a Mutex<Option<String>>,
}

impl FileLog {
    pub fn new(file: File) -> Self {
        Self(Arc::new(CheckedFile {
            file: Mutex::new(file),
            error: Mutex::new(None),
        }))
    }

    /// Flush to disk and report the first error the log met, if any.
    pub fn finish(&self) -> Option<String> {
        let synced = lock(&self.0.file).sync_data();
        lock(&self.0.error)
            .clone()
            .or(synced.err().map(|e| e.to_string()))
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl<'a> MakeWriter<'a> for FileLog {
    type Writer = FileWriter<'a>;
    fn make_writer(&'a self) -> Self::Writer {
        FileWriter {
            file: lock(&self.0.file),
            error: &self.0.error,
        }
    }
}

impl FileWriter<'_> {
    fn remember<T>(&self, result: io::Result<T>) -> io::Result<T> {
        if let Err(e) = &result {
            lock(self.error).get_or_insert_with(|| e.to_string());
        }
        result
    }
}

impl Write for FileWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let result = self.file.write(bytes);
        self.remember(result)
    }
    fn flush(&mut self) -> io::Result<()> {
        let result = self.file.flush();
        self.remember(result)
    }
}
