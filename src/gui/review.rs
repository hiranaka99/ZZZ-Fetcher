//! Developer-only renderer previews. No game traffic or account export is used.
use super::theme::TEXT;
use super::worker::{self, Completion, Worker};
use super::{Desktop, MIN_WINDOW_SIZE, Run};
use crate::capture::CaptureEnd;
use crate::inventory::PerSection;
use crate::pipeline::{CaptureSnapshot, CaptureStage};
use crate::session::{RunError, RunReport};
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
            let mut bytes = format!("P6\n{} {}\n255\n", image.size[0], image.size[1]).into_bytes();
            for pixel in &image.pixels {
                bytes.extend_from_slice(&[pixel.r(), pixel.g(), pixel.b()]);
            }
            std::fs::write(path, bytes).expect("write renderer preview");
            std::process::exit(0);
        });
    }
}

const TRANSCRIPT: [&str; 11] = [
    "Synthetic UI preview — no game capture was started.",
    "INFO Capture started — log into the game and open your inventory",
    "INFO PktMon sources: network interfaces only",
    "INFO Login received; region: Europe",
    "INFO Session key recovered",
    "INFO Drive Discs received: 1",
    "INFO W-Engines received: 1",
    "INFO Agents received: 1",
    "INFO All inventory sections received",
    "INFO PktMon buffer loss total: 0 missed reads / 0 missed writes",
    "INFO Export saved: example-export.json",
];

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
    desktop
        .version_label
        .push_str(" · UI preview / synthetic data");
    let ran = |desktop: &mut Desktop, lines: usize| {
        desktop.elapsed = Duration::from_secs(42);
        for line in &TRANSCRIPT[..lines] {
            desktop.log.push((*line).to_owned(), TEXT);
        }
    };
    match state.as_str() {
        "success" | "notes" => {
            ran(&mut desktop, TRANSCRIPT.len());
            desktop.run = Run::Saved(RunReport {
                out: desktop.cwd.join("example-export.json"),
                exported: PerSection {
                    discs: 1,
                    agents: 1,
                    wengines: 1,
                },
                skipped: usize::from(state == "notes"),
                complete: true,
                end: CaptureEnd::Completed,
            });
        }
        "error" => {
            ran(&mut desktop, 3);
            desktop.run = desktop.failed(worker::summary(&RunError::NothingCaptured));
        }
        "capturing" => {
            ran(&mut desktop, 7);
            let progress = CaptureSnapshot {
                stage: CaptureStage::CollectingInventory,
                sections: PerSection {
                    discs: Some(1),
                    agents: None,
                    wengines: Some(1),
                },
            };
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
