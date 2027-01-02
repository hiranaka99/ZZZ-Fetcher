//! Tells the player about a newer version. Their browser downloads it, and
//! they replace the file themselves.
use super::Desktop;
use super::kit;
use super::theme::{self, CARD, HEADING, WARNING, helper_text, semibold_font};
use super::view::margin;
use crate::release::{self, Version};
use eframe::egui::{self, RichText};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

const INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
/// After a check that failed, such as before the network was up.
const RETRY: Duration = Duration::from_secs(60 * 60);

pub const INSTRUCTIONS: &str = "After downloading, close ZZZ-Fetcher and replace its file.";

type Answer = Result<Option<Version>, String>;

/// What the last check the player can see found.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum Found {
    #[default]
    Nothing,
    UpToDate,
    Newer(Version),
    Failed(String),
}

#[derive(Default)]
pub struct Updates {
    /// When the next automatic check is due; `None` in tests and previews,
    /// which never ask GitHub.
    due: Option<Instant>,
    checking: Option<Receiver<Answer>>,
    /// The player asked for the running check, so its failure is shown.
    asked: bool,
    pub found: Found,
}

impl Updates {
    /// Allow automatic checks, the first one right away.
    pub fn schedule(&mut self) {
        self.due = Some(Instant::now());
    }

    pub fn checking(&self) -> bool {
        self.checking.is_some()
    }

    /// Check because the player asked.
    pub fn ask(&mut self, ctx: &egui::Context) {
        self.asked = true;
        self.start(ctx, release::check);
    }

    fn start(&mut self, ctx: &egui::Context, check: impl FnOnce() -> Answer + Send + 'static) {
        if self.checking() {
            return;
        }
        let (send, receive) = mpsc::channel();
        let ctx = ctx.clone();
        let spawned = thread::Builder::new()
            .name("zzz-fetcher-update-check".into())
            .spawn(move || {
                // Nobody listens any more once the window has closed.
                let _ = send.send(check());
                ctx.request_repaint();
            });
        match spawned {
            Ok(_) => self.checking = Some(receive),
            Err(error) => self.settle(Err(format!("Cannot start the check: {error}"))),
        }
    }

    fn settle(&mut self, answer: Answer) {
        self.checking = None;
        let wait = if answer.is_ok() { INTERVAL } else { RETRY };
        if self.due.is_some() {
            self.due = Some(Instant::now() + wait);
        }
        let asked = std::mem::take(&mut self.asked);
        match answer {
            Ok(Some(version)) => self.found = Found::Newer(version),
            Ok(None) => self.found = Found::UpToDate,
            Err(error) if asked => self.found = Found::Failed(error),
            // An automatic check fails silently and keeps what is known.
            Err(_) => {}
        }
    }

    /// Take in a finished check, and start an automatic one when it is due.
    pub fn poll(&mut self, ctx: &egui::Context, automatic: bool) {
        self.poll_with(ctx, automatic, release::check);
    }

    fn poll_with(
        &mut self,
        ctx: &egui::Context,
        automatic: bool,
        check: impl FnOnce() -> Answer + Send + 'static,
    ) {
        if let Some(checking) = &self.checking {
            match checking.try_recv() {
                Ok(answer) => self.settle(answer),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.settle(Err("The check ended unexpectedly.".into()));
                }
            }
        }
        if automatic
            && !self.checking()
            && let Some(due) = self.due
        {
            let wait = due.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                self.start(ctx, check);
            } else {
                ctx.request_repaint_after(wait);
            }
        }
    }
}

impl Desktop {
    /// The newer version to announce, unless the player dismissed it.
    fn announced(&self) -> Option<Version> {
        match self.updates.found {
            Found::Newer(version)
                if self.settings.dismissed_update.as_deref()
                    != Some(version.to_string().as_str()) =>
            {
                Some(version)
            }
            _ => None,
        }
    }

    /// The band under the menu that announces a newer version. It waits for
    /// the player and never covers or stops a capture.
    pub(super) fn update_band(&mut self, ui: &mut egui::Ui, compact: bool) {
        let Some(version) = self.announced() else {
            return;
        };
        egui::Panel::top("update")
            .resizable(false)
            .show_separator_line(false)
            .frame(
                egui::Frame::NONE
                    .fill(CARD)
                    .inner_margin(egui::Margin::symmetric(margin(compact), 8)),
            )
            .show(ui, |ui| {
                egui::Sides::new().height(40.0).shrink_left().show(
                    ui,
                    |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("ZZZ-Fetcher {version} is available"))
                                        .font(semibold_font(15.0))
                                        .color(HEADING),
                                )
                                .truncate(),
                            );
                            ui.add(egui::Label::new(helper_text(INSTRUCTIONS)).truncate());
                        });
                    },
                    // Laid out from the right edge.
                    |ui| {
                        if kit::ghost(ui, |ui| ui.button(theme::action("Dismiss")))
                            .on_hover_text("Hides this version only.")
                            .clicked()
                        {
                            self.settings.dismissed_update = Some(version.to_string());
                        }
                        self.update_links(ui, version);
                    },
                );
            });
    }

    /// The download and the release notes, both opened in the browser.
    fn update_links(&mut self, ui: &mut egui::Ui, version: Version) {
        let mut links = [
            ("Download", version.download_url()),
            ("What's new", version.notes_url()),
        ];
        // Download stays on the left where buttons fill up from the right.
        if ui.layout().prefer_right_to_left() {
            links.reverse();
        }
        for (label, url) in links {
            let button = if label == "Download" {
                ui.button(theme::action(label))
            } else {
                kit::ghost(ui, |ui| ui.button(theme::action(label)))
            };
            if button.on_hover_text(&url).clicked()
                && let Err(error) = crate::platform::open_url(&url)
            {
                self.notice = Some(error);
            }
        }
    }

    /// This version, what the last check found, and a check on request.
    pub(super) fn update_settings(&mut self, ui: &mut egui::Ui) {
        let checking = self.updates.checking();
        let current = Version::current();
        let (status, failed) = match &self.updates.found {
            _ if checking => ("Checking for updates…".to_owned(), false),
            Found::Nothing => (format!("You have version {current}."), false),
            Found::UpToDate => (
                format!("You have version {current}. No update is available."),
                false,
            ),
            Found::Newer(version) => (
                format!(
                    "You have version {current}. Version {version} is available. {INSTRUCTIONS}"
                ),
                false,
            ),
            Found::Failed(error) => (format!("Couldn't check for updates. {error}"), true),
        };
        let mut text = helper_text(status);
        if failed {
            text = text.color(WARNING);
        }
        ui.add(egui::Label::new(text).wrap());
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    !checking,
                    egui::Button::new(theme::action("Check for updates")),
                )
                .clicked()
            {
                self.updates.ask(ui.ctx());
            }
            // The band has the same buttons until it is dismissed.
            if let Found::Newer(version) = self.updates.found
                && self.announced().is_none()
            {
                self.update_links(ui, version);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::tests::{desktop, wait_until};

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    /// Run one automatic check that gets `answer`.
    fn automatic(updates: &mut Updates, answer: Answer) {
        let ctx = egui::Context::default();
        updates.schedule();
        updates.poll_with(&ctx, true, move || answer);
        assert!(updates.checking());
        finish(updates, &ctx);
    }

    fn finish(updates: &mut Updates, ctx: &egui::Context) {
        wait_until("update check", || {
            updates.poll_with(ctx, true, || panic!("no second check is due"));
            !updates.checking()
        });
    }

    #[test]
    fn automatic_checks_run_only_when_allowed_and_due() {
        let ctx = egui::Context::default();
        let never = || -> Answer { panic!("must not check") };
        let mut updates = Updates::default();
        updates.poll_with(&ctx, true, never);
        assert!(!updates.checking());
        updates.schedule();
        updates.poll_with(&ctx, false, never);
        assert!(!updates.checking());

        automatic(&mut updates, Ok(Some(version("99.0.0"))));
        assert_eq!(updates.found, Found::Newer(version("99.0.0")));
        assert!(updates.due.unwrap() > Instant::now() + RETRY);
    }

    #[test]
    fn only_a_requested_check_shows_its_failure() {
        let mut updates = Updates::default();
        automatic(&mut updates, Err("offline".into()));
        assert_eq!(updates.found, Found::Nothing);
        assert!(updates.due.unwrap() <= Instant::now() + RETRY);

        let ctx = egui::Context::default();
        updates.asked = true;
        updates.start(&ctx, || Err("offline".into()));
        finish(&mut updates, &ctx);
        assert_eq!(updates.found, Found::Failed("offline".into()));
    }

    #[test]
    fn dismissing_hides_that_version_only() {
        let mut desktop = desktop(false);
        assert_eq!(desktop.announced(), None);
        desktop.updates.found = Found::Newer(version("98.0.0"));
        assert_eq!(desktop.announced(), Some(version("98.0.0")));
        desktop.settings.dismissed_update = Some("98.0.0".into());
        assert_eq!(desktop.announced(), None);
        desktop.updates.found = Found::Newer(version("99.0.0"));
        assert_eq!(desktop.announced(), Some(version("99.0.0")));
    }
}
