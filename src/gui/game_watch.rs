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
    use std::time::Instant;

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
        let deadline = Instant::now() + Duration::from_secs(5);
        while !watch.exited() {
            assert!(
                Instant::now() < deadline,
                "the watch never saw the game exit"
            );
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn exit_counts_only_after_the_game_was_seen_running() {
        let watch = scripted(vec![Ok(false), Ok(false), Ok(true), Ok(true)]);
        wait_for_exit(&watch);
    }

    #[test]
    fn a_game_that_never_ran_or_a_failed_check_is_not_an_exit() {
        let checks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = Arc::clone(&checks);
        let mut answers = vec![Ok(true), Err(io::Error::other("snapshot failed"))].into_iter();
        let flaky = GameWatch::spawn_with(
            &egui::Context::default(),
            Duration::from_millis(1),
            move || {
                counted.fetch_add(1, Ordering::Relaxed);
                answers.next().unwrap_or(Ok(true))
            },
        )
        .unwrap();
        let never = scripted(Vec::new());
        // Never "seen", so it keeps waiting; the flaky one keeps seeing the game.
        while checks.load(Ordering::Relaxed) < 20 {
            thread::sleep(Duration::from_millis(1));
        }
        assert!(!never.exited());
        assert!(!flaky.exited());
    }
}
