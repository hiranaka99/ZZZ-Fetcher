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

/// Plain-text events at `RUST_LOG` verbosity (default `info`), written to
/// both sinks.
pub fn subscriber<A, B>(first: A, second: B) -> impl tracing::Subscriber + Send + Sync + 'static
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
                .with_writer(first),
        )
        .with(
            fmt::layer()
                .with_ansi(false)
                .with_target(false)
                .with_writer(second),
        )
}
