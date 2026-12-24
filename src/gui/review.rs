//! Developer-only renderer previews. No game traffic or account export is used.
use super::board::Stop;
use super::theme::TEXT;
use super::worker::{self, Completion, Worker};
use super::{Arrival, Desktop, MIN_WINDOW_SIZE, Run};
use crate::export::{Breakdown, RarityCounts, UnknownItem, UnknownItems};
use crate::inventory::{LiveHealth, OutOfDateReason, PerSection, Section};
use crate::pipeline::{CaptureSnapshot, CaptureStage, LiveSnapshot};
use crate::run::{CaptureEnd, RunError, RunReport};
use crate::update_notice;
use chrono::{DateTime, Local, TimeZone as _};
use eframe::egui;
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
    let Ok(path) = std::env::var("ZZZ_FETCHER_REVIEW_IMAGE") else {
        return;
    };
    ctx.request_repaint();
    if ctx.cumulative_frame_nr() == 12 {
        ctx.request_screenshot(move |image| {
            let mut bytes = format!("P6\n{} {}\n255\n", image.width(), image.height()).into_bytes();
            for pixel in image.pixels() {
                bytes.extend_from_slice(&[pixel.r(), pixel.g(), pixel.b()]);
            }
            std::fs::write(path, bytes).expect("write renderer preview");
            std::process::exit(0);
        });
    }
}

/// A plausible mid-sized account. Every figure here is invented.
const INVENTORY: PerSection<usize> = PerSection {
    discs: 912,
    agents: 34,
    wengines: 118,
};
const BREAKDOWN: Breakdown = Breakdown {
    discs: RarityCounts {
        s: 412,
        a: 380,
        b: 120,
    },
    wengines: Some(RarityCounts {
        s: 21,
        a: 64,
        b: 33,
    }),
    agents_at_max_level: 12,
};

/// Events in the form the window's log really shows them.
const TRANSCRIPT: [&str; 11] = [
    "Synthetic UI preview — no game capture was started.",
    "21:01:52  INFO Capture started — log into the game",
    "21:01:52  INFO PktMon sources: network interfaces only",
    "21:02:30  INFO Login received; region: Europe",
    "21:02:31  INFO Session key recovered",
    "21:03:12  INFO Drive Discs received: 912",
    "21:04:07  INFO W-Engines received: 118",
    "21:05:02  INFO Agents received: 34",
    "21:05:02  INFO All inventory sections received",
    "21:05:07  INFO PktMon buffer loss total: 0 missed reads / 0 missed writes",
    "21:05:07  INFO Export saved: example-export.json",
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
        Stop::Section(Section::Agents) | Stop::Export => 5,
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
    desktop.version_label.push_str(" · synthetic preview");
    // Previews never start a real capture.
    desktop.start_pending = false;
    // Previews never read or write the real first-run marker.
    desktop.walkthrough_read = true;
    desktop.walkthrough_open = state == "first-run";
    desktop.frozen_clock = Some(evening(5));
    let ran = |desktop: &mut Desktop, lines: usize| {
        desktop.run_number = 3;
        desktop.elapsed = Duration::from_secs(161);
        for line in &TRANSCRIPT[..lines] {
            desktop.log.push((*line).to_owned(), TEXT);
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
                    stage: if partial {
                        CaptureStage::CollectingInventory
                    } else {
                        CaptureStage::Complete
                    },
                    sections,
                    live: None,
                },
            );
            desktop.arrivals[Stop::Export.index()] = Some(Arrival {
                at: evening(arrival_minute(Stop::Export)),
                lit: None,
            });
            desktop.run = Run::Saved(RunReport {
                out: desktop.cwd.join("example-export.json"),
                exported,
                breakdown: Breakdown {
                    discs: RarityCounts {
                        s: BREAKDOWN.discs.s + exported.discs - INVENTORY.discs,
                        ..BREAKDOWN.discs
                    },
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
            });
        }
        "error" => {
            ran(&mut desktop, 3);
            desktop.progress.stage = CaptureStage::WaitingForLogin;
            desktop.run = desktop.failed(worker::summary(&RunError::NothingCaptured));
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
                stage: CaptureStage::CollectingInventory,
                sections: PerSection {
                    agents: None,
                    ..INVENTORY.map(Some)
                },
                live: None,
            };
            reached(&mut desktop, progress.clone());
            if state == "arriving"
                && let Some(arrival) =
                    &mut desktop.arrivals[Stop::Section(Section::Wengines).index()]
            {
                // The row that has just come in, still settling.
                arrival.lit = Some(ctx.input(|input| input.time));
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
                stage: CaptureStage::Complete,
                sections: INVENTORY.map(Some),
                live: Some(LiveSnapshot {
                    endpoint: "ws://127.0.0.1:23314/ws".into(),
                    health: LiveHealth::OutOfDate {
                        detail: update_notice::cause(&items),
                        reason: OutOfDateReason::UnknownItems(items),
                        requires_new_login: true,
                    },
                    active_origin: Some("https://hiranaka99.github.io".into()),
                    standby_clients: 0,
                    capture_session: 1,
                    published_seq: 0,
                    has_backup_candidate: state == "unknown-items-playing",
                }),
            };
            desktop.settings.options.live_import = true;
            // Previews never save Live Import as on in the real settings.
            let _ = desktop.settings.preferences_to_save();
            desktop.run_live_import = true;
            reached(&mut desktop, progress.clone());
            if state == "unknown-items-stopped" {
                desktop.run = desktop.failed(stop_message);
            } else {
                active(&mut desktop, progress);
            }
        }
        "settings" => {
            desktop.advanced_open = true;
            desktop.settings.record = true;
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
