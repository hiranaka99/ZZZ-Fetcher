//! Developer-only renderer previews. No game traffic or account export is used.
use super::*;

pub(super) fn capture_when_settled(ctx: &egui::Context) {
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

pub(super) fn prepare(mut desktop: Desktop, ctx: &egui::Context) -> Desktop {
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
    if state == "idle" {
        return desktop;
    }
    desktop.run_number = 1;
    desktop.elapsed = Duration::from_secs(42);
    let lines = [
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
    let visible_lines = match state.as_str() {
        "error" => 3,
        "capturing" => 7,
        "settings" | "long-path" => 0,
        _ => lines.len(),
    };
    for line in lines.into_iter().take(visible_lines) {
        let text = line.to_owned();
        let width = text.len() as f32 * 8.0;
        desktop.line_width = desktop.line_width.max(width);
        desktop.lines.push_back(LogLine {
            text,
            color: TEXT,
            width,
        });
    }
    desktop.progress = CaptureSnapshot {
        stage: CaptureStage::Complete,
        counts: [1, 1, 1],
        received: [true; 3],
    };
    match state.as_str() {
        "success" | "notes" => {
            desktop.report = Some(crate::session::RunReport {
                out: desktop.cwd.join("example-export.json"),
                discs: 1,
                agents: 1,
                wengines: 1,
                partial: false,
                cancelled: false,
                omitted: usize::from(state == "notes"),
            });
        }
        "error" => {
            desktop.failure = Some("No inventory could be exported; the output file was left untouched. See the capture status and log file.".into());
            desktop.progress = CaptureSnapshot::default();
            desktop.lines.push_back(LogLine {
                text: "ERROR No inventory received in this synthetic preview".into(),
                color: ERROR,
                width: 480.0,
            });
        }
        "settings" => {
            desktop.settings.advanced = true;
            desktop.settings.record = true;
            desktop.run_number = 0;
        }
        "long-path" => {
            desktop.settings.out.set(
                desktop
                    .cwd
                    .join("An unusually long destination folder with several words")
                    .join("Inventory export with a deliberately long descriptive filename.json"),
            );
        }
        "capturing" => {
            desktop.progress = CaptureSnapshot {
                stage: CaptureStage::CollectingInventory,
                counts: [1, 0, 1],
                received: [true, false, true],
            };
            let stop = Arc::new(AtomicBool::new(false));
            let thread_stop = stop.clone();
            let (log_tx, logs) = mpsc::sync_channel(1);
            let (done_tx, completion) = mpsc::channel();
            let thread = thread::spawn(move || {
                let _channels = (log_tx, done_tx);
                while !thread_stop.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(10));
                }
            });
            desktop.worker = Some(Worker {
                stop,
                thread,
                logs,
                completion,
                pending: None,
                disconnected: false,
                dropped: Arc::new(AtomicUsize::new(0)),
                started: Instant::now(),
                progress: Arc::new(Mutex::new(desktop.progress)),
            });
        }
        _ => {}
    }
    desktop
}
