//! The tracing stack shared by the console tool and the desktop worker.
use std::fs::File;
use std::io;
use std::path::Path;
use tracing_subscriber::fmt::{self, MakeWriter};
use tracing_subscriber::prelude::*;

/// Open the diagnostic log for appending, creating it if needed.
pub fn open_log(path: &Path) -> io::Result<File> {
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
}

/// The time written at the start of each event.
#[derive(Clone, Copy)]
pub enum Clock {
    /// The full UTC timestamp, for saved logs and the console.
    Utc,
    /// Local hours, minutes and seconds, for a window that shows the same
    /// clock elsewhere.
    #[cfg_attr(not(windows), allow(dead_code))]
    LocalTime,
}

impl fmt::time::FormatTime for Clock {
    fn format_time(&self, writer: &mut fmt::format::Writer<'_>) -> std::fmt::Result {
        match self {
            Self::Utc => fmt::time::SystemTime.format_time(writer),
            Self::LocalTime => write!(writer, "{}", chrono::Local::now().format("%H:%M:%S")),
        }
    }
}

/// Plain-text events at `RUST_LOG` verbosity (default `info`), written to
/// both sinks with full UTC timestamps.
pub fn subscriber<A, B>(first: A, second: B) -> impl tracing::Subscriber + Send + Sync + 'static
where
    A: for<'a> MakeWriter<'a> + Send + Sync + 'static,
    B: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    timed(first, Clock::Utc, second, Clock::Utc)
}

/// The same events, with each sink writing the time its own way.
pub fn timed<A, B>(
    first: A,
    first_clock: Clock,
    second: B,
    second_clock: Clock,
) -> impl tracing::Subscriber + Send + Sync + 'static
where
    A: for<'a> MakeWriter<'a> + Send + Sync + 'static,
    B: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    let filter =
        tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into());
    tracing_subscriber::registry()
        .with(filter)
        .with(
            fmt::layer()
                .with_ansi(false)
                .with_target(false)
                .with_timer(first_clock)
                .with_writer(first),
        )
        .with(
            fmt::layer()
                .with_ansi(false)
                .with_target(false)
                .with_timer(second_clock)
                .with_writer(second),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Sink(Arc<Mutex<Vec<u8>>>);
    impl io::Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Sink {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    #[test]
    fn each_sink_writes_the_time_its_own_way() {
        let (saved, shown) = (Sink::default(), Sink::default());
        let (first, second) = (saved.clone(), shown.clone());
        let subscriber = timed(
            move || first.clone(),
            Clock::Utc,
            move || second.clone(),
            Clock::LocalTime,
        );
        tracing::subscriber::with_default(subscriber, || tracing::info!("Login received"));

        // Saved: the full UTC timestamp. Shown: the clock time, then the level.
        let saved = saved.text();
        assert!(
            saved.ends_with(
                "Z  INFO Login received
"
            ),
            "{saved:?}"
        );
        assert_eq!(saved.as_bytes()[10], b'T', "{saved:?}");
        let shown = shown.text();
        let (time, event) = shown.split_at(8);
        assert_eq!(
            event,
            "  INFO Login received
",
            "{shown:?}"
        );
        assert!(
            time.bytes().enumerate().all(|(index, byte)| match index {
                2 | 5 => byte == b':',
                _ => byte.is_ascii_digit(),
            }),
            "{shown:?}"
        );
    }
}
