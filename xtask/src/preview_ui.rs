use crate::{Result, cargo_bin, cargo_target_dir};
use clap::Args as ClapArgs;
use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

#[derive(ClapArgs)]
pub struct Args {
    /// Pass --offline to cargo build
    #[arg(long)]
    offline: bool,
}

struct PreviewCase {
    name: &'static str,
    state: &'static str,
    size: &'static str,
    zoom: &'static str,
    /// What the preview clicks or focuses before the picture; see `play_input`.
    input: &'static str,
}

const fn desktop(name: &'static str, state: &'static str) -> PreviewCase {
    PreviewCase {
        name,
        state,
        size: "1120x760",
        zoom: "1",
        input: "",
    }
}

const fn compact(name: &'static str, state: &'static str) -> PreviewCase {
    PreviewCase {
        name,
        state,
        size: "760x640",
        zoom: "1",
        input: "",
    }
}

const CASES: &[PreviewCase] = &[
    desktop("desktop-first-run", "first-run"),
    desktop("desktop-idle", "idle"),
    desktop("desktop-login", "login"),
    desktop("desktop-capturing", "capturing"),
    desktop("desktop-arriving", "arriving"),
    desktop("desktop-success", "success"),
    desktop("desktop-partial", "partial"),
    desktop("desktop-error", "error"),
    PreviewCase {
        size: "920x680",
        ..desktop("narrow-capturing", "capturing")
    },
    compact("compact-first-run", "first-run"),
    compact("compact-idle", "idle"),
    compact("compact-capturing", "capturing"),
    compact("compact-success", "notes"),
    desktop("desktop-settings", "settings"),
    compact("compact-settings", "settings"),
    compact("compact-settings-problems", "settings-problems"),
    desktop("desktop-update", "update"),
    compact("compact-update", "update"),
    desktop("desktop-update-settings", "update-settings"),
    compact("compact-error", "error"),
    desktop("desktop-live", "live"),
    compact("compact-live", "live-waiting"),
    desktop("desktop-pull-history", "pull-history"),
    compact("compact-pull-history", "pull-history"),
    desktop("desktop-unknown-items", "unknown-items"),
    compact("compact-unknown-items", "unknown-items-playing"),
    compact("compact-unknown-items-stopped", "unknown-items-stopped"),
    PreviewCase {
        input: "150,120",
        ..desktop("desktop-region-menu", "idle")
    },
    PreviewCase {
        input: "tab 4",
        ..desktop("desktop-focus", "settings")
    },
    PreviewCase {
        zoom: "1.5",
        ..desktop("desktop-zoom", "long-path")
    },
];

pub fn run(root: &Path, args: Args) -> Result {
    let mut cmd = Command::new(cargo_bin());
    cmd.args(["build", "--locked", "--features", "ui-review"])
        .current_dir(root);
    if args.offline {
        cmd.arg("--offline");
    }
    let status = cmd
        .status()
        .map_err(|err| format!("failed to run cargo build: {err}"))?;
    if !status.success() {
        return Err("UI preview build failed.".to_owned());
    }

    let bin = cargo_target_dir(root)?
        .join("debug")
        .join(format!("zzz-fetcher{}", std::env::consts::EXE_SUFFIX));
    let review_root = root.join(".impeccable").join("review").join("usability");
    fs::create_dir_all(&review_root)
        .map_err(|err| format!("failed to create {}: {err}", review_root.display()))?;

    for case in CASES {
        let mut cmd = Command::new(&bin);
        cmd.arg("--gui")
            .current_dir(root)
            .env("__COMPAT_LAYER", "RunAsInvoker");

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        render(&mut cmd, case, &review_root, Duration::from_secs(30))
            .map_err(|err| format!("UI preview failed ({}): {err}", case.name))?;
    }

    println!("Native renderer previews: {}", review_root.display());
    Ok(())
}

fn render(
    cmd: &mut Command,
    case: &PreviewCase,
    output: &Path,
    timeout: Duration,
) -> io::Result<()> {
    // The desktop loads settings and the walkthrough marker before the review hooks run.
    // Stage the PNG here too, so an earlier run can never satisfy this request.
    let profile = tempfile::tempdir_in(output)?;
    let image = profile.path().join("preview.png");
    let mut child = cmd
        .env("APPDATA", profile.path())
        .env("ZZZ_FETCHER_REVIEW_IMAGE", &image)
        .env("ZZZ_FETCHER_REVIEW_STATE", case.state)
        .env("ZZZ_FETCHER_REVIEW_SIZE", case.size)
        .env("ZZZ_FETCHER_REVIEW_ZOOM", case.zoom)
        .env("ZZZ_FETCHER_REVIEW_INPUT", case.input)
        .spawn()?;
    let started = Instant::now();
    loop {
        if started.elapsed() >= timeout {
            child.kill()?;
            child.wait()?;
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "renderer timed out",
            ));
        }
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                return Err(io::Error::other(format!("renderer exited with {status}")));
            }
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if !image.is_file() || image.metadata()?.len() == 0 {
        return Err(io::Error::other("renderer did not produce a fresh PNG"));
    }
    fs::rename(image, output.join(format!("{}.png", case.name)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::process::Stdio;

    #[test]
    fn renderer_gets_an_empty_profile_before_startup() {
        // Run this test in a child to inspect the actual environment at launch.
        const PROBE: &str = "ZZZ_FETCHER_TEST_PREVIEW_ROOT";
        if let Some(root) = env::var_os(PROBE) {
            let profile = std::path::PathBuf::from(env::var_os("APPDATA").unwrap());
            assert_eq!(profile.parent(), Some(Path::new(&root)));
            assert!(profile.read_dir().unwrap().next().is_none());
            let image = profile.join("preview.png");
            assert_eq!(
                env::var_os("ZZZ_FETCHER_REVIEW_IMAGE").unwrap(),
                image.as_os_str()
            );
            fs::write(image, b"fresh preview").unwrap();
            return;
        }

        let output = tempfile::tempdir().unwrap();
        let player = output.path().join("ZZZ-Fetcher");
        fs::create_dir(&player).unwrap();
        let settings = br#"{"startCaptureOnLaunch":true,"closeWithGame":true}"#;
        fs::write(player.join("settings.json"), settings).unwrap();
        fs::write(player.join("walkthrough-read"), b"").unwrap();
        let mut cmd = Command::new(env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "preview_ui::tests::renderer_gets_an_empty_profile_before_startup",
        ])
        .env(PROBE, output.path())
        .env("APPDATA", output.path())
        .stdout(Stdio::null());
        render(&mut cmd, &CASES[0], output.path(), Duration::from_secs(30)).unwrap();
        assert_eq!(
            fs::read(output.path().join("desktop-first-run.png")).unwrap(),
            b"fresh preview"
        );
        assert_eq!(fs::read(player.join("settings.json")).unwrap(), settings);
        assert!(player.join("walkthrough-read").exists());
    }

    #[test]
    fn old_preview_cannot_mask_a_missing_image() {
        let output = tempfile::tempdir().unwrap();
        let case = &CASES[0];
        let saved = output.path().join(format!("{}.png", case.name));
        fs::write(&saved, b"old preview").unwrap();

        // A successful child process that doesn't produce a screenshot.
        let mut cmd = Command::new(env::current_exe().unwrap());
        cmd.arg("--list").stdout(Stdio::null());
        let err = render(&mut cmd, case, output.path(), Duration::from_secs(30)).unwrap_err();
        assert!(err.to_string().contains("fresh PNG"));
        assert_eq!(fs::read(saved).unwrap(), b"old preview");
    }

    #[test]
    fn renderer_timeout_fails_without_publishing() {
        let output = tempfile::tempdir().unwrap();
        let mut cmd = Command::new(env::current_exe().unwrap());
        cmd.arg("--list").stdout(Stdio::null());
        let err = render(&mut cmd, &CASES[0], output.path(), Duration::ZERO).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(output.path().read_dir().unwrap().next().is_none());
    }
}
