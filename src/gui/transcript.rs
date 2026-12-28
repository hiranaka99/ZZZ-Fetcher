//! Player-facing events for the desktop log. Keep the detailed trace on disk.
use super::{
    board::{Stop, grouped},
    view,
};
use crate::inventory::LiveHealth;
use crate::pipeline::{CaptureSnapshot, CaptureStage};
use tracing::{Level, Metadata, info, warn};

/// Show progress, warnings and errors. The worker summarizes the raw result
/// separately so a failure only appears once, with the same advice as the board.
pub(super) fn visible(event: &Metadata<'_>) -> bool {
    event.target() == module_path!()
        || (*event.level() <= Level::WARN && event.name() != crate::logging::CAPTURE_RESULT)
}

/// Report transitions on the capture thread so a fast login can cross several
/// stages between frames without losing the individual arrivals.
pub(super) fn progress(previous: &CaptureSnapshot, current: &CaptureSnapshot) {
    if previous.stage == CaptureStage::Starting
        && matches!(
            current.stage,
            CaptureStage::WaitingForTraffic | CaptureStage::WaitingForLogin
        )
    {
        info!("Capture started. Log in to the game now.");
        if current.live.is_some() {
            info!("Open Settings → Live Import in Zenless Optimizer.");
        }
    }

    let new_login = current.capture_session != previous.capture_session;
    let arrived =
        |stop| view::reached(current, stop) && (new_login || !view::reached(previous, stop));
    if arrived(Stop::Login) {
        if previous.capture_session == 0 {
            info!("Login received. Keep the game open.");
        } else {
            info!("New login received. Collecting a fresh inventory.");
        }
    }
    if arrived(Stop::SessionKey) {
        info!("Session key ready. Reading your inventory.");
    }
    for (section, count) in current.sections.iter() {
        if let Some(count) = *count
            && arrived(Stop::Section(section))
        {
            info!("Received {} {}.", grouped(count), section.noun(count));
        }
    }

    let Some(live) = &current.live else {
        if current.stage == CaptureStage::Complete
            && (new_login || previous.stage != CaptureStage::Complete)
        {
            info!("All three inventory sections received.");
        }
        return;
    };
    let last = previous.live.as_ref();
    match (
        last.and_then(|s| s.active_origin.as_ref()),
        &live.active_origin,
    ) {
        (None, Some(_)) => info!("Zenless Optimizer connected."),
        (Some(_), None) => info!("Zenless Optimizer disconnected. Capture is still running."),
        (Some(old), Some(new)) if old != new => info!("Zenless Optimizer switched to {new}."),
        _ => {}
    }
    if !new_login
        && last.is_some_and(|s| {
            s.health == live.health && s.has_backup_candidate == live.has_backup_candidate
        })
    {
        return;
    }
    match &live.health {
        LiveHealth::Live if live.has_backup_candidate => {
            info!("Inventory ready for Live Import. Stop capture to save a backup.")
        }
        LiveHealth::Live => info!("Inventory is empty. There’s nothing to back up yet."),
        LiveHealth::UnverifiableAccount => {
            warn!("Account unverified. Turn off Live Import and export a JSON file.")
        }
        // The capture loop already reports unknown items with update advice.
        LiveHealth::OutOfDate { .. } if live.health.unknown_items().is_none() => {
            warn!("Live Import is out of date. Log in to the game again to refresh it.");
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::PerSection;
    use crate::logging::{self, Clock};
    use crate::pipeline::LiveSnapshot;
    use crate::testutil::LogSink;
    use tracing_subscriber::fmt::writer::MakeWriterExt;

    fn logs(run: impl FnOnce()) -> (String, String) {
        let (file, window) = (LogSink::default(), LogSink::default());
        let (first, second) = (file.clone(), window.clone());
        let subscriber = logging::timed(
            move || first.clone(),
            Clock::Utc,
            (move || second.clone()).with_filter(visible),
            Clock::LocalTime,
        );
        tracing::subscriber::with_default(subscriber, run);
        (file.text(), window.text())
    }

    #[test]
    fn the_window_reports_arrivals_once_per_login_and_keeps_warnings() {
        let waiting = CaptureSnapshot {
            stage: CaptureStage::WaitingForLogin,
            ..Default::default()
        };
        let full = CaptureSnapshot {
            capture_session: 1,
            stage: CaptureStage::Complete,
            sections: PerSection {
                discs: Some(1234),
                agents: Some(1),
                wengines: Some(0),
            },
            live: None,
        };
        let (file, window) = logs(|| {
            progress(&CaptureSnapshot::default(), &waiting);
            info!("KCP: diagnostic counters");
            progress(&waiting, &full);
            progress(&full, &full);
            progress(
                &full,
                &CaptureSnapshot {
                    capture_session: 2,
                    ..full.clone()
                },
            );
            warn!("item skipped");
            tracing::error!(name: logging::CAPTURE_RESULT, "raw failure");
        });
        assert!(file.contains("diagnostic counters") && file.contains("raw failure"));
        assert!(!window.contains("diagnostic counters") && !window.contains("raw failure"));
        assert!(window.contains("WARN item skipped"));
        assert_eq!(window.matches("Log in to the game now").count(), 1);
        assert_eq!(window.matches("New login received").count(), 1);
        for text in [
            "Session key ready",
            "Received 1,234 Drive Discs.",
            "Received 1 Agent.",
            "Received 0 W-Engines.",
        ] {
            assert_eq!(window.matches(text).count(), 2, "{window}");
        }
    }

    #[test]
    fn live_import_reports_connection_changes_without_repeating_readiness() {
        let ready = CaptureSnapshot {
            stage: CaptureStage::Complete,
            capture_session: 1,
            live: Some(LiveSnapshot {
                endpoint: String::new(),
                health: LiveHealth::Live,
                active_origin: Some("https://example.org".into()),
                standby_clients: 0,
                published_seq: 1,
                has_backup_candidate: true,
            }),
            ..Default::default()
        };
        let mut disconnected = ready.clone();
        let live = disconnected.live.as_mut().unwrap();
        live.active_origin = None;
        live.published_seq += 1;
        let (_, window) = logs(|| {
            progress(&CaptureSnapshot::default(), &ready);
            progress(&ready, &disconnected);
        });
        assert!(window.contains("Optimizer connected."));
        assert!(window.contains("Optimizer disconnected. Capture is still running."));
        assert_eq!(window.matches("Inventory ready").count(), 1);
    }
}
