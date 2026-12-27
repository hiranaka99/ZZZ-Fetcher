//! Notices when Zenless Zone Zero exits, for "Close ZZZ-Fetcher when the game closes".
use eframe::egui;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::thread;
use std::time::Duration;

/// The game client's executable, the same in every region.
pub const GAME_EXE: &str = "ZenlessZoneZero.exe";
const POLL_INTERVAL: Duration = Duration::from_secs(2);

/// Watches the game from its own thread, which ends when this is dropped.
pub struct GameWatch {
    exited: Arc<AtomicBool>,
}

impl GameWatch {
    pub fn spawn(ctx: &egui::Context) -> io::Result<Self> {
        Self::spawn_with(ctx, POLL_INTERVAL, || {
            crate::platform::process_running(GAME_EXE)
        })
    }

    /// Ask `running` every `interval` whether the game runs. A failed check
    /// tells nothing either way, so it never counts as the game exiting.
    fn spawn_with(
        ctx: &egui::Context,
        interval: Duration,
        mut running: impl FnMut() -> io::Result<bool> + Send + 'static,
    ) -> io::Result<Self> {
        let exited = Arc::new(AtomicBool::new(false));
        let watched: Weak<AtomicBool> = Arc::downgrade(&exited);
        let ctx = ctx.clone();
        thread::Builder::new()
            .name("zzz-fetcher-game-watch".into())
            .spawn(move || {
                let mut seen = false;
                // The window may be opened before the game: wait for it to
                // start, then for it to exit.
                while let Some(exited) = watched.upgrade() {
                    match running() {
                        Ok(true) => seen = true,
                        Ok(false) if seen => {
                            exited.store(true, Ordering::Release);
                            ctx.request_repaint();
                            return;
                        }
                        Ok(false) => {}
                        Err(error) => tracing::debug!("Cannot check for {GAME_EXE}: {error}"),
                    }
                    drop(exited);
                    thread::sleep(interval);
                }
            })?;
        Ok(Self { exited })
    }

    /// The game ran while the window was open and has since exited.
    pub fn exited(&self) -> bool {
        self.exited.load(Ordering::Acquire)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::gui::tests::{TIMEOUT, wait_until};
    use std::sync::mpsc;

    /// A watch fed `answers` in order, then "not running" forever.
    pub fn scripted(answers: Vec<io::Result<bool>>) -> GameWatch {
        let mut answers = answers.into_iter();
        GameWatch::spawn_with(
            &egui::Context::default(),
            Duration::from_millis(1),
            move || answers.next().unwrap_or(Ok(false)),
        )
        .unwrap()
    }

    pub fn wait_for_exit(watch: &GameWatch) {
        wait_until("game exit", || watch.exited());
    }

    #[test]
    fn exit_counts_only_after_the_game_was_seen_running() {
        let watch = scripted(vec![Ok(false), Ok(false), Ok(true), Ok(true)]);
        wait_for_exit(&watch);
    }

    #[test]
    fn a_game_that_never_ran_or_a_failed_check_is_not_an_exit() {
        for (answers, running) in [
            (vec![Ok(false), Ok(false)], false),
            (
                vec![Ok(true), Err(io::Error::other("snapshot failed"))],
                true,
            ),
        ] {
            let (checked, processed) = mpsc::channel();
            let mut checked = Some(checked);
            let mut answers = answers.into_iter();
            let watch = GameWatch::spawn_with(
                &egui::Context::default(),
                Duration::from_millis(1),
                move || {
                    if let Some(answer) = answers.next() {
                        return answer;
                    }
                    // Reaching the next check proves the watch handled the entire script.
                    if let Some(checked) = checked.take() {
                        checked.send(()).unwrap();
                    }
                    Ok(running)
                },
            )
            .unwrap();
            processed
                .recv_timeout(TIMEOUT)
                .expect("watch stopped before processing the script");
            assert!(!watch.exited());
        }
    }
}
