//! Developer-only renderer previews. No game traffic or account export is used.
use super::board::Stop;
use super::theme::{MUTED, TEXT, WARNING};
use super::updates::{Found, Updates};
use super::worker::{self, Completion, Worker};
use super::{Arrival, Desktop, MIN_WINDOW_SIZE, Page, Run};
use crate::export::{Breakdown, RarityCounts, UnknownItem, UnknownItems};
use crate::inventory::{LiveHealth, OutOfDateReason, PerSection, Section};
use crate::pipeline::{CaptureSnapshot, CaptureStage, LiveSnapshot};
use crate::pull_history::Status;
use crate::release::Version;
use crate::run::{CaptureEnd, RunError, RunReport};
use crate::update_notice;
use chrono::{DateTime, Local, TimeZone as _};
use eframe::egui;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::sync::atomic::Ordering;
use std::time::Duration;

pub fn window_size() -> Option<[f32; 2]> {
    let value = std::env::var("ZZZ_FETCHER_REVIEW_SIZE").ok()?;
    let (width, height) = value.split_once('x')?;
    let (width, height) = (width.parse::<f32>().ok()?, height.parse::<f32>().ok()?);
    (width.is_finite() && height.is_finite()).then(|| {
        [
            width.max(MIN_WINDOW_SIZE[0]),
            height.max(MIN_WINDOW_SIZE[1]),
        ]
    })
}

pub fn capture_when_settled(ctx: &egui::Context) {
    let Some(path) = std::env::var_os("ZZZ_FETCHER_REVIEW_IMAGE") else {
        return;
    };
    ctx.request_repaint();
    if ctx.cumulative_frame_nr() == 12 {
        ctx.request_screenshot(move |image| {
            let file = File::create_new(path).expect("create renderer preview");
            write_png(BufWriter::new(file), &image).expect("write renderer preview");
            std::process::exit(0);
        });
    }
}

/// Play the input named by `ZZZ_FETCHER_REVIEW_INPUT`: "x,y" clicks there, and
/// "tab N" moves the keyboard focus N times.
pub fn play_input(ctx: &egui::Context, input: &mut egui::RawInput) {
    let Ok(wanted) = std::env::var("ZZZ_FETCHER_REVIEW_INPUT") else {
        return;
    };
    let frame = ctx.cumulative_frame_nr();
    if let Some(times) = wanted.strip_prefix("tab ") {
        if times
            .parse::<u64>()
            .is_ok_and(|times| (2..2 + times).contains(&frame))
        {
            input.events.push(egui::Event::Key {
                key: egui::Key::Tab,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
        }
    } else if let Some((x, y)) = wanted.split_once(',')
        && let (Ok(x), Ok(y)) = (x.parse(), y.parse())
    {
        let pos = egui::pos2(x, y);
        input.events.push(egui::Event::PointerMoved(pos));
        if frame == 3 || frame == 4 {
            input.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: frame == 3,
                modifiers: egui::Modifiers::NONE,
            });
        }
    }
}

fn write_png(output: impl Write, image: &egui::ColorImage) -> Result<(), png::EncodingError> {
    let width = u32::try_from(image.width()).expect("preview width fits PNG");
    let height = u32::try_from(image.height()).expect("preview height fits PNG");
    let mut encoder = png::Encoder::new(output, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    let mut rgb = Vec::with_capacity(image.pixels().len() * 3);
    for pixel in image.pixels() {
        rgb.extend_from_slice(&[pixel.r(), pixel.g(), pixel.b()]);
    }
    writer.write_image_data(&rgb)?;
    writer.finish()
}

/// A plausible mid-sized account. Every figure here is invented.
const INVENTORY: PerSection<usize> = PerSection {
    discs: 912,
    agents: 34,
    wengines: 118,
};
const BREAKDOWN: Breakdown = Breakdown {
    discs: Some(RarityCounts {
        s: 412,
        a: 380,
        b: 120,
    }),
    wengines: Some(RarityCounts {
        s: 21,
        a: 64,
        b: 33,
    }),
    agents_at_max_level: 12,
    pulls: Some(RarityCounts {
        s: 26,
        a: 173,
        b: 1247,
    }),
};

/// Events in the form the window's log really shows them.
const TRANSCRIPT: [&str; 9] = [
    "Synthetic UI preview — no game capture was started.",
    "Capture 3 · 2026-11-25 21:01:52",
    "21:01:52  INFO Capture started. Log in to the game now.",
    "21:02:30  INFO Login received. Keep the game open.",
    "21:02:31  INFO Session key ready. Reading your inventory.",
    "21:03:12  INFO Received 912 Drive Discs.",
    "21:04:07  INFO Received 118 W-Engines.",
    "21:05:02  INFO Received 34 Agents.",
    "21:05:02  INFO All three inventory sections received.",
];

/// A minute of the invented evening the previews are set in.
fn evening(minute: u32) -> DateTime<Local> {
    Local
        .with_ymd_and_hms(2026, 11, 25, 21, minute, 0)
        .single()
        .expect("a valid local time")
}

/// The minute each stage arrives in the invented run.
fn arrival_minute(stop: Stop) -> u32 {
    match stop {
        Stop::Login | Stop::SessionKey => 2,
        Stop::Section(Section::Discs) => 3,
        Stop::Section(Section::Wengines) => 4,
        Stop::Section(Section::Agents) | Stop::Pulls | Stop::Export => 5,
    }
}

/// Put the window into the state named by `ZZZ_FETCHER_REVIEW_STATE`.
pub fn prepare(mut desktop: Desktop, ctx: &egui::Context) -> Desktop {
    let Ok(state) = std::env::var("ZZZ_FETCHER_REVIEW_STATE") else {
        return desktop;
    };
    if let Ok(zoom) = std::env::var("ZZZ_FETCHER_REVIEW_ZOOM")
        && let Ok(zoom) = zoom.parse::<f32>()
        && (0.75..=2.0).contains(&zoom)
    {
        ctx.set_zoom_factor(zoom);
    }
    // Previews never start a real capture.
    desktop.start_pending = false;
    // Nor do they ask GitHub.
    desktop.updates = Updates::default();
    // Previews never read or write the real first-run marker.
    desktop.guide_read = true;
    desktop.page = if state == "first-run" {
        Page::Guide
    } else {
        Page::Capture
    };
    desktop.frozen_clock = Some(evening(5));
    let ran = |desktop: &mut Desktop, lines: usize| {
        desktop.run_number = 3;
        desktop.elapsed = Duration::from_secs(161);
        for line in &TRANSCRIPT[..lines] {
            desktop.log.push(
                (*line).to_owned(),
                if line.starts_with("Capture ") {
                    MUTED
                } else {
                    TEXT
                },
            );
        }
    };
    // Bring the board to `progress`, with every reached stage already settled.
    let reached = |desktop: &mut Desktop, progress: CaptureSnapshot| {
        for stop in Stop::ALL {
            if super::view::reached(&progress, stop) {
                desktop.arrivals[stop.index()] = Some(Arrival {
                    at: evening(arrival_minute(stop)),
                    lit: None,
                });
            }
        }
        desktop.progress = progress;
    };
    let active = |desktop: &mut Desktop, progress: CaptureSnapshot| {
        let waiting = Worker::spawn(ctx, move |job| {
            *job.progress.lock().unwrap() = progress;
            while !job.stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(10));
            }
            Completion {
                result: Err("Synthetic preview stopped.".into()),
                log_error: None,
            }
        });
        desktop.run = Run::Active(waiting.expect("start preview worker"));
    };
    match state.as_str() {
        "success" | "notes" | "partial" => {
            let partial = state == "partial";
            ran(&mut desktop, if partial { 7 } else { TRANSCRIPT.len() });
            let mut sections = INVENTORY.map(Some);
            let mut exported = INVENTORY;
            if partial {
                sections.agents = None;
                exported.agents = 0;
            }
            if state == "notes" {
                exported.discs -= 1;
            }
            reached(
                &mut desktop,
                CaptureSnapshot {
                    capture_session: 1,
                    stage: if partial {
                        CaptureStage::CollectingInventory
                    } else {
                        CaptureStage::Complete
                    },
                    sections,
                    live: None,
                    ..CaptureSnapshot::default()
                },
            );
            desktop.arrivals[Stop::Export.index()] = Some(Arrival {
                at: evening(arrival_minute(Stop::Export)),
                lit: None,
            });
            if state == "notes" {
                desktop.log.push(
                    "21:05:07  WARN Drive Disc 123 skipped: unknown set".into(),
                    WARNING,
                );
            }
            let report = RunReport {
                out: desktop.cwd.join("example-export.json"),
                exported,
                breakdown: Breakdown {
                    discs: BREAKDOWN.discs.map(|discs| RarityCounts {
                        s: discs.s + exported.discs - INVENTORY.discs,
                        ..discs
                    }),
                    agents_at_max_level: if partial {
                        0
                    } else {
                        BREAKDOWN.agents_at_max_level
                    },
                    ..BREAKDOWN
                },
                skipped: usize::from(state == "notes"),
                complete: !partial,
                live_import: false,
                end: if partial {
                    CaptureEnd::Cancelled
                } else {
                    CaptureEnd::Completed
                },
            };
            desktop.log.saved("21:05:07", &report, &desktop.progress);
            desktop.run = Run::Saved(report);
        }
        "error" => {
            ran(&mut desktop, 3);
            desktop.progress.stage = CaptureStage::WaitingForLogin;
            desktop.run = desktop.failed(worker::summary(
                &RunError::NothingCaptured,
                &desktop.progress,
            ));
        }
        "login" => {
            ran(&mut desktop, 3);
            let progress = CaptureSnapshot {
                stage: CaptureStage::WaitingForLogin,
                ..CaptureSnapshot::default()
            };
            reached(&mut desktop, progress.clone());
            active(&mut desktop, progress);
        }
        "capturing" | "arriving" => {
            ran(&mut desktop, 7);
            let progress = CaptureSnapshot {
                capture_session: 1,
                stage: CaptureStage::CollectingInventory,
                sections: PerSection {
                    agents: None,
                    ..INVENTORY.map(Some)
                },
                breakdown: BREAKDOWN,
                live: None,
                ..CaptureSnapshot::default()
            };
            reached(&mut desktop, progress.clone());
            if state == "arriving"
                && let Some(arrival) =
                    &mut desktop.arrivals[Stop::Section(Section::Wengines).index()]
            {
                // The row that has just come in, still settling.
                arrival.lit = Some(0.0);
            }
            active(&mut desktop, progress);
        }
        // The longest advice: several unknown items, with and without a
        // backup from earlier in the same login.
        "unknown-items" | "unknown-items-playing" | "unknown-items-stopped" => {
            ran(&mut desktop, 9);
            let items = UnknownItems::new((0..7).map(|n| UnknownItem::Wengine(14167 + n)))
                .expect("seven items");
            let stop_message = update_notice::no_backup(&items);
            let progress = CaptureSnapshot {
                capture_session: 1,
                stage: CaptureStage::Complete,
                sections: INVENTORY.map(Some),
                breakdown: BREAKDOWN,
                live: Some(LiveSnapshot {
                    endpoint: "ws://127.0.0.1:23314/ws".into(),
                    health: LiveHealth::OutOfDate {
                        detail: update_notice::cause(&items),
                        reason: OutOfDateReason::UnknownItems(items),
                    },
                    active_origin: Some("https://hiranaka99.github.io".into()),
                    standby_clients: 0,
                    published_seq: 0,
                    has_backup_candidate: state == "unknown-items-playing",
                }),
                ..CaptureSnapshot::default()
            };
            desktop.settings.options.live_import = true;
            desktop.run_live_import = true;
            reached(&mut desktop, progress.clone());
            if state == "unknown-items-stopped" {
                desktop.run = desktop.failed(stop_message);
            } else {
                active(&mut desktop, progress);
            }
        }
        // The gear is in and the capture waits for the player.
        "pull-history" => {
            ran(&mut desktop, 9);
            desktop.run_pull_history = true;
            let progress = CaptureSnapshot {
                capture_session: 1,
                stage: CaptureStage::Complete,
                sections: INVENTORY.map(Some),
                breakdown: BREAKDOWN,
                live: None,
                pull_history: Some(Status::Waiting),
            };
            reached(&mut desktop, progress.clone());
            active(&mut desktop, progress);
        }
        "live" | "live-waiting" => {
            ran(&mut desktop, 9);
            let pull_history = if state == "live" {
                for line in [
                    "21:05:41  INFO Received 1,446 pulls.",
                    "21:14:20  INFO Hugo: Lv. 1 → 10",
                    "21:15:02  INFO Hugo equipped Myriad Eclipse and 6 Drive Discs",
                    "21:16:37  INFO Woodpecker Electro [4]: Lv. 0 → 3",
                    "21:18:09  INFO Removed Drive Discs: 14 (A 5, B 9)",
                ] {
                    desktop.log.push(line.into(), TEXT);
                }
                Status::Done {
                    pulls: 1446,
                    new: 1446,
                }
            } else {
                Status::Waiting
            };
            let progress = CaptureSnapshot {
                capture_session: 1,
                stage: CaptureStage::Complete,
                sections: INVENTORY.map(Some),
                breakdown: BREAKDOWN,
                live: Some(LiveSnapshot {
                    endpoint: "ws://127.0.0.1:23314/ws".into(),
                    health: LiveHealth::Live,
                    active_origin: None,
                    standby_clients: 0,
                    published_seq: 3,
                    has_backup_candidate: true,
                }),
                pull_history: Some(pull_history),
            };
            desktop.settings.options.live_import = true;
            desktop.run_live_import = true;
            desktop.run_pull_history = true;
            reached(&mut desktop, progress.clone());
            active(&mut desktop, progress);
        }
        "update" | "update-settings" => {
            desktop.updates.found = Found::Newer(Version::parse("99.0.0").expect("a version"));
            if state == "update-settings" {
                desktop.page = Page::Settings;
                desktop.settings.dismissed_update = Some("99.0.0".into());
            }
        }
        "settings" => desktop.page = Page::Settings,
        // Everything the view can add at once: a recording that cannot be
        // created, a warning, and the limits Live Import does not use.
        "settings-problems" => {
            desktop.page = Page::Settings;
            desktop.settings.options.live_import = true;
            desktop.settings.record = true;
            desktop
                .settings
                .recording
                .set(desktop.settings.out.resolved(&desktop.cwd));
            desktop.notice =
                Some("Cannot save settings for the next launch: synthetic preview".into());
        }
        "long-path" => {
            desktop.settings.out.set(
                desktop
                    .cwd
                    .join("An unusually long destination folder with several words")
                    .join("Inventory export with a deliberately long descriptive filename.json"),
            );
        }
        _ => {}
    }
    desktop
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_png_preserves_rgb_bytes_and_dimensions() {
        let image =
            egui::ColorImage::from_rgba_premultiplied([2, 1], &[10, 32, 35, 64, 255, 0, 128, 255]);
        let mut png = Vec::new();
        write_png(&mut png, &image).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .unwrap();
        let mut rgb = [0; 6];
        let frame = reader.next_frame(&mut rgb).unwrap();
        assert_eq!((frame.width, frame.height), (2, 1));
        assert_eq!(frame.color_type, png::ColorType::Rgb);
        assert_eq!(frame.bit_depth, png::BitDepth::Eight);
        assert_eq!(rgb, [10, 32, 35, 255, 0, 128]);
        reader.finish().unwrap();
    }
}
